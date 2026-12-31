//! Start of an L2CAP channel: the client's hello with a probe, the server's
//! reply with the probe echoed, then the SSH connection (docs/protocol.md,
//! "Channel handshake").
//!
//! The probe shows that the channel carries data both ways before SSH
//! starts: some pairs of Bluetooth stacks open a channel and then stall on
//! it (flow control), which a client would otherwise only notice as a hung
//! SSH login. A client that sees the echo stall tries the server's next
//! channel or another transport.

use std::{io, time::Duration};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::protocol::printable;

/// First bytes of a hello and of a reply.
pub const MAGIC: [u8; 4] = *b"BLSH";
/// The version of the channel that is implemented here: this handshake,
/// then the plain SSH connection.
pub const VERSION: u8 = 1;
/// Every version of the channel this implementation speaks, as client and
/// as server.
pub const VERSIONS: &[u8] = &[VERSION];
/// Largest probe a server echoes.
pub const MAX_PROBE: u16 = 8192;
/// Probe size clients send: about an SSH key exchange init, the first
/// large message on a new connection.
pub const DEFAULT_PROBE: u16 = 2048;
/// How long a whole handshake may take, on either side: the stall timeout
/// alone does not bound a peer that keeps sending a byte now and then.
pub const HANDSHAKE_SECS: u64 = 30;
/// How long a server that holds the echo back waits for the whole probe,
/// from its reply on (docs/protocol.md, "Channel handshake"). A client
/// takes a channel for stalled after 3 seconds without a byte: what is left
/// of them is for the first piece of the echo on a slow link.
pub const ECHO_WAIT: Duration = Duration::from_secs(1);
/// Largest options block.
pub const MAX_OPTIONS: u16 = 1024;
/// Header length of a hello and of a reply.
pub const HEADER_LEN: usize = 10;

/// Reply status: the server runs the session.
pub const ACCEPTED: u8 = 0;
/// Reply status: the server refuses the session; the reason option says why.
pub const REFUSED: u8 = 1;
/// Reply status: the server does not run the session on this channel.
pub const NOT_ON_THIS_CHANNEL: u8 = 64;
/// Reply status: the server cannot take the session now.
pub const BUSY: u8 = 128;
/// Reply status: the server does not speak the version of the hello.
pub const NOT_THIS_VERSION: u8 = 129;

/// What a client does with a reply status. It acts on the range the status
/// is in, so it need not know the status itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusClass {
    /// 0: the session is accepted.
    Accepted,
    /// 1 to 63: a final refusal, which ends the whole connection attempt.
    Refused,
    /// 64 to 127: this attempt only; the client goes on to its next one.
    ThisAttempt,
    /// 128 to 191: not now; the connection attempt ends, a later one may
    /// work.
    NotNow,
    /// 192 to 255: reserved. A client older than the server cannot know
    /// what such a status means: the attempt failed, the next one follows.
    Reserved,
}

impl StatusClass {
    pub const fn of(status: u8) -> Self {
        match status {
            0 => Self::Accepted,
            1..=63 => Self::Refused,
            64..=127 => Self::ThisAttempt,
            128..=191 => Self::NotNow,
            192..=255 => Self::Reserved,
        }
    }
}

/// Option in a reply of any status but accepted: UTF-8 text saying why.
pub const OPT_REASON: u8 = 1;

/// Options: type and value, each value at most 255 bytes. Receivers ignore
/// types they do not know.
pub type Options = Vec<(u8, Vec<u8>)>;

fn encode_options(options: &Options) -> Vec<u8> {
    let mut out = Vec::new();
    for (t, v) in options {
        let v = &v[..v.len().min(255)];
        out.push(*t);
        out.push(v.len() as u8);
        out.extend_from_slice(v);
    }
    out
}

fn decode_options(mut b: &[u8]) -> io::Result<Options> {
    let mut out = Vec::new();
    while !b.is_empty() {
        if b.len() < 2 || b.len() < 2 + b[1] as usize {
            return Err(invalid("truncated option"));
        }
        let n = b[1] as usize;
        out.push((b[0], b[2..2 + n].to_vec()));
        b = &b[2 + n..];
    }
    Ok(out)
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

fn header(version: u8, flags_or_status: u8, probe: u16, options: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + options.len());
    out.extend_from_slice(&MAGIC);
    out.push(version);
    out.push(flags_or_status);
    out.extend_from_slice(&probe.to_le_bytes());
    out.extend_from_slice(&(options.len() as u16).to_le_bytes());
    out.extend_from_slice(options);
    out
}

/// A hello or a reply without the probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub version: u8,
    /// Flags in a hello (all reserved, ignored), status in a reply.
    pub code: u8,
    pub probe: u16,
    pub options: Options,
}

impl Header {
    /// Whether this implementation speaks the version of a hello. If not,
    /// the server answers with `refuse_version`.
    pub fn is_spoken(&self) -> bool {
        VERSIONS.contains(&self.version)
    }
}

async fn read_header<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Header> {
    let mut h = [0u8; HEADER_LEN];
    r.read_exact(&mut h).await?;
    if h[..4] != MAGIC {
        return Err(invalid("not a blessh channel (bad magic)"));
    }
    if h[4] == 0 {
        return Err(invalid("version 0"));
    }
    let probe = u16::from_le_bytes([h[6], h[7]]);
    let opt_len = u16::from_le_bytes([h[8], h[9]]);
    if opt_len > MAX_OPTIONS {
        return Err(invalid("options too long"));
    }
    let mut opts = vec![0u8; opt_len as usize];
    r.read_exact(&mut opts).await?;
    Ok(Header {
        version: h[4],
        code: h[5],
        probe,
        options: decode_options(&opts)?,
    })
}

