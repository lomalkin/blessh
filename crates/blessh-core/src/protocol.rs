//! BleStream v1 wire format. See `docs/protocol.md` for the normative description.

use uuid::Uuid;

/// Primary GATT service exposed by the server.
pub const SERVICE_UUID: Uuid = Uuid::from_u128(0x5b1e7e00_6d2c_4f4a_9a3e_2c1b0e8f4a10);
/// Read-only server information (`key=value` pairs separated by `;`).
pub const INFO_UUID: Uuid = Uuid::from_u128(0x5b1e7e01_6d2c_4f4a_9a3e_2c1b0e8f4a10);
/// Client to server stream (write / write-without-response).
pub const RX_UUID: Uuid = Uuid::from_u128(0x5b1e7e02_6d2c_4f4a_9a3e_2c1b0e8f4a10);
/// Server to client stream (notify).
pub const TX_UUID: Uuid = Uuid::from_u128(0x5b1e7e03_6d2c_4f4a_9a3e_2c1b0e8f4a10);
/// PSM of the server's L2CAP channel as a little-endian u16 (read). The UUID
/// is Apple's `CBUUIDL2CAPPSMCharacteristicString`, which iOS and macOS
/// clients look for; INFO carries the same value as `psm`.
pub const PSM_UUID: Uuid = Uuid::from_u128(0xabdd3056_28fa_441d_a470_55a75a52553a);

pub const VERSION: u8 = 1;
/// Every version of the GATT stream this implementation speaks, as client
/// and as server.
pub const VERSIONS: &[u8] = &[VERSION];
pub const MAGIC: [u8; 4] = *b"BLTM";

/// Frame header: type (1 byte) + sequence number (u16 little endian).
pub const HEADER_LEN: usize = 3;
/// Smallest usable frame size (ATT MTU 23 minus the 3 byte ATT header).
pub const MIN_FRAME: usize = 20;
/// Upper bound for a frame. Below the 512 byte ATT value limit because
/// BlueZ as GATT client drops writes without response above ~510 bytes
/// (seen with BlueZ 5.66 and EATT enabled).
pub const MAX_FRAME: usize = 500;

pub const T_HELLO: u8 = 0x01;
pub const T_DATA: u8 = 0x02;
pub const T_CREDIT: u8 = 0x03;
pub const T_CLOSE: u8 = 0x04;

const HELLO_LEN: usize = 10;

/// Reason codes carried by CLOSE frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CloseReason {
    Normal = 0,
    Busy = 1,
    ProtocolError = 2,
    SessionUnavailable = 3,
    Timeout = 4,
}

