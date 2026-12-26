//! Which transports a client and a server have in common, and in which
//! version (docs/protocol.md, "Versions"): the server names every version it
//! speaks in INFO, the client takes the highest that it speaks too.

use crate::protocol::{info_value, number, offers_channels, NOTHING_OFFERED};

/// The versions a client speaks of each transport; none of one that its
/// platform lacks or that it was told not to use.
#[derive(Debug, Clone, Copy)]
pub struct Speaks<'a> {
    pub l2cap: &'a [u8],
    pub gatt: &'a [u8],
}

/// The transports to use, each with its version: the L2CAP channels first,
/// then the GATT stream. At least one is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transports {
    pub l2cap: Option<u8>,
    pub gatt: Option<u8>,
}

/// The side whose versions are the older ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Older {
    Client,
    Server,
    /// The versions of the two sides lie between each other.
    Neither,
}

/// A transport that both sides have, without a version in common.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    pub transport: &'static str,
    pub server: Vec<u8>,
    pub client: Vec<u8>,
}

/// Why no transport is left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoTransport {
    /// The server offers none that this client has.
    NotOffered,
    /// The two sides have a transport in common, but no version of it.
    NoVersion {
        older: Older,
        mismatches: Vec<Mismatch>,
    },
}

/// Versions for people and for INFO: `1,2`.
pub fn list(versions: &[u8]) -> String {
    let v: Vec<String> = versions.iter().map(u8::to_string).collect();
    v.join(",")
}

impl std::fmt::Display for NoTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (older, mismatches) = match self {
            Self::NotOffered => return write!(f, "{NOTHING_OFFERED}"),
            Self::NoVersion { older, mismatches } => (older, mismatches),
        };
        write!(f, "no protocol version in common with the server (")?;
        for (i, m) in mismatches.iter().enumerate() {
            let sep = if i > 0 { "; " } else { "" };
            write!(
                f,
                "{sep}{}: the server speaks {}, this client {}",
                m.transport,
                list(&m.server),
                list(&m.client)
            )?;
        }
        write!(f, ")")?;
        match older {
            Older::Client => write!(f, ": update blessh on this side"),
            Older::Server => write!(f, ": update blessh on the server"),
            Older::Neither => Ok(()),
        }
    }
}

impl std::error::Error for NoTransport {}

/// The versions in a value of `chan` or `gatt`, in ascending order. What is
/// no number from 1 to 255 is skipped.
fn parse(value: &str) -> Vec<u8> {
    let mut v: Vec<u8> = value
        .split(',')
        .filter_map(number)
        .filter_map(|n| u8::try_from(n).ok())
        .filter(|n| *n > 0)
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The versions of the L2CAP channels the server speaks; none when it
/// offers no channel.
fn of_channels(info: &str) -> Vec<u8> {
    if !offers_channels(info) {
        return Vec::new();
    }
    info_value(info, "chan").map(parse).unwrap_or_default()
}

/// The versions of the GATT stream the server speaks: version 1 when INFO
/// does not say, none with `gatt=0`.
fn of_stream(info: &str) -> Vec<u8> {
    match info_value(info, "gatt") {
        Some(v) if number(v) == Some(0) => Vec::new(),
        v => Some(v.map(parse).unwrap_or_default())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![1]),
    }
}

fn highest_common(server: &[u8], client: &[u8]) -> Option<u8> {
    server.iter().filter(|v| client.contains(v)).max().copied()
}

/// The version of the L2CAP channels to use with this server, for a client
/// that speaks `client`.
pub fn channel_version(info: &str, client: &[u8]) -> Option<u8> {
    highest_common(&of_channels(info), client)
}

/// Whether the server speaks a later version than this client of a
/// transport that the client has. Goes by the numbers alone; a session may
/// be possible all the same.
pub fn server_is_newer(info: &str, client: &Speaks) -> bool {
    [
        (of_channels(info), client.l2cap),
        (of_stream(info), client.gatt),
    ]
    .iter()
    .any(|(server, client)| {
        client
            .iter()
            .max()
            .is_some_and(|ours| server.iter().any(|v| v > ours))
    })
}

/// What a client says once when `server_is_newer` and there is a session.
pub const NEWER_SERVER: &str =
    "this server also speaks newer versions than this client; consider updating blessh";

/// Why the GATT stream of this server is not there for a client that speaks
/// `client`: the server has none, or none in a version of the client.
pub fn no_stream(info: &str, client: &[u8]) -> String {
    let server = of_stream(info);
    if server.is_empty() {
        return "the server has no GATT stream".into();
    }
    format!(
        "there is no version in common for the GATT stream (the server speaks {}, this client {})",
        list(&server),
        list(client)
    )
}

