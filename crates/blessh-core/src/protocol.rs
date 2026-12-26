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

/// Makes text that came from the peer (CLOSE messages) safe to log: control
/// characters are escaped, so it cannot start new journal entries or set
/// their priority, and the length is bounded.
pub fn printable(s: &str) -> String {
    let mut out: String = s.chars().take(200).flat_map(char::escape_debug).collect();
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
    /// The server's stack stalls sending large SDUs to a peer whose
    /// controller has no LE Data Length Extension.
    pub small_s2c_sdu: bool,
}

/// Value of the INFO characteristic. `mtu` is the ATT MTU of the bearer the
/// read arrived on, for clients that cannot query it; `busy` says that
/// another device holds the GATT stream; `psms` are the server's L2CAP
/// channels in the order clients try them, with the channel handshake
/// version. A key whose value is its default is left out.
pub fn info(name: &str, mtu: u16, busy: bool, psms: &[u16], hints: &Hints) -> String {
    let list = |values: &[u16]| {
        let values: Vec<String> = values.iter().map(u16::to_string).collect();
        values.join(",")
    };
    let mut out = format!("proto={VERSION};name={name};mtu={mtu}");
    if busy {
        out.push_str(";busy=1");
    }
    if !psms.is_empty() {
        out.push_str(&format!(
            ";psm={};chan={}",
            list(psms),
            crate::channel::VERSION
        ));
        if hints.psm_mtu.len() == psms.len() {
            out.push_str(&format!(";psm_mtu={}", list(hints.psm_mtu)));
        }
    }
    if hints.no_dle {
        out.push_str(";dle=0");
    }
    if hints.small_s2c_sdu {
        out.push_str(";s2c_sdu=small");
    }
    out
}

/// Value of a key in an INFO value.
pub fn info_value<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    info.split(';')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

/// Whether an INFO value says another client holds the GATT stream.
pub fn info_busy(info: &str) -> bool {
    info_value(info, "busy") == Some("1")
}

/// Whether the server serves the GATT stream: all do unless INFO says
/// `gatt=0` (a macOS server, for now).
pub fn info_gatt(info: &str) -> bool {
    info_value(info, "gatt") != Some("0")
}

/// Whether the server's controller has the LE Data Length Extension as
/// far as INFO tells: false only when it says `dle=0`.
pub fn info_dle(info: &str) -> bool {
    info_value(info, "dle") != Some("0")
}

/// Whether INFO says `s2c_sdu=small`: the server's stack stalls sending
/// large SDUs to a peer whose controller has no LE Data Length Extension.
pub fn info_small_s2c_sdu(info: &str) -> bool {
    info_value(info, "s2c_sdu") == Some("small")
}

/// The server's L2CAP channels from an INFO value, in the order to try
/// them, each with the server's receive MTU on it when `psm_mtu` tells;
/// empty if it offers none or speaks no channel handshake version this
/// client knows. A `psm_mtu` whose length differs from that of `psm`, or
/// with a value that is no number, is ignored.
pub fn info_channels(info: &str) -> Vec<(u16, Option<u16>)> {
    if info_value(info, "chan")
        .and_then(|v| v.parse::<u8>().ok())
        .is_none_or(|v| v == 0)
    {
        return Vec::new();
    }
    let psms: Vec<&str> = info_value(info, "psm")
        .unwrap_or_default()
        .split(',')
        .collect();
    let mtus: Option<Vec<u16>> = info_value(info, "psm_mtu")
        .and_then(|v| v.split(',').map(|m| m.parse().ok()).collect())
        .filter(|m: &Vec<u16>| m.len() == psms.len());
    psms.iter()
        .enumerate()
        .filter_map(|(i, p)| Some((p.parse().ok()?, mtus.as_ref().map(|m| m[i]))))
        .filter(|(p, _)| *p > 0)
        .collect()
}

/// The server's L2CAP channels from an INFO value, in the order to try
/// them; empty if it offers none or speaks no channel handshake version
/// this client knows.
pub fn info_psms(info: &str) -> Vec<u16> {
    info_channels(info).into_iter().map(|(p, _)| p).collect()
}

/// Receive MTU of the last attempts of a client that chooses its receive
/// MTU: small SDUs from the server avoid the stall some sending stacks
/// run into towards receivers without LE Data Length Extension.
pub const SMALL_MTU: u16 = 64;

