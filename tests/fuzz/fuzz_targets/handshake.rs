//! The channel handshake against a peer that sends anything: the server's
//! reading of a hello and the client's whole side. Time is virtual. Both
//! end, without panicking, and what the client shows has no control
//! characters.
#![no_main]

use std::time::Duration;

use blessh_core::channel::{self, MAX_PROBE};
use libfuzzer_sys::fuzz_target;
use tokio::io::AsyncWriteExt;

const LIMIT: Duration = Duration::from_secs(10);

fuzz_target!(|bytes: &[u8]| {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    rt.block_on(async {
        let room = bytes.len() + 16384;
        let (mut c, mut s) = tokio::io::duplex(room);
        c.write_all(bytes).await.unwrap();
        if let Ok(hello) = channel::read_hello_within(&mut s, LIMIT).await {
            assert!(hello.version > 0 && (hello.probe <= MAX_PROBE || !hello.is_spoken()));
            let deadline = tokio::time::Instant::now() + LIMIT;
            if hello.is_spoken() {
                // A server that echoes at once, and one that waits.
                let wait = if hello.code % 2 == 0 {
                    Duration::ZERO
                } else {
                    channel::ECHO_WAIT
                };
                let _ = channel::accept_until(&mut s, &hello, wait, deadline).await;
            } else {
                channel::refuse_version(&mut s, &hello).await.unwrap();
            }
        }
        let (mut c, mut s) = tokio::io::duplex(room);
        s.write_all(bytes).await.unwrap();
        if let Err(e) =
            channel::client(&mut c, channel::VERSION, 16, Duration::from_secs(3), LIMIT).await
        {
            assert!(!e.to_string().contains(char::is_control));
        }
    });
});
