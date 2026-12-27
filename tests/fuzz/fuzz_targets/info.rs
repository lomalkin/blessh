//! INFO as a client reads it, from a server that is not authenticated:
//! never panics, uses no more channels than it should, and a client that
//! chooses its receive MTU always has a small one among its attempts.
#![no_main]

use blessh_core::{
    channel,
    protocol::{
        attempts, info_busy, info_channels, no_transport, Client, DYNAMIC_PSMS, MAX_CHANNELS,
        SMALL_MTU, VERSIONS,
    },
    versions::{choose, Speaks},
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (&str, Option<u16>, Option<bool>, bool)| {
    let (info, receive_mtu, dle, stalls) = input;
    let client = Client {
        receive_mtu,
        dle,
        stalls,
    };
    let channels = info_channels(info);
    assert!(channels.len() <= MAX_CHANNELS);
    assert!(channels.iter().all(|(psm, _)| DYNAMIC_PSMS.contains(psm)));
    let (list, hinted) = attempts(info, &client);
    assert_eq!(list.is_empty(), channels.is_empty());
    assert!(list.len() <= 3 * channels.len());
    assert!(!hinted || !list.is_empty());
    if receive_mtu.is_some() && !list.is_empty() {
        assert!(list
            .iter()
            .any(|a| a.receive_mtu.is_some_and(|m| m <= SMALL_MTU)));
    }
    let _ = info_busy(info);
    let speaks = Speaks {
        l2cap: channel::VERSIONS,
        gatt: VERSIONS,
    };
    match choose(info, &speaks) {
        Ok(t) => assert_eq!(t.l2cap.is_some(), !channels.is_empty()),
        Err(e) => {
            assert!(channels.is_empty());
            assert!(!e.to_string().contains(char::is_control));
        }
    }
    let _ = no_transport(info, true, "no GATT stream", &client);
});