/// The attempts of a client that chooses its receive MTU, in the order to
/// make them: PSM and receive MTU. By default every channel of INFO with
/// the client's usual receive MTU `mtu`, then every channel with the small
/// one. When INFO says that the server's sending would stall
/// (`s2c_sdu=small`) and the client's own controller is known to have no
/// LE Data Length Extension (`dle` is `Some(false)`; `None` when it could
/// not be asked), the small receive MTU on the first channel comes first.
pub fn attempts(info: &str, mtu: u16, dle: Option<bool>) -> Vec<(u16, u16)> {
    let psms = info_psms(info);
    let mut attempts: Vec<(u16, u16)> = psms.iter().map(|p| (*p, mtu)).collect();
    if mtu > SMALL_MTU {
        attempts.extend(psms.iter().map(|p| (*p, SMALL_MTU)));
        if info_small_s2c_sdu(info) && dle == Some(false) && !psms.is_empty() {
            let first = attempts.remove(psms.len());
            attempts.insert(0, first);
        }
    }
    attempts
}

/// The channels of INFO in the order to try them for a client that does
/// not choose its receive MTU and whose own stack is one for which a
/// server would say `s2c_sdu=small`. By default the order of INFO. When
/// the client's sending would stall (INFO says `dle=0`) and `psm_mtu` has
/// a channel with a smaller receive MTU than the first, the channel with
/// the smallest comes first.
pub fn channel_order(info: &str) -> Vec<u16> {
    let channels = info_channels(info);
    let mut psms: Vec<u16> = channels.iter().map(|(p, _)| *p).collect();
    if info_dle(info) {
        return psms;
    }
    let smallest = channels
        .iter()
        .enumerate()
        .filter_map(|(i, (_, mtu))| Some((i, (*mtu)?)))
        .min_by_key(|(_, mtu)| *mtu);
    if let (Some((i, mtu)), Some((_, Some(first)))) = (smallest, channels.first()) {
        if mtu < *first {
            let psm = psms.remove(i);
            psms.insert(0, psm);
        }
    }
    psms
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
        attempts, channel_order, info, info_busy, info_channels, info_dle, info_psms,
        info_small_s2c_sdu, read_at, Hints,
    };

    #[test]
    fn info_value() {
        let none = Hints::default();
        assert_eq!(
            info("pi", 517, false, &[], &none),
            "proto=1;name=pi;mtu=517"
        );
        assert_eq!(
            info("pi", 23, true, &[], &none),
            "proto=1;name=pi;mtu=23;busy=1"
        );
        assert_eq!(
            info("pi", 23, false, &[0x81, 0x83], &none),
            "proto=1;name=pi;mtu=23;psm=129,131;chan=1"
        );
    }

    #[test]
    fn info_hints_are_sent_when_they_differ_from_the_default() {
        let linux = Hints {
            psm_mtu: &[1024, 64],
            no_dle: true,
            small_s2c_sdu: false,
        };
        assert_eq!(
            info("pi", 23, false, &[128, 129], &linux),
            "proto=1;name=pi;mtu=23;psm=128,129;chan=1;psm_mtu=1024,64;dle=0"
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
            "proto=1;name=pi;mtu=23;psm=128,129;chan=1;psm_mtu=1024,64"
        );
        let mac = Hints {
            small_s2c_sdu: true,
            ..Hints::default()
        };
        assert_eq!(
            info("mac", 515, false, &[192], &mac),
            "proto=1;name=mac;mtu=515;psm=192;chan=1;s2c_sdu=small"
        );
        // A list that does not match the channels is not sent.
        assert_eq!(
            info("pi", 23, false, &[128], &linux),
            "proto=1;name=pi;mtu=23;psm=128;chan=1;dle=0"
        );
        assert_eq!(
            info("pi", 23, false, &[], &linux),
            "proto=1;name=pi;mtu=23;dle=0"
        );
    }

    #[test]
    fn info_hint_values() {
        assert!(info_dle("proto=1;name=pi"));
        assert!(info_dle("proto=1;name=pi;dle=1"));
        assert!(!info_dle("proto=1;name=pi;dle=0"));
        assert!(!info_small_s2c_sdu("proto=1;name=pi"));
        assert!(!info_small_s2c_sdu("proto=1;name=pi;s2c_sdu=large"));
        assert!(info_small_s2c_sdu("proto=1;name=mac;s2c_sdu=small;gatt=0"));
    }

    #[test]
    fn info_channel_mtus() {
        assert_eq!(
            info_channels("proto=1;psm=128,129;chan=1;psm_mtu=1024,64"),
            vec![(128, Some(1024)), (129, Some(64))]
        );
        assert_eq!(
            info_channels("proto=1;psm=128,129;chan=1"),
            vec![(128, None), (129, None)]
        );
        // A list of another length, or with something else than numbers.
        assert_eq!(
            info_channels("proto=1;psm=128,129;chan=1;psm_mtu=1024"),
            vec![(128, None), (129, None)]
        );
        assert_eq!(
            info_channels("proto=1;psm=128,129;chan=1;psm_mtu=1024,64,23"),
            vec![(128, None), (129, None)]
        );
        assert_eq!(
            info_channels("proto=1;psm=128,129;chan=1;psm_mtu=1024,x"),
            vec![(128, None), (129, None)]
        );
        // The values stay with their channels when a PSM is not usable.
        assert_eq!(
            info_channels("proto=1;psm=0,133;chan=1;psm_mtu=1024,64"),
            vec![(133, Some(64))]
        );
        assert_eq!(info_channels("proto=1;psm=128;psm_mtu=64"), Vec::new());
    }

    #[test]
    fn attempts_in_the_default_order() {
        let all = vec![(128, 1024), (129, 1024), (128, 64), (129, 64)];
        let linux = "proto=1;name=pi;psm=128,129;chan=1;psm_mtu=1024,64;dle=0";
        // A server that does not say its sending stalls, whatever the
        // client's controller.
        for dle in [None, Some(true), Some(false)] {
            assert_eq!(attempts(linux, 1024, dle), all);
            assert_eq!(attempts("proto=1;psm=128,129;chan=1", 1024, dle), all);
        }
        // A server that says so, and a controller with the extension or one
        // that could not be asked.
        let mac = "proto=1;name=mac;psm=192;chan=1;gatt=0;s2c_sdu=small";
        assert_eq!(
            attempts(mac, 1024, Some(true)),
            vec![(192, 1024), (192, 64)]
        );
        assert_eq!(attempts(mac, 1024, None), vec![(192, 1024), (192, 64)]);
        assert_eq!(attempts("proto=1;name=pi", 1024, Some(false)), Vec::new());
    }

    #[test]
    fn attempts_start_small_when_the_server_would_stall() {
        let mac = "proto=1;name=mac;psm=192;chan=1;gatt=0;s2c_sdu=small";
        assert_eq!(
            attempts(mac, 1024, Some(false)),
            vec![(192, 64), (192, 1024)]
        );
        // The first channel with the small MTU; the rest keeps its order.
        assert_eq!(
            attempts(
                "proto=1;psm=128,129;chan=1;s2c_sdu=small",
                1024,
                Some(false)
            ),
            vec![(128, 64), (128, 1024), (129, 1024), (129, 64)]
        );
        // A client whose usual MTU is not above the small one has no
        // second round and nothing to move.
        assert_eq!(attempts(mac, 64, Some(false)), vec![(192, 64)]);
        assert_eq!(attempts(mac, 48, Some(false)), vec![(192, 48)]);
    }

    #[test]
    fn channel_order_follows_info() {
        assert_eq!(channel_order("proto=1;name=pi;mtu=23"), Vec::<u16>::new());
        assert_eq!(channel_order("proto=1;psm=128,129;chan=1"), vec![128, 129]);
        // The server's controller has the extension, or it does not say.
        assert_eq!(
            channel_order("proto=1;psm=128,129;chan=1;psm_mtu=1024,64"),
            vec![128, 129]
        );
        // No extension, but nothing to choose from.
        assert_eq!(
            channel_order("proto=1;psm=128,129;chan=1;dle=0"),
            vec![128, 129]
        );
        assert_eq!(
            channel_order("proto=1;psm=128,129;chan=1;psm_mtu=64;dle=0"),
            vec![128, 129]
        );
        assert_eq!(
            channel_order("proto=1;psm=128,129;chan=1;psm_mtu=1024,1024;dle=0"),
            vec![128, 129]
        );
        assert_eq!(
            channel_order("proto=1;psm=128,129;chan=1;psm_mtu=64,1024;dle=0"),
            vec![128, 129]
        );
    }

    #[test]
    fn channel_order_starts_with_the_smallest_mtu_without_the_extension() {
        assert_eq!(
            channel_order("proto=1;psm=128,129;chan=1;psm_mtu=1024,64;dle=0"),
            vec![129, 128]
        );
        assert_eq!(
            channel_order("proto=1;psm=128,129,130,131;chan=1;psm_mtu=1024,256,64,64;dle=0"),
            vec![130, 128, 129, 131]
        );
    }

    #[test]
    fn info_busy_flag() {
        assert!(info_busy("proto=1;name=pi;mtu=23;busy=1"));
        assert!(!info_busy("proto=1;name=pi;mtu=23"));
        assert!(!info_busy("proto=1;name=busy=1x;mtu=23"));
    }

    #[test]
    fn info_gatt_flag() {
        assert!(super::info_gatt("proto=1;name=pi"));
        assert!(!super::info_gatt("proto=1;name=mac;gatt=0"));
    }

    #[test]
    fn info_psm_values() {
        assert_eq!(
            info_psms("proto=1;name=pi;psm=129,131;chan=1"),
            vec![129, 131]
        );
        assert_eq!(info_psms("proto=1;name=pi;psm=129;chan=2"), vec![129]);
        assert_eq!(info_psms("proto=1;name=pi;psm=129"), Vec::<u16>::new());
        assert_eq!(info_psms("proto=1;name=pi;mtu=23"), Vec::<u16>::new());
        assert_eq!(info_psms("proto=1;psm=0,x,133;chan=1"), vec![133]);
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