impl CloseReason {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Normal,
            1 => Self::Busy,
            2 => Self::ProtocolError,
            3 => Self::SessionUnavailable,
            4 => Self::Timeout,
            _ => Self::ProtocolError,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Hello {
        version: u8,
        flags: u8,
        window: u32,
    },
    Data(Vec<u8>),
    Credit(u32),
    Close {
        reason: CloseReason,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    TooShort,
    UnknownType(u8),
    BadHello,
    BadCredit,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort => write!(f, "frame shorter than header"),
            Self::UnknownType(t) => write!(f, "unknown frame type 0x{t:02x}"),
            Self::BadHello => write!(f, "malformed HELLO"),
            Self::BadCredit => write!(f, "malformed CREDIT"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl Frame {
    pub fn encode(&self, seq: u16) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload_len());
        let ty = match self {
            Frame::Hello { .. } => T_HELLO,
            Frame::Data(_) => T_DATA,
            Frame::Credit(_) => T_CREDIT,
            Frame::Close { .. } => T_CLOSE,
        };
        out.push(ty);
        out.extend_from_slice(&seq.to_le_bytes());
        match self {
            Frame::Hello {
                version,
                flags,
                window,
            } => {
                out.extend_from_slice(&MAGIC);
                out.push(*version);
                out.push(*flags);
                out.extend_from_slice(&window.to_le_bytes());
            }
            Frame::Data(d) => out.extend_from_slice(d),
            Frame::Credit(n) => out.extend_from_slice(&n.to_le_bytes()),
            Frame::Close { reason, message } => {
                out.push(*reason as u8);
                out.extend_from_slice(message.as_bytes());
            }
        }
        out
    }

    fn payload_len(&self) -> usize {
        match self {
            Frame::Hello { .. } => HELLO_LEN,
            Frame::Data(d) => d.len(),
            Frame::Credit(_) => 4,
            Frame::Close { message, .. } => 1 + message.len(),
        }
    }

    /// Decodes a frame, returning its sequence number and contents.
    pub fn decode(pkt: &[u8]) -> Result<(u16, Frame), DecodeError> {
        if pkt.len() < HEADER_LEN {
            return Err(DecodeError::TooShort);
        }
        let seq = u16::from_le_bytes([pkt[1], pkt[2]]);
        let p = &pkt[HEADER_LEN..];
        let frame = match pkt[0] {
            T_HELLO => {
                if p.len() < HELLO_LEN || p[..4] != MAGIC {
                    return Err(DecodeError::BadHello);
                }
                Frame::Hello {
                    version: p[4],
                    flags: p[5],
                    window: u32::from_le_bytes([p[6], p[7], p[8], p[9]]),
                }
            }
            T_DATA => Frame::Data(p.to_vec()),
            T_CREDIT => {
                if p.len() != 4 {
                    return Err(DecodeError::BadCredit);
                }
                Frame::Credit(u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
            }
            T_CLOSE => {
                let reason = p
                    .first()
                    .map(|r| CloseReason::from_u8(*r))
                    .unwrap_or(CloseReason::Normal);
                let message = p.get(1..).map(close_text).unwrap_or_default();
                Frame::Close { reason, message }
            }
            t => return Err(DecodeError::UnknownType(t)),
        };
        Ok((seq, frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let frames = [
            Frame::Hello {
                version: 1,
                flags: 0,
                window: 16384,
            },
            Frame::Data(b"hello".to_vec()),
            Frame::Data(Vec::new()),
            Frame::Credit(4096),
            Frame::Close {
                reason: CloseReason::Busy,
                message: "busy".into(),
            },
        ];
        for (i, f) in frames.iter().enumerate() {
            let enc = f.encode(i as u16 * 1000);
            let (seq, dec) = Frame::decode(&enc).unwrap();
            assert_eq!(seq, i as u16 * 1000);
            assert_eq!(&dec, f);
        }
    }

    #[test]
    fn test_vectors() {
        // Shared with the Android implementation (BleStreamTest.kt).
        assert_eq!(
            Frame::Hello {
                version: 1,
                flags: 0,
                window: 0x4000
            }
            .encode(0),
            [0x01, 0x00, 0x00, b'B', b'L', b'T', b'M', 0x01, 0x00, 0x00, 0x40, 0x00, 0x00]
        );
        assert_eq!(
            Frame::Data(vec![0x61, 0x62]).encode(0x0102),
            [0x02, 0x02, 0x01, 0x61, 0x62]
        );
        assert_eq!(
            Frame::Credit(0x01020304).encode(7),
            [0x03, 0x07, 0x00, 0x04, 0x03, 0x02, 0x01]
        );
        assert_eq!(
            Frame::Close {
                reason: CloseReason::Normal,
                message: "ok".into()
            }
            .encode(9),
            [0x04, 0x09, 0x00, 0x00, b'o', b'k']
        );
    }

    /// More test vectors of docs/protocol.md: what a receiver ignores.
    #[test]
    fn hello_flags_and_trailing_bytes_are_ignored() {
        let hello = [
            0x01, 0x00, 0x00, b'B', b'L', b'T', b'M', 0x01, 0x80, 0x00, 0x40, 0x00, 0x00, 0xaa,
            0xbb,
        ];
        assert_eq!(
            Frame::decode(&hello),
            Ok((
                0,
                Frame::Hello {
                    version: 1,
                    flags: 0x80,
                    window: 0x4000
                }
            ))
        );
        // CLOSE without a payload is a normal close.
        assert_eq!(
            Frame::decode(&[0x04, 0x03, 0x00]),
            Ok((
                3,
                Frame::Close {
                    reason: CloseReason::Normal,
                    message: String::new()
                }
            ))
        );
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(Frame::decode(&[1, 2]), Err(DecodeError::TooShort));
        assert_eq!(Frame::decode(&[9, 0, 0]), Err(DecodeError::UnknownType(9)));
        assert_eq!(
            Frame::decode(&[1, 0, 0, b'X', b'L', b'T', b'M', 1, 0, 0, 0, 0, 0]),
            Err(DecodeError::BadHello)
        );
        assert_eq!(Frame::decode(&[3, 0, 0, 1]), Err(DecodeError::BadCredit));
    }
}

/// CLOSE message bytes as text; invalid UTF-8 is replaced.
#[cfg(not(kani))]
fn close_text(m: &[u8]) -> String {
    String::from_utf8_lossy(m).into_owned()
}

/// Model checking treats the CLOSE text as opaque: std's UTF-8 decoder is
/// trusted, and unrolling it for symbolic bytes exhausts the solver.
#[cfg(kani)]
fn close_text(_m: &[u8]) -> String {
    String::new()
}

/// Makes text that came from the peer (names, reasons, CLOSE messages) safe
/// to show and to log: control characters are escaped, so it cannot steer a
/// terminal, start new journal entries or set their priority, and the
/// length is bounded.
pub fn printable(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().take(200) {
        match c {
            // Quotes are harmless and usual in text for people.
            '\'' | '"' => out.push(c),
            _ => out.extend(c.escape_debug()),
        }
    }
    if s.chars().count() > 200 {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod printable_tests {
    use super::printable;

    #[test]
    fn escapes_control_characters() {
        assert_eq!(printable("ok"), "ok");
        assert_eq!(printable("it isn't \"on\""), "it isn't \"on\"");
        assert_eq!(printable("a\n<3>fake entry"), "a\\n<3>fake entry");
        assert_eq!(printable("\u{1b}[2J"), "\\u{1b}[2J");
        assert_eq!(printable(&"x".repeat(300)).len(), 203);
    }
}

/// What a server says in INFO so that a client can choose a channel that
/// does not stall (docs/protocol.md, "Choosing the channel"). The default
/// says nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct Hints<'a> {
    /// The server's receive MTU on each of its channels, in their order.
    pub psm_mtu: &'a [u16],
    /// The server's controller is known to have no LE Data Length
    /// Extension.
    pub no_dle: bool,
    /// The largest SDU a client whose controller has no LE Data Length
    /// Extension should ask this server for, when the server's stack is
    /// known to stall sending larger ones to such a client.
    pub s2c_sdu: Option<u16>,
}

/// Value of the INFO characteristic. `mtu` is the ATT MTU of the bearer the
/// read arrived on, for clients that cannot query it; `busy` says that
/// another device holds the GATT stream; `psms` are the server's L2CAP
/// channels in the order clients try them, with the versions of the channel
/// this implementation speaks. A key whose value is its default is left out.
pub fn info(name: &str, mtu: u16, busy: bool, psms: &[u16], hints: &Hints) -> String {
    let list = |values: &[u16]| {
        let values: Vec<String> = values.iter().map(u16::to_string).collect();
        values.join(",")
    };
    let mut out = format!("name={name};mtu={mtu}");
    if busy {
        out.push_str(";busy=1");
    }
    if !psms.is_empty() {
        out.push_str(&format!(
            ";psm={};chan={}",
            list(psms),
            crate::versions::list(crate::channel::VERSIONS)
        ));
        if hints.psm_mtu.len() == psms.len() {
            out.push_str(&format!(";psm_mtu={}", list(hints.psm_mtu)));
        }
    }
    if hints.no_dle {
        out.push_str(";dle=0");
    }
    if let Some(n) = hints.s2c_sdu {
        out.push_str(&format!(";s2c_sdu={n}"));
    }
    out
}

/// Longest INFO value: the limit of an attribute value.
pub const MAX_INFO: usize = 512;

/// Value of a key in an INFO value; of a key that occurs twice, the first.
pub fn info_value<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    info.split(';')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

/// A number of an INFO value: one to five decimal digits, at most 65535.
/// Anything else is a value this client does not understand.
pub(crate) fn number(v: &str) -> Option<u16> {
    if v.is_empty() || v.len() > 5 || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    v.parse().ok()
}

/// Whether an INFO value says another client holds the GATT stream.
pub fn info_busy(info: &str) -> bool {
    info_value(info, "busy") == Some("1")
}

/// Whether the server's controller has the LE Data Length Extension as
/// far as INFO tells: false only when it says `dle=0`.
pub fn info_dle(info: &str) -> bool {
    info_value(info, "dle") != Some("0")
}

/// Smallest MTU of an LE credit based channel.
pub const MIN_MTU: u16 = 23;

/// A receive MTU given on a command line.
pub fn parse_mtu(s: &str) -> Result<u16, String> {
    match s.parse() {
        Ok(mtu) if mtu >= MIN_MTU => Ok(mtu),
        _ => Err(format!(
            "{s:?} is not a receive MTU: a number from {MIN_MTU} to {}",
            u16::MAX
        )),
    }
}

/// A receive MTU of at most this many bytes is a small one: SDUs of this
/// size were seen to pass where large ones stall. It is the reduced receive
/// MTU of the clients here, what makes a channel of `psm_mtu` one for a
/// sender that stalls, and what gives an attempt the short probe.
pub const SMALL_MTU: u16 = 64;

/// How many of the server's channels a client uses: as many as every client
/// has to try if needed. It may use more, but INFO comes from a device that
/// is not authenticated, and every channel costs attempts.
pub const MAX_CHANNELS: usize = 4;

/// The PSMs of LE channels that are assigned at run time; the lower ones
/// belong to registered protocols.
pub const DYNAMIC_PSMS: std::ops::RangeInclusive<u16> = 0x80..=0xFF;

/// The `s2c_sdu` of INFO: the largest SDU a client whose controller has no
/// LE Data Length Extension should ask this server for. None when INFO
/// has no such key or a value that is no receive MTU.
pub fn info_s2c_sdu(info: &str) -> Option<u16> {
    info_value(info, "s2c_sdu")
        .and_then(number)
        .filter(|n| *n >= MIN_MTU)
}

/// The server's L2CAP channels from an INFO value, in the order of `psm`,
/// each with the server's receive MTU on it when `psm_mtu` tells; empty if
/// it offers none or no version of them that this client speaks (`chan`,
/// see `versions`). A `psm_mtu`
/// whose length differs from that of `psm`, or with an element that is no
/// receive MTU, is ignored. Elements of `psm` that are no dynamic PSM, or
/// that repeat one, are skipped; of the others the first `MAX_CHANNELS`.
pub fn info_channels(info: &str) -> Vec<(u16, Option<u16>)> {
    if crate::versions::channel_version(info, crate::channel::VERSIONS).is_none() {
        return Vec::new();
    }
    let psms: Vec<&str> = info_value(info, "psm")
        .unwrap_or_default()
        .split(',')
        .collect();
    let mtus: Option<Vec<u16>> = info_value(info, "psm_mtu")
        .and_then(|v| {
            v.split(',')
                .map(|m| number(m).filter(|m| *m >= MIN_MTU))
                .collect()
        })
        .filter(|m: &Vec<u16>| m.len() == psms.len());
    let mut channels: Vec<(u16, Option<u16>)> = Vec::new();
    for (i, p) in psms.iter().enumerate() {
        let Some(psm) = number(p).filter(|p| DYNAMIC_PSMS.contains(p)) else {
            continue;
        };
        if channels.len() < MAX_CHANNELS && channels.iter().all(|(p, _)| *p != psm) {
            channels.push((psm, mtus.as_ref().map(|m| m[i])));
        }
    }
    channels
}

/// Whether `psm` lists a channel at all, in whatever version.
pub fn offers_channels(info: &str) -> bool {
    info_value(info, "psm").is_some_and(|v| {
        v.split(',')
            .filter_map(number)
            .any(|p| DYNAMIC_PSMS.contains(&p))
    })
}

/// The server's L2CAP channels from an INFO value, in the order of `psm`;
/// empty if it offers none a client can use.
pub fn info_psms(info: &str) -> Vec<u16> {
    info_channels(info).into_iter().map(|(p, _)| p).collect()
}

/// What a client knows about itself when it chooses its attempts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Client {
    /// Its usual receive MTU; None for a client that cannot choose its
    /// receive MTU.
    pub receive_mtu: Option<u16>,
    /// Whether the controller that carries the link has the LE Data
    /// Length Extension; None when the client cannot tell.
    pub dle: Option<bool>,
    /// Its Bluetooth stack is one for which a server would send
    /// `s2c_sdu`.
    pub stalls: bool,
}

/// One attempt of a client: a channel of the server and the client's
/// receive MTU on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attempt {
    pub psm: u16,
    /// The receive MTU the client asks for; None when it cannot choose.
    pub receive_mtu: Option<u16>,
    /// The smaller of the two receive MTUs of the attempt that are at most
    /// `SMALL_MTU`, when one is: the size of a probe of one SDU. A receive
    /// MTU above that, hinted by `s2c_sdu` or not, gets the usual probe.
    pub small: Option<u16>,
}

impl std::fmt::Display for Attempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.receive_mtu {
            Some(mtu) => write!(f, "{}/{mtu}", self.psm),
            None => write!(f, "{}", self.psm),
        }
    }
}

/// The receive MTUs a client that can choose asks for, largest first: its
/// usual one and `SMALL_MTU`, or its usual one alone if that is small.
fn own_mtus(usual: u16) -> Vec<u16> {
    if usual > SMALL_MTU {
        vec![usual, SMALL_MTU]
    } else {
        vec![usual]
    }
}

/// The attempts of a client in the order to make them, and whether INFO
/// and the client's controller moved one to the front (docs/protocol.md,
/// "Choosing the channel").
///
/// Every channel of INFO with one receive MTU, then every channel with the
/// next. Two things change the order, each on its own:
///
/// * the receive MTU to start with, when INFO has `s2c_sdu=N` and the
///   client's controller is known to have no LE Data Length Extension: the
///   largest of the client's own that is at most N, or N if none is;
/// * the channel to start with, when the client's own stack stalls and INFO
///   says `dle=0`: the first one whose `psm_mtu` is small.
pub fn attempts(info: &str, client: &Client) -> (Vec<Attempt>, bool) {
    let mut channels = info_channels(info);
    let mut hinted = false;
    if client.stalls && !info_dle(info) {
        let small = channels
            .iter()
            .position(|(_, mtu)| mtu.is_some_and(|m| m <= SMALL_MTU));
        if let Some(i) = small.filter(|i| *i > 0) {
            let first = channels.remove(i);
            channels.insert(0, first);
            hinted = true;
        }
    }
    let mut mtus: Vec<Option<u16>> = match client.receive_mtu {
        Some(usual) => own_mtus(usual).into_iter().map(Some).collect(),
        None => vec![None],
    };
    if let (Some(usual), Some(false), Some(n)) =
        (client.receive_mtu, client.dle, info_s2c_sdu(info))
    {
        let first = own_mtus(usual).into_iter().find(|m| *m <= n).unwrap_or(n);
        if first != usual {
            mtus.retain(|m| *m != Some(first));
            mtus.insert(0, Some(first));
            hinted = !channels.is_empty();
        }
    }
    let list = mtus
        .iter()
        .flat_map(|ours| {
            channels
                .iter()
                .map(move |(psm, theirs)| (*psm, *theirs, *ours))
        })
        .map(|(psm, theirs, ours)| Attempt {
            psm,
            receive_mtu: ours,
            small: [ours, theirs]
                .into_iter()
                .flatten()
                .filter(|m| *m <= SMALL_MTU)
                .min(),
        })
        .collect();
    (list, hinted)
}

/// What a client says when no channel passed the handshake and there is no
/// GATT stream to fall back to (`no_gatt` says why not). When every
/// attempt stalled, the hints of INFO that explain it are named.
pub fn no_transport(info: &str, all_stalled: bool, no_gatt: &str, client: &Client) -> String {
    if !all_stalled {
        return format!("no L2CAP channel of the server works, and {no_gatt}");
    }
    let mut msg = format!("every channel stalled, and {no_gatt}");
    if let Some(n) = info_s2c_sdu(info) {
        msg.push_str(
            "; the server says that its Bluetooth stack may stall towards a controller \
             without LE Data Length Extension",
        );
        let asked = attempts(info, client)
            .0
            .iter()
            .filter_map(|a| a.receive_mtu)
            .filter(|m| *m <= n)
            .max();
        match asked {
            Some(m) => msg.push_str(&format!(
                " (s2c_sdu={n}), and asking it for SDUs of at most {m} bytes did not help"
            )),
            None => msg.push_str(&format!(
                " unless it is asked for SDUs of at most {n} bytes (s2c_sdu={n})"
            )),
        }
    }
    if client.stalls && !info_dle(info) {
        msg.push_str(
            "; the server says that its controller has no LE Data Length Extension (dle=0), \
             towards which this machine's Bluetooth stack may stall",
        );
    }
    msg
}

/// What a client says when INFO offers it neither a channel it can use nor
/// the GATT stream.
pub const NOTHING_OFFERED: &str =
    "the server offers no L2CAP channel that this client can use, and has no GATT stream";

/// The server's name in INFO; None when there is none, or one that breaks
/// the rules for names.
pub fn info_name(info: &str) -> Option<&str> {
    info_value(info, "name").filter(|n| crate::name::check(n).is_ok())
}

/// The INFO values that devices are reading. A long value is read in
/// several parts, and all of them have to come from the value that the read
/// at offset 0 found: `mtu` and `busy` can change in between.
pub struct LongReads<K> {
    values: std::collections::HashMap<K, (std::time::Instant, Vec<u8>)>,
}

/// How long a value is kept for a device: a read takes seconds at most.
const READ_KEPT: std::time::Duration = std::time::Duration::from_secs(60);

impl<K> Default for LongReads<K> {
    fn default() -> Self {
        Self {
            values: std::collections::HashMap::new(),
        }
    }
}

impl<K: std::hash::Hash + Eq> LongReads<K> {
    /// The value to go on with for a read of `device` at `offset`; None when
    /// a new one has to be made (and given to `keep`).
    pub fn value(&self, device: &K, offset: u16) -> Option<Vec<u8>> {
        if offset == 0 {
            return None;
        }
        self.values.get(device).map(|(_, v)| v.clone())
    }