/// Deterministic probe content (xorshift), so a client can check the echo
/// without keeping a copy and nothing on the way compresses it.
pub fn probe_bytes(len: usize) -> Vec<u8> {
    let mut x: u32 = 0x9e37_79b9;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

/// Why a client's handshake failed.
#[derive(Debug)]
pub enum ClientError {
    /// The server refused the session (status 1 to 63); the channel works.
    /// Ends the whole connection attempt.
    Refused(String),
    /// The server is not taking the session now (status 128 to 191). Ends
    /// the whole connection attempt; a later one may work.
    NotNow(String),
    /// The server does not run the session on this attempt (status 64 to
    /// 127), or answered with a reserved status (192 to 255). The next
    /// attempt follows.
    Declined {
        status: u8,
        reason: Option<String>,
    },
    /// The echo stopped coming: the channel does not carry data reliably.
    Stalled {
        echoed: usize,
        expected: usize,
    },
    /// The handshake went on for longer than it may take.
    TooSlow(Duration),
    /// The server answered with something else than a blessh reply.
    Protocol(String),
    Io(io::Error),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Reasons come from a device that is not authenticated.
            Self::Refused(r) => write!(f, "server refused the session: {}", printable(r)),
            Self::NotNow(r) => {
                write!(f, "server is not taking the session now: {}", printable(r))
            }
            Self::Declined { status, reason } => {
                match StatusClass::of(*status) {
                    StatusClass::ThisAttempt => write!(
                        f,
                        "server does not take the session on this channel (status {status})"
                    )?,
                    _ => write!(f, "server answered with the unknown status {status}")?,
                }
                match reason {
                    Some(r) => write!(f, ": {}", printable(r)),
                    None => Ok(()),
                }
            }
            Self::Stalled { echoed, expected } => {
                write!(
                    f,
                    "channel stalled ({echoed} of {expected} probe bytes came back)"
                )
            }
            Self::TooSlow(d) => {
                write!(f, "handshake not finished in {} s", d.as_secs())
            }
            Self::Protocol(e) => write!(f, "unexpected answer: {e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl ClientError {
    /// Whether the server's answer ends the whole connection attempt: no
    /// further attempt, on a channel or on the GATT stream.
    pub fn ends_connection(&self) -> bool {
        matches!(self, Self::Refused(_) | Self::NotNow(_))
    }
}

/// What a successful handshake found out.
#[derive(Debug, Clone, Copy)]
pub struct Accepted {
    pub version: u8,
    /// Time from sending the hello to the last probe byte coming back.
    pub elapsed: Duration,
}

/// Client side: sends the hello, in `version`, and the probe, reads the
/// reply and the echo. `stall` is how long the echo may stop before the channel counts as
/// stalled, `deadline` how long the whole handshake may take; it is
/// extended where it would end the handshake before a stall is noticed.
pub async fn client<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    version: u8,
    probe: u16,
    stall: Duration,
    deadline: Duration,
) -> Result<Accepted, ClientError> {
    let started = std::time::Instant::now();
    let deadline = deadline.max(stall + Duration::from_secs(1));
    let probe = probe.min(MAX_PROBE);
    let content = probe_bytes(probe as usize);
    let mut hello = header(version, 0, probe, &[]);
    hello.extend_from_slice(&content);
    let (mut r, mut w) = tokio::io::split(stream);

    // Writing and reading at once: the echo starts before the probe is
    // fully sent, and neither side may wait for the other's buffers.
    let send = async {
        w.write_all(&hello).await?;
        w.flush().await
    };
    let receive = async {
        let reply = tokio::time::timeout(stall, read_header(&mut r))
            .await
            .map_err(|_| ClientError::Stalled {
                echoed: 0,
                expected: probe as usize,
            })?
            .map_err(|e| match e.kind() {
                io::ErrorKind::InvalidData => ClientError::Protocol(e.to_string()),
                _ => ClientError::Io(e),
            })?;
        if reply.version != version {
            return Err(ClientError::Protocol(format!(
                "server answered version {version} with version {}",
                reply.version
            )));
        }
        let reason = reply
            .options
            .iter()
            .find(|(t, _)| *t == OPT_REASON)
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned());
        let or_none = |r: Option<String>| r.unwrap_or_else(|| "no reason given".into());
        match StatusClass::of(reply.code) {
            StatusClass::Accepted => {}
            StatusClass::Refused => return Err(ClientError::Refused(or_none(reason))),
            StatusClass::NotNow => return Err(ClientError::NotNow(or_none(reason))),
            StatusClass::ThisAttempt | StatusClass::Reserved => {
                return Err(ClientError::Declined {
                    status: reply.code,
                    reason,
                })
            }
        }
        if reply.probe != probe {
            return Err(ClientError::Protocol(format!(
                "status {}, probe {} of {probe}",
                reply.code, reply.probe
            )));
        }
        let mut got = 0usize;
        let mut buf = vec![0u8; 1024];
        while got < probe as usize {
            let want = buf.len().min(probe as usize - got);
            let n = match tokio::time::timeout(stall, r.read(&mut buf[..want])).await {
                Err(_) => {
                    return Err(ClientError::Stalled {
                        echoed: got,
                        expected: probe as usize,
                    })
                }
                Ok(Err(e)) => return Err(ClientError::Io(e)),
                Ok(Ok(0)) => {
                    return Err(ClientError::Io(io::ErrorKind::UnexpectedEof.into()));
                }
                Ok(Ok(n)) => n,
            };
            if buf[..n] != content[got..got + n] {
                return Err(ClientError::Protocol("probe echo differs".into()));
            }
            got += n;
        }
        Ok(reply.version)
    };
    // What was received decides: a stall or a refusal ends the handshake
    // also while the probe cannot be sent, and a send that failed says less
    // than the reply that explains it.
    let both = async {
        tokio::pin!(send, receive);
        tokio::select! {
            biased;
            received = &mut receive => {
                let version = received?;
                send.await.map_err(ClientError::Io)?;
                Ok(version)
            }
            sent = &mut send => {
                let version = receive.await?;
                sent.map_err(ClientError::Io)?;
                Ok(version)
            }
        }
    };
    let version = tokio::time::timeout(deadline, both)
        .await
        .map_err(|_| ClientError::TooSlow(deadline))??;
    Ok(Accepted {
        version,
        elapsed: started.elapsed(),
    })
}