/// The transports to use with the server that sent `info`, or why there is
/// none.
pub fn choose(info: &str, client: &Speaks) -> Result<Transports, NoTransport> {
    let (channels, stream) = (of_channels(info), of_stream(info));
    let chosen = Transports {
        l2cap: highest_common(&channels, client.l2cap),
        gatt: highest_common(&stream, client.gatt),
    };
    if chosen.l2cap.is_some() || chosen.gatt.is_some() {
        return Ok(chosen);
    }
    let mismatches: Vec<Mismatch> = [
        ("L2CAP channel", channels, client.l2cap),
        ("GATT stream", stream, client.gatt),
    ]
    .into_iter()
    .filter(|(_, server, client)| !server.is_empty() && !client.is_empty())
    .map(|(transport, server, client)| {
        let mut client = client.to_vec();
        client.sort_unstable();
        Mismatch {
            transport,
            server,
            client,
        }
    })
    .collect();
    if mismatches.is_empty() {
        return Err(NoTransport::NotOffered);
    }
    // Both lists of a mismatch are sorted and have an element.
    let older = if mismatches
        .iter()
        .all(|m| m.server[0] > m.client[m.client.len() - 1])
    {
        Older::Client
    } else if mismatches
        .iter()
        .all(|m| m.server[m.server.len() - 1] < m.client[0])
    {
        Older::Server
    } else {
        Older::Neither
    };
    Err(NoTransport::NoVersion { older, mismatches })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test vectors of docs/protocol.md, "Versions", read from the
    /// document itself.
    #[test]
    fn choices_match_the_protocol_test_vectors() {
        let doc = include_str!("../../../docs/protocol.md");
        let section = doc.split_once("### Versions\n").expect("the section").1;
        let section = section.split_once("\n## ").expect("its end").0;
        let versions = |cell: &str| -> Vec<u8> {
            match cell {
                "-" => Vec::new(),
                v => v.split(',').map(|n| n.parse().unwrap()).collect(),
            }
        };
        let mut checked = 0;
        for row in section.lines().filter(|l| l.starts_with("| `name=")) {
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            let info = cells[1].trim_matches('`');
            let (l2cap, gatt) = (versions(cells[2]), versions(cells[3]));
            let speaks = Speaks {
                l2cap: &l2cap,
                gatt: &gatt,
            };
            let got = match choose(info, &speaks) {
                Ok(t) => [("L2CAP", t.l2cap), ("GATT", t.gatt)]
                    .iter()
                    .filter_map(|(name, v)| v.map(|v| format!("{name} {v}")))
                    .collect::<Vec<_>>()
                    .join(", "),
                Err(NoTransport::NotOffered) => "no transport".into(),
                Err(NoTransport::NoVersion { older, .. }) => match older {
                    Older::Client => "update the client".into(),
                    Older::Server => "update the server".into(),
                    Older::Neither => "no version in common".into(),
                },
            };
            assert_eq!(got, cells[4], "{info}, client {} {}", cells[2], cells[3]);
            checked += 1;
        }
        assert_eq!(checked, 24, "test vectors read from the document");
    }

    #[test]
    fn the_message_names_the_versions_of_both_sides_and_what_to_update() {
        let message = |info: &str, l2cap: &[u8], gatt: &[u8]| {
            choose(info, &Speaks { l2cap, gatt })
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            message("psm=128;chan=3,2;gatt=0", &[1], &[1]),
            "no protocol version in common with the server (L2CAP channel: the server speaks \
             2,3, this client 1): update blessh on this side"
        );
        assert_eq!(
            message("psm=128;chan=1", &[2], &[3, 2]),
            "no protocol version in common with the server (L2CAP channel: the server speaks 1, \
             this client 2; GATT stream: the server speaks 1, this client 2,3): update blessh \
             on the server"
        );
        // One transport is older on one side, the other on the other.
        let mixed = message("psm=128;chan=1;gatt=2", &[2], &[1]);
        assert!(mixed.ends_with("this client 1)"), "{mixed}");
        assert_eq!(message("gatt=0", &[1], &[1]), NOTHING_OFFERED);
    }

    #[test]
    fn a_newer_server_is_noticed_by_its_versions() {
        let newer =
            |info: &str, l2cap: &[u8], gatt: &[u8]| server_is_newer(info, &Speaks { l2cap, gatt });
        for info in [
            "psm=128;chan=1,2",
            "psm=128;chan=2,1;gatt=0",
            "psm=128;chan=1;gatt=1,2",
            "psm=128;chan=1,2;gatt=1,3",
            "psm=128;chan=1,x,,2",
        ] {
            assert!(newer(info, &[1], &[1]), "{info}");
        }
        for info in [
            "",
            "psm=128;chan=1",
            "psm=128;chan=1;gatt=1",
            "psm=128;chan=1;gatt=0",
            "psm=128;chan=1,256,x;gatt=1,300",
            // No channel is offered.
            "chan=1,2",
        ] {
            assert!(!newer(info, &[1], &[1]), "{info}");
        }
        assert!(!newer("psm=128;chan=1,2", &[1, 2], &[1]));
        // On a transport that this client lacks.
        assert!(!newer("psm=128;chan=1;gatt=1,2", &[1], &[]));
        assert!(!newer("psm=128;chan=1,2", &[], &[1]));
        // An older server is not mentioned.
        assert!(!newer("psm=128;chan=1", &[1, 2], &[1, 2]));
    }

    #[test]
    fn a_stream_of_another_version_is_not_a_missing_one() {
        assert_eq!(
            no_stream("psm=128;chan=1;gatt=0", &[1]),
            "the server has no GATT stream"
        );
        assert_eq!(
            no_stream("psm=128;chan=1;gatt=2,3", &[1]),
            "there is no version in common for the GATT stream (the server speaks 2,3, this \
             client 1)"
        );
    }

    #[test]
    fn a_channel_without_a_usable_psm_is_not_offered() {
        let both = Speaks {
            l2cap: &[1],
            gatt: &[1],
        };
        for info in ["chan=1;gatt=0", "psm=0,x;chan=2;gatt=0", "psm=128;gatt=0"] {
            assert_eq!(choose(info, &both), Err(NoTransport::NotOffered), "{info}");
        }
        // Nothing known of the server: the GATT stream, version 1.
        assert_eq!(choose("", &both).unwrap().gatt, Some(1));
        assert_eq!(channel_version("psm=128;chan=1,2", &[1]), Some(1));
        assert_eq!(channel_version("psm=128;chan=2", &[1]), None);
    }
}