    /// Keeps the value that a read of `device` started with.
    pub fn keep(&mut self, device: K, value: &[u8]) {
        self.values.retain(|_, (at, _)| at.elapsed() < READ_KEPT);
        self.values
            .insert(device, (std::time::Instant::now(), value.to_vec()));
    }
}

/// The part of an attribute value a read at `offset` returns (ATT Read Blob
/// continues a value longer than the MTU); `None` if the offset is past the
/// end.
pub fn read_at(value: &[u8], offset: u16) -> Option<&[u8]> {
    value.get(usize::from(offset)..)
}

#[cfg(test)]
mod info_tests {
    use super::{
        attempts, info, info_busy, info_channels, info_dle, info_psms, info_s2c_sdu, no_transport,
        read_at, Client, Hints, LongReads, MAX_INFO,
    };

    #[test]
    fn a_long_read_is_served_from_one_value() {
        // As a server does: `busy` appears while two devices read.
        let mut reads = LongReads::default();
        let mut read = |device: u8, offset: u16, now: &str| {
            let v = reads.value(&device, offset).unwrap_or_else(|| {
                reads.keep(device, now.as_bytes());
                now.as_bytes().to_vec()
            });
            String::from_utf8(read_at(&v, offset).unwrap().to_vec()).unwrap()
        };
        let (before, after) = (
            "name=pi;mtu=23;psm=128;chan=1",
            "name=pi;mtu=23;busy=1;psm=128;chan=1",
        );
        assert_eq!(read(1, 0, before), before);
        assert_eq!(read(1, 22, after), before[22..]);
        assert_eq!(read(2, 0, after), after);
        assert_eq!(read(1, 22, after), before[22..]);
        assert_eq!(read(2, 22, before), after[22..]);
        // The next read starts over.
        assert_eq!(read(1, 0, after), after);
        assert_eq!(read(1, 22, before), after[22..]);
        // A part of a read whose start was not seen.
        assert_eq!(read(3, 5, before), before[5..]);
    }