/// Server side, first half: reads the client's hello (without the probe).
/// One in a version that is not spoken here is valid too, whatever its
/// probe: see `Header::is_spoken`.
pub async fn read_hello<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Header> {
    let h = read_header(r).await?;
    if h.is_spoken() && h.probe > MAX_PROBE {
        return Err(invalid("probe too long"));
    }
    Ok(h)
}

/// `read_hello` for at most `limit`; an error of the kind `TimedOut` after
/// that. Nothing is answered to a hello that does not come or is not valid.
pub async fn read_hello_within<R: AsyncRead + Unpin>(
    r: &mut R,
    limit: Duration,
) -> io::Result<Header> {
    tokio::time::timeout(limit, read_hello(r))
        .await
        .unwrap_or_else(|_| Err(timed_out("no hello in time")))
}

fn timed_out(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, what.to_owned())
}

/// How long a server waits for the peer to close a channel that it has
/// nothing more to say on, before it closes the channel itself. On some
/// systems a close overtakes the data written before it.
pub const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// Reads and discards what arrives until the peer closes the channel, for
/// at most `limit`.
pub async fn wait_closed<R: AsyncRead + Unpin>(r: &mut R, limit: Duration) {
    let mut buf = vec![0u8; 1024];
    let discard = async { while matches!(r.read(&mut buf).await, Ok(n) if n > 0) {} };
    let _ = tokio::time::timeout(limit, discard).await;
}

/// Server side, second half: does not run the session and says why, with
/// `status`; then lets the client close the channel, so that the reply
/// arrives, and closes it otherwise after `CLOSE_WAIT`.
pub async fn refuse<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    hello: &Header,
    status: u8,
    reason: &str,
) -> io::Result<()> {
    let opts = encode_options(&vec![(OPT_REASON, reason.as_bytes().to_vec())]);
    let reply = header(hello.version, status, 0, &opts);
    let send = async {
        s.write_all(&reply).await?;
        s.flush().await
    };
    // A client that takes no data must not hold the channel for ever.
    tokio::time::timeout(Duration::from_secs(HANDSHAKE_SECS), send)
        .await
        .unwrap_or_else(|_| Err(timed_out("the reply could not be sent")))?;
    wait_closed(s, CLOSE_WAIT).await;
    let _ = tokio::time::timeout(CLOSE_WAIT, s.shutdown()).await;
    Ok(())
}

/// Server side, second half: tells a client whose hello has a version that
/// is not spoken here which ones are.
pub async fn refuse_version<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    hello: &Header,
) -> io::Result<()> {
    let reason = format!(
        "this server does not speak version {} of the L2CAP channel, only {}",
        hello.version,
        crate::versions::list(VERSIONS)
    );
    refuse(s, hello, NOT_THIS_VERSION, &reason).await
}

/// `accept` until `deadline` at the latest; an error of the kind `TimedOut`
/// after that. A client that sends its probe a byte at a time must not hold
/// a session for ever.
pub async fn accept_until<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    hello: &Header,
    echo_wait: Duration,
    deadline: tokio::time::Instant,
) -> io::Result<()> {
    tokio::time::timeout_at(deadline, accept(s, hello, echo_wait))
        .await
        .unwrap_or_else(|_| Err(timed_out("not finished in time")))
}