    #[test]
    fn a_name_that_breaks_the_rules_is_none() {
        assert_eq!(super::info_name("name=my-pi;chan=1"), Some("my-pi"));
        for i in ["chan=1", "name=", "name=-pi", "name=a b", "name=a\u{1b}[2J"] {
            assert_eq!(super::info_name(i), None, "{i:?}");
        }
    }

    #[test]
    fn info_value() {
        let none = Hints::default();
        assert_eq!(info("pi", 517, false, &[], &none), "name=pi;mtu=517");
        assert_eq!(info("pi", 23, true, &[], &none), "name=pi;mtu=23;busy=1");
        assert_eq!(
            info("pi", 23, false, &[0x81, 0x83], &none),
            "name=pi;mtu=23;psm=129,131;chan=1"
        );
    }

    #[test]
    fn info_hints_are_sent_when_they_differ_from_the_default() {
        let linux = Hints {
            psm_mtu: &[1024, 64],
            no_dle: true,
            s2c_sdu: None,
        };
        // The INFO test vector of docs/protocol.md.
        assert_eq!(
            info("my-pi", 517, false, &[128, 129], &linux),
            "name=my-pi;mtu=517;psm=128,129;chan=1;psm_mtu=1024,64;dle=0"
        );
        assert_eq!(
            info(
                "pi",
                23,
                false,
                &[128, 129],
                &Hints {
                    no_dle: false,
                    ..linux
                }
            ),
            "name=pi;mtu=23;psm=128,129;chan=1;psm_mtu=1024,64"
        );
        let mac = Hints {
            s2c_sdu: Some(64),
            ..Hints::default()
        };
        assert_eq!(
            info("my-mac", 515, false, &[192], &mac) + ";gatt=0",
            "name=my-mac;mtu=515;psm=192;chan=1;s2c_sdu=64;gatt=0"
        );
        // A list that does not match the channels is not sent.
        assert_eq!(
            info("pi", 23, false, &[128], &linux),
            "name=pi;mtu=23;psm=128;chan=1;dle=0"
        );
        assert_eq!(info("pi", 23, false, &[], &linux), "name=pi;mtu=23;dle=0");
    }

    #[test]
    fn the_longest_info_fits_an_attribute() {
        let all = Hints {
            psm_mtu: &[65535, 65535],
            no_dle: true,
            s2c_sdu: Some(65535),
        };
        let longest = info(&"n".repeat(29), 65535, true, &[65535, 65535], &all);
        assert!(longest.len() + ";gatt=0".len() <= MAX_INFO, "{longest}");
    }

    #[test]
    fn receive_mtus_from_a_command_line() {
        assert_eq!(super::parse_mtu("23"), Ok(23));
        assert_eq!(super::parse_mtu("65535"), Ok(65535));
        for bad in ["", "0", "22", "65536", "-1", " 64", "1024,64", "small"] {
            let e = super::parse_mtu(bad).unwrap_err();
            assert!(e.contains("from 23 to 65535"), "{bad:?}: {e}");
        }
    }

    #[test]
    fn info_hint_values() {
        assert!(info_dle("name=pi"));
        assert!(info_dle("name=pi;dle=1"));
        assert!(info_dle("name=pi;dle=2"));
        assert!(!info_dle("name=pi;dle=0"));
        assert_eq!(info_s2c_sdu("name=pi"), None);
        assert_eq!(info_s2c_sdu("name=mac;s2c_sdu=64;gatt=0"), Some(64));
        assert_eq!(info_s2c_sdu("name=mac;s2c_sdu=23"), Some(23));
        // Values this client does not understand mean what absence means.
        for v in ["small", "", "0", "22", "+64", " 64", "64 ", "0x40", "65536"] {
            assert_eq!(info_s2c_sdu(&format!("s2c_sdu={v}")), None, "{v:?}");
        }
        // Any receive MTU is a value, not only a small one.
        for n in [65, 200, 1024, 65535] {
            assert_eq!(info_s2c_sdu(&format!("s2c_sdu={n}")), Some(n));
        }
        assert_eq!(info_s2c_sdu("s2c_sdu=00064"), Some(64));
        assert_eq!(info_s2c_sdu("s2c_sdu=000064"), None);
    }