/// Server side, second half: accepts the session and echoes the probe. The
/// SSH connection follows on the same stream.
///
/// The echo waits until the whole probe is in, but not longer than
/// `echo_wait` after the reply: then what has arrived goes back, and the
/// rest as it arrives. With an `echo_wait` of zero all of it goes back as it
/// arrives. Either way it is written in the pieces in which it was read.
pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    hello: &Header,
    echo_wait: Duration,
) -> io::Result<()> {
    if !hello.is_spoken() {
        return Err(invalid("a version that is not spoken here"));
    }
    s.write_all(&header(hello.version, ACCEPTED, hello.probe, &[]))
        .await?;
    s.flush().await?;
    let until = tokio::time::Instant::now() + echo_wait;
    let mut waiting = !echo_wait.is_zero();
    let mut held: Vec<Vec<u8>> = Vec::new();
    let mut left = hello.probe as usize;
    let mut buf = vec![0u8; 1024];
    while left > 0 {
        let want = buf.len().min(left);
        let read = s.read(&mut buf[..want]);
        let arrived = if waiting {
            tokio::time::timeout_at(until, read).await.ok()
        } else {
            Some(read.await)
        };
        match arrived.transpose()? {
            Some(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Some(n) => {
                held.push(buf[..n].to_vec());
                left -= n;
            }
            None => waiting = false,
        }
        if waiting && left > 0 {
            continue;
        }
        for piece in held.drain(..) {
            s.write_all(&piece).await?;
            s.flush().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(HANDSHAKE_SECS);

    async fn serve(
        mut s: tokio::io::DuplexStream,
        refuse_with: Option<&str>,
    ) -> io::Result<Header> {
        let hello = read_hello(&mut s).await?;
        match refuse_with {
            Some(r) => refuse(&mut s, &hello, REFUSED, r).await?,
            None => accept(&mut s, &hello, Duration::ZERO).await?,
        }
        // Then SSH: one line each way.
        if refuse_with.is_none() {
            s.write_all(b"SSH-2.0-test\r\n").await?;
        }
        Ok(hello)
    }

    #[tokio::test]
    async fn accepts_and_echoes() {
        let (mut c, s) = tokio::io::duplex(256);
        let server = tokio::spawn(serve(s, None));
        let ok = client(&mut c, VERSION, DEFAULT_PROBE, Duration::from_secs(3), LONG)
            .await
            .unwrap();
        assert_eq!(ok.version, VERSION);
        let mut banner = [0u8; 14];
        c.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"SSH-2.0-test\r\n");
        let hello = server.await.unwrap().unwrap();
        assert_eq!(hello.probe, DEFAULT_PROBE);
    }

    #[tokio::test]
    async fn reports_refusal() {
        let (mut c, s) = tokio::io::duplex(4096);
        tokio::spawn(serve(s, Some("busy (4 sessions)")));
        match client(&mut c, VERSION, 64, Duration::from_secs(3), LONG).await {
            Err(ClientError::Refused(r)) => assert_eq!(r, "busy (4 sessions)"),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn detects_a_stall() {
        let (mut c, mut s) = tokio::io::duplex(8192);
        tokio::spawn(async move {
            let hello = read_hello(&mut s).await.unwrap();
            s.write_all(&header(1, ACCEPTED, hello.probe, &[]))
                .await
                .unwrap();
            // Echo only part of the probe, then nothing.
            let mut buf = vec![0u8; 100];
            s.read_exact(&mut buf).await.unwrap();
            s.write_all(&buf).await.unwrap();
            std::future::pending::<()>().await;
        });
        match client(&mut c, VERSION, 1000, Duration::from_secs(3), LONG).await {
            Err(ClientError::Stalled { echoed, expected }) => {
                assert_eq!((echoed, expected), (100, 1000))
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_handshake_that_never_stalls_still_ends() {
        let (mut c, mut s) = tokio::io::duplex(8192);
        tokio::spawn(async move {
            let hello = read_hello(&mut s).await.unwrap();
            s.write_all(&header(1, ACCEPTED, hello.probe, &[]))
                .await
                .unwrap();
            // One byte of the echo every two seconds: never a stall.
            let mut byte = [0u8; 1];
            loop {
                s.read_exact(&mut byte).await.unwrap();
                tokio::time::sleep(Duration::from_secs(2)).await;
                s.write_all(&byte).await.unwrap();
            }
        });
        let started = tokio::time::Instant::now();
        match client(&mut c, VERSION, 1000, Duration::from_secs(3), LONG).await {
            Err(ClientError::TooSlow(d)) => assert_eq!(d, LONG),
            other => panic!("{other:?}"),
        }
        assert_eq!(started.elapsed(), LONG);
    }

    #[tokio::test]
    async fn a_refusal_needs_no_reason_and_a_reply_may_have_other_options() {
        let (mut c, mut s) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let _ = read_hello(&mut s).await.unwrap();
            s.write_all(&header(1, REFUSED, 0, &[])).await.unwrap();
        });
        match client(&mut c, VERSION, 4, Duration::from_secs(3), LONG).await {
            Err(ClientError::Refused(r)) => assert_eq!(r, "no reason given"),
            other => panic!("{other:?}"),
        }
        let (mut c, mut s) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let hello = read_hello(&mut s).await.unwrap();
            let opts = encode_options(&vec![(200, b"x".to_vec())]);
            s.write_all(&header(1, ACCEPTED, hello.probe, &opts))
                .await
                .unwrap();
            let mut probe = [0u8; 4];
            s.read_exact(&mut probe).await.unwrap();
            s.write_all(&probe).await.unwrap();
        });
        let ok = client(&mut c, VERSION, 4, Duration::from_secs(3), LONG).await;
        assert_eq!(ok.unwrap().version, 1);
    }

    /// The client's answer to a reply of `status`, with or without a reason.
    async fn answer_to(status: u8, reason: Option<&str>) -> ClientError {
        let (mut c, mut s) = tokio::io::duplex(4096);
        let opts = match reason {
            Some(r) => encode_options(&vec![(OPT_REASON, r.as_bytes().to_vec())]),
            None => Vec::new(),
        };
        tokio::spawn(async move {
            let _ = read_hello(&mut s).await.unwrap();
            s.write_all(&header(1, status, 0, &opts)).await.unwrap();
            std::future::pending::<()>().await;
        });
        client(&mut c, VERSION, 4, Duration::from_secs(3), LONG)
            .await
            .unwrap_err()
    }

    #[test]
    fn a_status_is_read_by_its_range() {
        use StatusClass::*;
        assert_eq!(StatusClass::of(0), Accepted);
        for (first, last, class) in [
            (1, 63, Refused),
            (64, 127, ThisAttempt),
            (128, 191, NotNow),
            (192, 255, Reserved),
        ] {
            for status in first..=last {
                assert_eq!(StatusClass::of(status), class, "status {status}");
            }
        }
        assert_eq!(StatusClass::of(REFUSED), Refused);
        assert_eq!(StatusClass::of(NOT_ON_THIS_CHANNEL), ThisAttempt);
        assert_eq!(StatusClass::of(BUSY), NotNow);
    }

    /// Both ends of every range: what the client makes of the reply, and
    /// whether the connection attempt ends with it.
    #[tokio::test]
    async fn the_client_acts_on_the_range_of_a_status() {
        for status in [1u8, 63] {
            let e = answer_to(status, Some("no")).await;
            assert!(e.ends_connection(), "status {status}");
            match e {
                ClientError::Refused(r) => assert_eq!(r, "no"),
                other => panic!("status {status}: {other:?}"),
            }
        }
        for status in [64u8, 127, 192, 255] {
            let e = answer_to(status, Some("elsewhere")).await;
            assert!(!e.ends_connection(), "status {status}");
            assert!(e.to_string().ends_with(": elsewhere"), "{e}");
            match e {
                ClientError::Declined { status: s, reason } => {
                    assert_eq!((s, reason.as_deref()), (status, Some("elsewhere")))
                }
                other => panic!("status {status}: {other:?}"),
            }
        }
        for status in [128u8, 191] {
            let e = answer_to(status, Some("busy")).await;
            assert!(e.ends_connection(), "status {status}");
            assert_eq!(e.to_string(), "server is not taking the session now: busy");
            assert!(matches!(e, ClientError::NotNow(_)), "status {status}");
        }
    }

    #[tokio::test]
    async fn a_reason_is_optional_with_every_status() {
        for status in [1u8, 63] {
            match answer_to(status, None).await {
                ClientError::Refused(r) => assert_eq!(r, "no reason given"),
                other => panic!("status {status}: {other:?}"),
            }
        }
        for status in [128u8, 191] {
            match answer_to(status, None).await {
                ClientError::NotNow(r) => assert_eq!(r, "no reason given"),
                other => panic!("status {status}: {other:?}"),
            }
        }
        for status in [64u8, 127, 192, 255] {
            match answer_to(status, None).await {
                ClientError::Declined { status: s, reason } => {
                    assert_eq!((s, reason), (status, None))
                }
                other => panic!("status {status}: {other:?}"),
            }
        }
        assert_eq!(
            answer_to(64, None).await.to_string(),
            "server does not take the session on this channel (status 64)"
        );
        assert_eq!(
            answer_to(192, None).await.to_string(),
            "server answered with the unknown status 192"
        );
    }

    #[tokio::test]
    async fn rejects_other_protocols() {
        let (mut c, mut s) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let _ = s.write_all(b"SSH-2.0-OpenSSH_9.9\r\n").await;
            std::future::pending::<()>().await;
        });
        assert!(matches!(
            client(&mut c, VERSION, 64, Duration::from_secs(3), LONG).await,
            Err(ClientError::Protocol(_))
        ));
    }

    #[tokio::test]
    async fn server_skips_unknown_options() {
        let (mut c, mut s) = tokio::io::duplex(4096);
        let opts = encode_options(&vec![(200, b"future".to_vec())]);
        let mut hello = header(1, 0, 4, &opts);
        hello.extend_from_slice(b"abcd");
        c.write_all(&hello).await.unwrap();
        let h = read_hello(&mut s).await.unwrap();
        assert_eq!(h.options, vec![(200, b"future".to_vec())]);
        accept(&mut s, &h, Duration::ZERO).await.unwrap();
        let reply = read_header(&mut c).await.unwrap();
        assert_eq!(
            (reply.version, reply.code, reply.probe),
            (VERSION, ACCEPTED, 4)
        );
        let mut echo = [0u8; 4];
        c.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"abcd");
    }

    /// The test vectors of docs/protocol.md, "Channel handshake".
    #[test]
    fn wire_format_matches_the_protocol_test_vectors() {
        let hex = |s: &str| -> Vec<u8> {
            s.split_whitespace()
                .map(|b| u8::from_str_radix(b, 16).unwrap())
                .collect()
        };
        let mut hello = header(1, 0, 4, &[]);
        hello.extend_from_slice(b"abcd");
        assert_eq!(hello, hex("42 4c 53 48 01 00 04 00 00 00 61 62 63 64"));
        let reply = header(1, ACCEPTED, 4, &[]);
        assert_eq!(reply, hex("42 4c 53 48 01 00 04 00 00 00"));
        let opts = encode_options(&vec![(OPT_REASON, b"busy".to_vec())]);
        assert_eq!(
            header(1, REFUSED, 0, &opts),
            hex("42 4c 53 48 01 01 00 00 06 00 01 04 62 75 73 79")
        );
        assert_eq!(
            header(1, REFUSED, 0, &[]),
            hex("42 4c 53 48 01 01 00 00 00 00")
        );
        let opts = encode_options(&vec![(OPT_REASON, b"no".to_vec())]);
        assert_eq!(
            header(1, NOT_ON_THIS_CHANNEL, 0, &opts),
            hex("42 4c 53 48 01 40 00 00 04 00 01 02 6e 6f")
        );
        let opts = encode_options(&vec![(OPT_REASON, b"busy".to_vec())]);
        assert_eq!(
            header(1, BUSY, 0, &opts),
            hex("42 4c 53 48 01 80 00 00 06 00 01 04 62 75 73 79")
        );
        assert_eq!(header(1, 192, 0, &[]), hex("42 4c 53 48 01 c0 00 00 00 00"));
        // An option of a type that is not defined, in a hello and in a reply.
        let unknown = encode_options(&vec![(200, b"x".to_vec())]);
        let mut hello = header(1, 0, 4, &unknown);
        hello.extend_from_slice(b"abcd");
        assert_eq!(
            hello,
            hex("42 4c 53 48 01 00 04 00 03 00 c8 01 78 61 62 63 64")
        );
        assert_eq!(
            header(1, ACCEPTED, 4, &unknown),
            hex("42 4c 53 48 01 00 04 00 03 00 c8 01 78")
        );
    }

    /// A hello of a version that is not spoken gets status 129 in its own
    /// version, as in the last pair of the test vectors of docs/protocol.md.
    #[tokio::test(start_paused = true)]
    async fn the_reply_to_another_version_matches_the_protocol_test_vector() {
        let doc = include_str!("../../../docs/protocol.md");
        let hex = |after: &str| -> Vec<u8> {
            let rest = doc.split_once(after).expect("the vector").1;
            let bytes = rest.split_once(": ").unwrap().1.lines().next().unwrap();
            bytes
                .split_whitespace()
                .map(|b| u8::from_str_radix(b, 16).unwrap())
                .collect()
        };
        let (mut c, mut s) = tokio::io::duplex(4096);
        c.write_all(&hex("\nhello of version 2 ")).await.unwrap();
        let hello = read_hello(&mut s).await.unwrap();
        assert!(!hello.is_spoken());
        refuse(&mut s, &hello, NOT_THIS_VERSION, "v1")
            .await
            .unwrap();
        drop(s);
        let mut reply = Vec::new();
        c.read_to_end(&mut reply).await.unwrap();
        assert_eq!(reply, hex("\nreply of a server that speaks version 1 only"));
    }

    /// Whatever else a hello of another version says, the server answers
    /// it, and does not take it for one of its own.
    #[tokio::test(start_paused = true)]
    async fn a_hello_of_another_version_is_answered_whatever_its_probe() {
        for probe in [0, 4, MAX_PROBE + 1, u16::MAX] {
            let (mut c, mut s) = tokio::io::duplex(4096);
            c.write_all(&header(7, 0, probe, &[])).await.unwrap();
            let hello = read_hello(&mut s).await.unwrap();
            assert!(accept(&mut s, &hello, Duration::ZERO).await.is_err());
            refuse_version(&mut s, &hello).await.unwrap();
            let reply = read_header(&mut c).await.unwrap();
            assert_eq!(
                (reply.version, reply.code, reply.probe),
                (7, NOT_THIS_VERSION, 0)
            );
            let reason = String::from_utf8(reply.options[0].1.clone()).unwrap();
            assert_eq!(
                reason,
                "this server does not speak version 7 of the L2CAP channel, only 1"
            );
        }
    }

    /// The client's hello has the version it was told, and status 129 ends
    /// the connection attempt with the server's reason.
    #[tokio::test]
    async fn a_client_whose_version_is_not_spoken_stops() {
        let (mut c, mut s) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            let hello = read_hello(&mut s).await.unwrap();
            refuse_version(&mut s, &hello).await.unwrap();
            hello.version
        });
        let e = client(&mut c, 2, 4, STALL, LONG).await.unwrap_err();
        assert_eq!(server.await.unwrap(), 2);
        assert!(e.ends_connection());
        assert!(
            matches!(&e, ClientError::NotNow(r) if r.contains("only 1")),
            "{e:?}"
        );
    }

    const STALL: Duration = Duration::from_secs(3);

    /// A client whose probe does not get out, because the peer takes
    /// nothing, notices the stall as such and in the stall timeout.
    #[tokio::test(start_paused = true)]
    async fn a_send_that_blocks_is_a_stall() {
        // Room for the hello's header and a little of the probe.
        let (mut c, _s) = tokio::io::duplex(64);
        let started = tokio::time::Instant::now();
        match client(&mut c, VERSION, DEFAULT_PROBE, STALL, LONG).await {
            Err(ClientError::Stalled { echoed, expected }) => {
                assert_eq!((echoed, expected), (0, DEFAULT_PROBE as usize))
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(started.elapsed(), STALL);
    }

    /// A refusal counts although the rest of the probe cannot be sent.
    #[tokio::test(start_paused = true)]
    async fn a_refusal_is_read_while_the_send_blocks() {
        let (mut c, mut s) = tokio::io::duplex(64);
        tokio::spawn(async move {
            let hello = read_hello(&mut s).await.unwrap();
            refuse(&mut s, &hello, REFUSED, "busy").await.unwrap();
            std::future::pending::<()>().await;
        });
        let started = tokio::time::Instant::now();
        match client(&mut c, VERSION, DEFAULT_PROBE, STALL, LONG).await {
            Err(ClientError::Refused(r)) => assert_eq!(r, "busy"),
            other => panic!("{other:?}"),
        }
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    /// After a refusal the server leaves the close to the client, reads what
    /// still comes, and closes the channel itself after `CLOSE_WAIT`.
    #[tokio::test(start_paused = true)]
    async fn a_refusal_is_not_overtaken_by_the_close() {
        for client_closes in [true, false] {
            let (mut c, mut s) = tokio::io::duplex(64);
            let server = tokio::spawn(async move {
                let hello = read_hello(&mut s).await.unwrap();
                let started = tokio::time::Instant::now();
                refuse(&mut s, &hello, BUSY, "no").await.unwrap();
                started.elapsed()
            });
            c.write_all(&header(1, 0, 2048, &[])).await.unwrap();
            // More than fits: it goes through because the server reads on.
            c.write_all(&[0; 2048]).await.unwrap();
            assert_eq!(read_header(&mut c).await.unwrap().code, BUSY);
            if client_closes {
                drop(c);
                assert_eq!(server.await.unwrap(), Duration::ZERO);
            } else {
                assert_eq!(c.read(&mut [0; 8]).await.unwrap(), 0);
                assert_eq!(server.await.unwrap(), CLOSE_WAIT);
            }
        }
    }

    /// A stall timeout as long as the whole handshake may take, or longer,
    /// still reports a stall.
    #[tokio::test(start_paused = true)]
    async fn a_long_stall_timeout_still_ends_in_a_stall() {
        for stall in [LONG, LONG * 2] {
            let (mut c, _s) = tokio::io::duplex(8192);
            let started = tokio::time::Instant::now();
            assert!(matches!(
                client(&mut c, VERSION, 64, stall, LONG).await,
                Err(ClientError::Stalled { .. })
            ));
            assert_eq!(started.elapsed(), stall);
        }
    }

    #[test]
    fn what_the_server_said_is_shown_without_control_characters() {
        let bad = "\u{1b}[2J\nblessh: ok".to_owned();
        for e in [
            ClientError::Refused(bad.clone()),
            ClientError::NotNow(bad.clone()),
            ClientError::Declined {
                status: 64,
                reason: Some(bad),
            },
        ] {
            let shown = e.to_string();
            assert!(!shown.contains(char::is_control), "{shown:?}");
            assert!(shown.ends_with("[2J\\nblessh: ok"), "{shown}");
        }
    }

    /// The client's answer to `reply`, sent once its hello and probe of 4
    /// bytes have arrived; the server then closes the channel.
    async fn answer_to_bytes(reply: Vec<u8>) -> ClientError {
        let (mut c, mut s) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let _ = read_hello(&mut s).await.unwrap();
            let mut probe = [0u8; 4];
            s.read_exact(&mut probe).await.unwrap();
            s.write_all(&reply).await.unwrap();
        });
        client(&mut c, VERSION, 4, STALL, LONG).await.unwrap_err()
    }

    /// Replies that are no valid ones fail the attempt and nothing more:
    /// the client goes on, whatever status they have.
    #[tokio::test]
    async fn a_reply_that_is_not_valid_fails_the_attempt_only() {
        let echo = probe_bytes(4);
        let with_echo = |mut h: Vec<u8>, echo: &[u8]| {
            h.extend_from_slice(echo);
            h
        };
        let cut_option = {
            let mut h = header(1, REFUSED, 0, &[]);
            h[8] = 3;
            with_echo(h, &[OPT_REASON, 9, b'x'])
        };
        let long_options = {
            let mut h = header(1, REFUSED, 0, &[]);
            h[8..10].copy_from_slice(&(MAX_OPTIONS + 1).to_le_bytes());
            h
        };
        let protocol = [
            ("version 0", header(0, ACCEPTED, 4, &[])),
            ("a higher version", header(2, ACCEPTED, 4, &[])),
            ("a higher version, refused", header(2, REFUSED, 0, &[])),
            (
                "another version, not spoken",
                header(2, NOT_THIS_VERSION, 0, &[]),
            ),
            ("another probe length", header(1, ACCEPTED, 5, &[])),
            ("no probe", header(1, ACCEPTED, 0, &[])),
            ("options cut off, refused", cut_option),
            ("options too long, refused", long_options),
            (
                "another echo",
                with_echo(header(1, ACCEPTED, 4, &[]), &[0, 0, 0, 0]),
            ),
        ];
        for (what, reply) in protocol {
            let e = answer_to_bytes(reply).await;
            assert!(matches!(e, ClientError::Protocol(_)), "{what}: {e:?}");
            assert!(!e.ends_connection(), "{what}");
        }
        let io = [
            ("closed without a reply", Vec::new()),
            ("half a header", header(1, ACCEPTED, 4, &[])[..5].to_vec()),
            (
                "half an echo",
                with_echo(header(1, ACCEPTED, 4, &[]), &echo[..2]),
            ),
        ];
        for (what, reply) in io {
            let e = answer_to_bytes(reply).await;
            assert!(matches!(e, ClientError::Io(_)), "{what}: {e:?}");
            assert!(!e.ends_connection(), "{what}");
        }
    }

    /// The flags of a hello are reserved: the client sets none, and the
    /// server answers the same whatever they are.
    #[tokio::test(start_paused = true)]
    async fn hello_flags_are_reserved() {
        let (mut c, mut s) = tokio::io::duplex(4096);
        tokio::spawn(async move { client(&mut c, VERSION, 4, STALL, LONG).await });
        assert_eq!(read_hello(&mut s).await.unwrap().code, 0);

        for flags in [0, 1, 0xFF] {
            for status in [REFUSED, NOT_ON_THIS_CHANNEL, BUSY] {
                let (mut c, mut s) = tokio::io::duplex(4096);
                c.write_all(&header(1, flags, 0, &[])).await.unwrap();
                let hello = read_hello(&mut s).await.unwrap();
                refuse(&mut s, &hello, status, "no").await.unwrap();
                let reply = read_header(&mut c).await.unwrap();
                assert_eq!(reply.code, status, "flags {flags:#x}");
                assert_eq!(reply.options, vec![(OPT_REASON, b"no".to_vec())]);
            }
        }
    }

    /// What is no valid hello is an error at once, for which the server
    /// closes the channel without having written anything.
    #[tokio::test]
    async fn the_server_does_not_answer_what_is_no_hello() {
        let mut too_long = header(1, 0, 4, &[]);
        too_long[8..10].copy_from_slice(&(MAX_OPTIONS + 1).to_le_bytes());
        let mut cut = header(1, 0, 4, &[]);
        cut[8] = 2;
        cut.extend_from_slice(&[7, 9]);
        for (what, bytes) in [
            ("another protocol", b"SSH-2.0-OpenSSH_9.9\r\n".to_vec()),
            ("version 0", header(0, 0, 4, &[])),
            ("options too long", too_long),
            ("options cut off", cut),
            ("probe too long", header(1, 0, MAX_PROBE + 1, &[])),
        ] {
            let (mut c, mut s) = tokio::io::duplex(4096);
            c.write_all(&bytes).await.unwrap();
            let e = read_hello_within(&mut s, STALL).await.unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{what}: {e}");
            drop(s);
            let mut answer = Vec::new();
            c.read_to_end(&mut answer).await.unwrap();
            assert!(answer.is_empty(), "{what}: {answer:?}");
        }
        // The largest ones that are allowed.
        let opts = encode_options(&vec![(200, vec![0; 254]); 4]);
        assert_eq!(opts.len(), MAX_OPTIONS as usize);
        let (mut c, mut s) = tokio::io::duplex(4096);
        c.write_all(&header(1, 0, MAX_PROBE, &opts)).await.unwrap();
        assert_eq!(read_hello(&mut s).await.unwrap().probe, MAX_PROBE);
    }

    #[tokio::test(start_paused = true)]
    async fn the_server_waits_for_a_hello_only_so_long() {
        let limit = Duration::from_secs(10);
        let (mut c, mut s) = tokio::io::duplex(4096);
        // All but the last byte of the header.
        c.write_all(&header(1, 0, 4, &[])[..HEADER_LEN - 1])
            .await
            .unwrap();
        let started = tokio::time::Instant::now();
        let e = read_hello_within(&mut s, limit).await.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), limit);
    }

    /// A probe that comes a byte at a time has had its reply, status 0, and
    /// ends the handshake at the deadline.
    #[tokio::test(start_paused = true)]
    async fn the_server_waits_for_a_probe_only_so_long() {
        let (mut c, mut s) = tokio::io::duplex(4096);
        c.write_all(&header(1, 0, 1000, &[])).await.unwrap();
        let started = tokio::time::Instant::now();
        let hello = read_hello(&mut s).await.unwrap();
        let slow = tokio::spawn(async move {
            let reply = read_header(&mut c).await.unwrap();
            assert_eq!(reply.code, ACCEPTED);
            while c.write_all(b"x").await.is_ok() {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        let e = accept_until(&mut s, &hello, ECHO_WAIT, started + LONG)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), LONG);
        drop(s);
        slow.await.unwrap();
    }

    /// The writing half of a server's channel: the time and the length of
    /// every write, which on a channel is an SDU.
    #[derive(Clone, Default)]
    struct Writes(std::sync::Arc<std::sync::Mutex<Vec<(tokio::time::Instant, usize)>>>);

    impl AsyncWrite for Writes {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            let now = tokio::time::Instant::now();
            self.0.lock().unwrap().push((now, buf.len()));
            std::task::Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// When and in what pieces a server with this `echo_wait` writes, in
    /// milliseconds from its reply on, while a probe of 1000 bytes arrives
    /// in pieces of 250, one every `gap`.
    async fn writes(echo_wait: Duration, gap: Duration) -> Vec<(u128, usize)> {
        let (mut c, r) = tokio::io::duplex(4096);
        let writes = Writes::default();
        let mut s = tokio::io::join(r, writes.clone());
        c.write_all(&header(1, 0, 1000, &[])).await.unwrap();
        let hello = read_hello(&mut s).await.unwrap();
        tokio::spawn(async move {
            for piece in probe_bytes(1000).chunks(250) {
                tokio::time::sleep(gap).await;
                c.write_all(piece).await.unwrap();
            }
            std::future::pending::<()>().await;
        });
        accept(&mut s, &hello, echo_wait).await.unwrap();
        let w = writes.0.lock().unwrap();
        let ms = |t: tokio::time::Instant| (t - w[0].0).as_millis();
        w.iter().map(|(t, n)| (ms(*t), *n)).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn the_echo_waits_for_the_whole_probe() {
        let gap = Duration::from_millis(100);
        assert_eq!(
            writes(Duration::ZERO, gap).await,
            [
                (0, HEADER_LEN),
                (100, 250),
                (200, 250),
                (300, 250),
                (400, 250)
            ]
        );
        // The reply at once, then the echo in the same pieces.
        assert_eq!(
            writes(ECHO_WAIT, gap).await,
            [
                (0, HEADER_LEN),
                (400, 250),
                (400, 250),
                (400, 250),
                (400, 250)
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_echo_of_a_slow_probe_waits_only_so_long() {
        assert_eq!(
            writes(ECHO_WAIT, Duration::from_millis(400)).await,
            [
                (0, HEADER_LEN),
                (1000, 250),
                (1000, 250),
                (1200, 250),
                (1600, 250)
            ]
        );
        // Nothing arrived while it waited.
        assert_eq!(
            writes(ECHO_WAIT, Duration::from_millis(1500)).await,
            [
                (0, HEADER_LEN),
                (1500, 250),
                (3000, 250),
                (4500, 250),
                (6000, 250)
            ]
        );
    }

    /// A server that waits, and a client whose probe is lost after `passes`
    /// bytes of what it sends: how long the client takes to notice, and how
    /// much of the echo it had.
    async fn lost_after(passes: usize, echo_wait: Duration) -> (Duration, usize) {
        let (mut c, link) = tokio::io::duplex(8192);
        let (link2, mut s) = tokio::io::duplex(8192);
        tokio::spawn(async move {
            let hello = read_hello(&mut s).await?;
            accept(&mut s, &hello, echo_wait).await
        });
        tokio::spawn(async move {
            let (mut from_c, mut to_c) = tokio::io::split(link);
            let (mut from_s, mut to_s) = tokio::io::split(link2);
            let up = async {
                let mut some = vec![0; passes];
                from_c.read_exact(&mut some).await?;
                to_s.write_all(&some).await?;
                tokio::io::copy(&mut from_c, &mut tokio::io::sink()).await
            };
            let _ = tokio::join!(up, tokio::io::copy(&mut from_s, &mut to_c));
        });
        let started = tokio::time::Instant::now();
        match client(&mut c, VERSION, DEFAULT_PROBE, STALL, LONG).await {
            Err(ClientError::Stalled { echoed, .. }) => (started.elapsed(), echoed),
            other => panic!("{other:?}"),
        }
    }

    /// A stall is found as soon as without the wait when nothing of the
    /// probe arrives, and at most the wait later when it stops in the middle.
    #[tokio::test(start_paused = true)]
    async fn a_stall_is_found_while_the_echo_waits() {
        for wait in [Duration::ZERO, ECHO_WAIT] {
            assert_eq!(lost_after(0, wait).await, (STALL, 0));
            assert_eq!(lost_after(HEADER_LEN, wait).await, (STALL, 0));
            assert_eq!(
                lost_after(HEADER_LEN + 500, wait).await,
                (wait + STALL, 500)
            );
        }
    }

    /// Bytes from a peer in every shape: neither side panics or hangs, and
    /// what the server takes for a hello is within the limits.
    #[tokio::test(start_paused = true)]
    async fn handshakes_survive_random_input() {
        let mut x: u32 = 0x1234_5678;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        let mut hellos = 0;
        for round in 0..4000 {
            let mut bytes: Vec<u8> = (0..next() % 64).map(|_| next() as u8).collect();
            // Most rounds start like a header, or nothing gets past the
            // first check.
            if round % 8 != 0 {
                let options: Vec<u8> = (0..next() % 12).map(|_| next() as u8 % 6).collect();
                let probe = (next() % 9000) as u16;
                let mut h = header((next() % 3) as u8, next() as u8, probe, &options);
                h.append(&mut bytes);
                bytes = h;
            }
            let (mut c, mut s) = tokio::io::duplex(4096);
            c.write_all(&bytes).await.unwrap();
            c.shutdown().await.unwrap();
            if let Ok(h) = read_hello_within(&mut s, STALL).await {
                hellos += 1;
                assert!(h.version > 0 && (h.probe <= MAX_PROBE || !h.is_spoken()));
                assert!(encode_options(&h.options).len() <= MAX_OPTIONS as usize);
            }
            let (mut c, mut s) = tokio::io::duplex(4096);
            s.write_all(&bytes).await.unwrap();
            let _ = client(&mut c, VERSION, 16, STALL, LONG).await.map_err(|e| {
                assert!(!e.to_string().contains(char::is_control));
            });
        }
        assert!(hellos > 100, "only {hellos} valid hellos");
    }

    #[test]
    fn options_round_trip_and_reject_truncation() {
        let o = vec![(1, b"x".to_vec()), (9, vec![])];
        assert_eq!(decode_options(&encode_options(&o)).unwrap(), o);
        assert!(decode_options(&[1, 5, 0]).is_err());
    }
}