    #[test]
    fn info_channel_mtus() {
        assert_eq!(
            info_channels("psm=128,129;chan=1;psm_mtu=1024,64"),
            vec![(128, Some(1024)), (129, Some(64))]
        );
        assert_eq!(
            info_channels("psm=128,129;chan=1"),
            vec![(128, None), (129, None)]
        );
        // A list of another length, or with something else than receive
        // MTUs.
        for list in ["1024", "1024,64,23", "1024,x", "1024,", "0,64", "1024,22"] {
            assert_eq!(
                info_channels(&format!("psm=128,129;chan=1;psm_mtu={list}")),
                vec![(128, None), (129, None)],
                "{list}"
            );
        }
        // The values stay with their channels when a PSM is not usable.
        assert_eq!(
            info_channels("psm=0,133;chan=1;psm_mtu=1024,64"),
            vec![(133, Some(64))]
        );
        // Only dynamic PSMs, each once, the first four of them.
        assert_eq!(
            info_channels("psm=1,127,128,255,256,65535,65536,128;chan=1"),
            vec![(128, None), (255, None)]
        );
        assert_eq!(
            info_channels("psm=128,128,129,x,130,131,132;chan=1;psm_mtu=64,65,66,67,68,69,70"),
            vec![
                (128, Some(64)),
                (129, Some(66)),
                (130, Some(68)),
                (131, Some(69))
            ]
        );
        assert_eq!(info_channels("psm=128;psm_mtu=64"), Vec::new());
    }

    /// The lists of docs/protocol.md, "Reading INFO", read from the
    /// document itself.
    #[test]
    fn lists_match_the_protocol_test_vectors() {
        let doc = include_str!("../../../docs/protocol.md");
        let mut checked = 0;
        for line in doc.lines().filter(|l| l.starts_with("psm=")) {
            let (info, expected) = line.split_once(" : ").expect("a vector");
            let list: Vec<String> = info_channels(info.trim())
                .iter()
                .map(|(psm, mtu)| match mtu {
                    Some(m) => format!("{psm}/{m}"),
                    None => psm.to_string(),
                })
                .collect();
            assert_eq!(list.join(" "), expected.trim(), "{info}");
            checked += 1;
        }
        assert_eq!(checked, 7, "test vectors read from the document");
    }

    const USUAL: u16 = 1024;

    /// The clients of the test vectors of docs/protocol.md, "Choosing the
    /// channel".
    fn client(kind: char) -> Client {
        let (receive_mtu, dle, stalls) = match kind {
            // Chooses its receive MTU; its controller has no extension.
            'N' => (Some(USUAL), Some(false), false),
            // Chooses its receive MTU; its controller has the extension.
            'E' => (Some(USUAL), Some(true), false),
            // Chooses its receive MTU; cannot ask its controller.
            'U' => (Some(USUAL), None, false),
            // Cannot choose; its stack stalls.
            'S' => (None, None, true),
            // Cannot choose; its stack does not stall.
            'P' => (None, None, false),
            // Chooses, has no extension, and its stack stalls.
            'B' => (Some(USUAL), Some(false), true),
            other => panic!("client {other}"),
        };
        Client {
            receive_mtu,
            dle,
            stalls,
        }
    }

    fn order(info: &str, kind: char) -> String {
        let list: Vec<String> = attempts(info, &client(kind))
            .0
            .iter()
            .map(ToString::to_string)
            .collect();
        list.join(" ")
    }

    /// The test vectors of docs/protocol.md, "Test vectors for the choice",
    /// read from the document itself: INFO, the clients, the attempts in
    /// order.
    #[test]
    fn attempts_match_the_protocol_test_vectors() {
        let doc = include_str!("../../../docs/protocol.md");
        let table = doc
            .split_once("#### Test vectors for the choice")
            .expect("the section of the test vectors")
            .1;
        let mut checked = 0;
        for row in table.lines().filter(|l| l.starts_with("| `name=")) {
            let cells: Vec<&str> = row.split('|').map(|c| c.trim().trim_matches('`')).collect();
            let (info, clients, expected) = (cells[1], cells[2], cells[3]);
            let expected = if expected == "none" { "" } else { expected };
            for kind in clients.chars().filter(|c| !c.is_whitespace()) {
                assert_eq!(order(info, kind), expected, "{info} for client {kind}");
                checked += 1;
            }
        }
        assert_eq!(checked, 44, "test vectors read from the document");
    }

    #[test]
    fn a_first_attempt_that_is_not_the_default_one_is_hinted() {
        let mac = "name=mac;psm=192;chan=1;gatt=0;s2c_sdu=64";
        assert!(attempts(mac, &client('N')).1);
        assert!(!attempts(mac, &client('E')).1);
        assert!(!attempts(mac, &client('U')).1);
        let linux = "psm=128,129;chan=1;psm_mtu=1024,64;dle=0";
        assert!(attempts(linux, &client('S')).1);
        assert!(!attempts(linux, &client('P')).1);
        assert!(!attempts("psm=128;chan=1;psm_mtu=64;dle=0", &client('S')).1);
    }

    #[test]
    fn a_client_whose_usual_receive_mtu_is_small_has_no_other_of_its_own() {
        let mac = "name=mac;psm=192;chan=1;gatt=0;s2c_sdu=64";
        let with = |mtu| Client {
            receive_mtu: Some(mtu),
            ..client('N')
        };
        let list = |c: &Client| -> Vec<(u16, Option<u16>)> {
            attempts(mac, c)
                .0
                .iter()
                .map(|a| (a.psm, a.receive_mtu))
                .collect()
        };
        assert_eq!(list(&with(64)), vec![(192, Some(64))]);
        assert_eq!(list(&with(48)), vec![(192, Some(48))]);
        assert!(!attempts(mac, &with(64)).1);
        assert_eq!(list(&with(60)), vec![(192, Some(60))]);
        // The server asks for less than the user did.
        let smaller = "psm=192;chan=1;s2c_sdu=48";
        assert_eq!(
            attempts(smaller, &with(60))
                .0
                .iter()
                .map(|a| a.receive_mtu)
                .collect::<Vec<_>>(),
            vec![Some(48), Some(60)]
        );
    }

    #[test]
    fn an_attempt_with_small_sdus_says_how_small() {
        let small = |info: &str, kind: char| -> Vec<Option<u16>> {
            attempts(info, &client(kind))
                .0
                .iter()
                .map(|a| a.small)
                .collect()
        };
        assert_eq!(
            small("psm=128,129;chan=1", 'U'),
            vec![None, None, Some(64), Some(64)]
        );
        assert_eq!(
            small("psm=128,129;chan=1;psm_mtu=1024,48", 'U'),
            vec![None, Some(48), Some(64), Some(48)]
        );
        assert_eq!(
            small("psm=128,129;chan=1;psm_mtu=1024,64", 'P'),
            vec![None, Some(64)]
        );
        assert_eq!(small("psm=128,129;chan=1", 'P'), vec![None, None]);
        // A small channel shortens the probe also with the usual receive
        // MTU.
        assert_eq!(
            small("psm=192;chan=1;psm_mtu=64", 'N'),
            vec![Some(64), Some(64)]
        );
        assert_eq!(
            small("psm=192;chan=1;s2c_sdu=48", 'N'),
            vec![Some(48), None, Some(64)]
        );
    }

    #[test]
    fn a_hint_is_an_upper_bound_for_the_clients_own_receive_mtus() {
        let n = client('N');
        // The largest of 1024 and 64 that is at most N, or N itself.
        for (hint, expected) in [
            (23, "192/23 192/1024 192/64"),
            (63, "192/63 192/1024 192/64"),
            (64, "192/64 192/1024"),
            (200, "192/64 192/1024"),
            (1023, "192/64 192/1024"),
        ] {
            let info = format!("psm=192;chan=1;s2c_sdu={hint}");
            assert_eq!(order(&info, 'N'), expected, "{hint}");
            assert!(attempts(&info, &n).1, "{hint}");
        }
        // Not below the usual one: nothing changes, and there is no hint to
        // name. Below the smallest MTU of a channel: no hint at all.
        for hint in [1024, 2048, 65535, 22] {
            let info = format!("psm=192;chan=1;s2c_sdu={hint}");
            assert_eq!(order(&info, 'N'), "192/1024 192/64", "{hint}");
            assert!(!attempts(&info, &n).1, "{hint}");
        }
    }

    /// Whatever INFO says, a client that can choose has an attempt with a
    /// small receive MTU on every channel it uses.
    #[test]
    fn no_info_takes_the_small_attempts_away() {
        let mut x: u32 = 0x9e37_79b9;
        let mut next = move |n: u32| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % n) as usize
        };
        const PIECES: [&str; 30] = [
            "psm", "chan", "psm_mtu", "s2c_sdu", "dle", "busy", "gatt", "name", "x_a", "=", "=",
            "=", "=", ";", ";", ";", ",", ",", "128", "129", "130", "255", "1024", "64", "23", "0",
            "1", "99999", "\u{fffd}", "\n",
        ];
        let mut with_channels = 0;
        // Miri takes two hours for all of them.
        let rounds = if cfg!(miri) { 500 } else { 20_000 };
        for round in 0..rounds {
            let mut i = String::new();
            // Every other round has channels to choose from.
            if round % 2 == 0 {
                i.push_str("psm=128,129,130;chan=1;");
            }
            for _ in 0..next(24) {
                i.push_str(PIECES[next(PIECES.len() as u32)]);
            }
            let channels = info_channels(&i);
            with_channels += usize::from(!channels.is_empty());
            assert!(channels.len() <= super::MAX_CHANNELS, "{i:?}");
            for kind in "NEUSPB".chars() {
                let c = client(kind);
                let list = attempts(&i, &c).0;
                for (psm, _) in &channels {
                    let mine = || list.iter().filter(|a| a.psm == *psm);
                    assert!(mine().count() <= 3, "{i:?}");
                    assert!(mine().any(|a| a.receive_mtu == c.receive_mtu), "{i:?}");
                    assert!(
                        c.receive_mtu.is_none()
                            || mine().any(|a| a.receive_mtu.is_some_and(|m| m <= 64)),
                        "{i:?}"
                    );
                }
                let _ = no_transport(&i, true, "no GATT", &c);
            }
            let _ = (info_busy(&i), info_dle(&i));
            let one = crate::versions::Speaks {
                l2cap: &[1],
                gatt: &[1],
            };
            let chosen = crate::versions::choose(&i, &one).map(|t| t.l2cap.is_some());
            assert_eq!(chosen.unwrap_or(false), !channels.is_empty(), "{i:?}");
        }
        assert!(with_channels * 100 > rounds * 45, "{with_channels}");
    }

    #[test]
    fn a_pair_without_a_transport_is_told_apart_from_a_failure() {
        let no_gatt = "the server has no GATT stream";
        let linux = client('N');
        assert_eq!(
            no_transport("psm=192;chan=1;gatt=0", false, no_gatt, &linux),
            "no L2CAP channel of the server works, and the server has no GATT stream"
        );
        assert_eq!(
            no_transport("psm=192;chan=1;gatt=0", true, no_gatt, &linux),
            "every channel stalled, and the server has no GATT stream"
        );
        let hinted = no_transport("psm=192;chan=1;gatt=0;s2c_sdu=64", true, no_gatt, &linux);
        assert!(
            hinted.starts_with("every channel stalled, and the server has no GATT stream; ")
                && hinted.ends_with(
                    "(s2c_sdu=64), and asking it for SDUs of at most 64 bytes did not help"
                ),
            "{hinted}"
        );
        // A client that cannot choose its receive MTU could not ask.
        let phone = no_transport(
            "psm=192;chan=1;gatt=0;s2c_sdu=64",
            true,
            no_gatt,
            &client('P'),
        );
        assert!(
            phone.ends_with("unless it is asked for SDUs of at most 64 bytes (s2c_sdu=64)"),
            "{phone}"
        );
        // The hint explains stalls only.
        assert!(
            !no_transport("psm=192;chan=1;gatt=0;s2c_sdu=64", false, no_gatt, &linux)
                .contains("s2c_sdu")
        );
        let mac = no_transport("psm=128;chan=1;dle=0", true, "no GATT", &client('S'));
        assert!(mac.contains("(dle=0)"), "{mac}");
        assert!(!no_transport("psm=128;chan=1;dle=0", true, "no GATT", &linux).contains("dle=0"));
    }

    #[test]
    fn info_busy_flag() {
        assert!(info_busy("name=pi;mtu=23;busy=1"));
        assert!(!info_busy("name=pi;mtu=23"));
        assert!(!info_busy("name=pi;mtu=23;busy=2"));
        assert!(!info_busy("name=busy=1x;mtu=23"));
    }

    #[test]
    fn info_psm_values() {
        assert_eq!(info_psms("name=pi;psm=129,131;chan=1"), vec![129, 131]);
        assert_eq!(info_psms("name=pi;psm=129;chan=1,2"), vec![129]);
        assert_eq!(info_psms("name=pi;psm=129;chan=2"), Vec::<u16>::new());
        assert_eq!(info_psms("name=pi;psm=129"), Vec::<u16>::new());
        assert_eq!(info_psms("name=pi;psm=129;chan=x"), Vec::<u16>::new());
        assert_eq!(info_psms("name=pi;mtu=23"), Vec::<u16>::new());
        assert_eq!(info_psms("psm=0,x,133;chan=1"), vec![133]);
        assert_eq!(info_psms("psm=;chan=1"), Vec::<u16>::new());
    }

    /// What a client makes of an INFO that is not well formed.
    #[test]
    fn malformed_info() {
        // Pairs without `=`, empty pairs and keys in another case are no
        // keys this client knows; a `=` in a value belongs to the value.
        let i = "proto=1;;junk;PSM=1;name=a=b;psm=128;chan=1;";
        assert_eq!(super::info_value(i, "name"), Some("a=b"));
        assert_eq!(info_psms(i), vec![128]);
        assert_eq!(super::info_value(i, "junk"), None);
    }

    /// A server sends no key twice; of one that comes twice, the first
    /// occurrence counts.
    #[test]
    fn the_first_occurrence_of_a_key_wins() {
        let i = "name=a;psm=128;chan=1;psm=129;name=b;busy=0;busy=1;dle=0;dle=1";
        assert_eq!(super::info_value(i, "name"), Some("a"));
        assert_eq!(info_psms(i), vec![128]);
        assert!(!info_busy(i));
        assert!(!info_dle(i));
        // Also when the first value is one this client does not understand.
        assert_eq!(info_s2c_sdu("s2c_sdu=x;s2c_sdu=64"), None);
        assert_eq!(info_psms("chan=0;psm=128;chan=1"), Vec::<u16>::new());
    }

    #[test]
    fn long_reads_continue_at_offset() {
        let v = info("a-rather-long-host-name", 23, false, &[], &Hints::default()).into_bytes();
        let mut got = Vec::new();
        while let Some(part) = read_at(&v, got.len() as u16).filter(|p| !p.is_empty()) {
            got.extend_from_slice(&part[..part.len().min(22)]);
        }
        assert_eq!(got, v);
        assert_eq!(read_at(&v, v.len() as u16), Some(&[][..]));
        assert_eq!(read_at(&v, v.len() as u16 + 1), None);
    }
}
