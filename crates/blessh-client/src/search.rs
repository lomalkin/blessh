//! Finding a server by its name: which of the devices a scan hears is
//! connected to, and what to say when none of them is the server
//! (docs/client.md, "Server names").
//!
//! The name comes in another packet than the service UUID, so a server can
//! be heard without it. It is then connected to only if the system or this
//! client remembers the device under the wanted name. INFO has the last
//! word on the name in every case; no other device is asked.

use blessh_core::{
    name,
    protocol::{self, printable},
};
use log::debug;

/// What the client calls a device in place of its name.
const DEVICE: &str = if cfg!(target_os = "macos") {
    "identifier"
} else {
    "address"
};

/// Whether a device was connected to already and turned out to be another
/// server, and what it was connected to for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tried {
    No,
    /// It was remembered under the wanted name.
    Remembered,
    /// It advertised the wanted name.
    Heard,
}

/// Whether to connect to a device in range: it advertises the wanted name,
/// or its name was not heard and it is remembered under the wanted one.
/// Once it turned out to be another server, only a better reason counts.
fn matches(wanted: &str, heard: Option<&str>, remembered: bool, tried: Tried) -> bool {
    let named = heard.is_some_and(|n| name::same(n, wanted));
    match tried {
        Tried::No => named || (heard.is_none() && remembered),
        Tried::Remembered => named,
        Tried::Heard => false,
    }
}

/// A server in range.
struct Server {
    id: String,
    /// The name it advertises, or the one its INFO has once that was read.
    name: Option<String>,
    tried: Tried,
}

/// One search, over all its scans.
pub struct Search {
    wanted: String,
    servers: Vec<Server>,
}

impl Search {
    pub fn new(wanted: &str) -> Self {
        Self {
            wanted: wanted.to_owned(),
            servers: Vec::new(),
        }
    }

    /// The name, address or identifier asked for.
    pub fn wanted(&self) -> &str {
        &self.wanted
    }

    /// Takes note of a server the scan heard, and says whether to connect
    /// to it: `heard` is the name it advertises, `remembered` whether the
    /// device is known under the wanted name from before.
    pub fn hears(&mut self, id: &str, heard: Option<&str>, remembered: bool) -> bool {
        let heard = heard.filter(|n| !n.is_empty());
        let known = self.servers.iter().any(|s| s.id == id);
        let server = self.server(id);
        match heard {
            Some(n) if server.tried == Tried::No => {
                if server.name.is_none() {
                    debug!("in range: {id}, named {}", printable(n));
                }
                server.name = Some(n.to_owned());
            }
            None if !known => debug!("in range: {id}, name not heard"),
            _ => {}
        }
        let tried = server.tried;
        let found = matches(&self.wanted, heard, remembered, tried);
        if found && heard.is_none() {
            debug!("{id}: remembered as {:?}", self.wanted);
        }
        found
    }

    /// Notes that a device that was connected to is another server, by the
    /// name in its INFO.
    pub fn is_other(&mut self, id: &str, name: &str) {
        let wanted = self.wanted.clone();
        let server = self.server(id);
        let heard = server.name.as_deref();
        let named = heard.is_some_and(|n| name::same(n, &wanted));
        // A second time, only the name can have been the reason.
        server.tried = if named || server.tried == Tried::Remembered {
            Tried::Heard
        } else {
            Tried::Remembered
        };
        server.name = Some(name.to_owned());
    }

    fn server(&mut self, id: &str) -> &mut Server {
        let i = self.servers.iter().position(|s| s.id == id);
        let i = i.unwrap_or_else(|| {
            self.servers.push(Server {
                id: id.to_owned(),
                name: None,
                tried: Tried::No,
            });
            self.servers.len() - 1
        });
        &mut self.servers[i]
    }

    /// The error when the scan ended without the server.
    pub fn not_found(&self) -> String {
        let mut msg = format!("no blessh server named {:?} found", self.wanted);
        let named: Vec<String> = self
            .servers
            .iter()
            .filter_map(|s| s.name.as_deref())
            .map(printable)
            .collect();
        let nameless: Vec<&str> = self
            .servers
            .iter()
            .filter(|s| s.name.is_none())
            .map(|s| s.id.as_str())
            .collect();
        if !named.is_empty() {
            msg.push_str(&format!("\n  in range: {}", named.join(", ")));
        }
        if !nameless.is_empty() {
            msg.push_str(&format!(
                "\n  in range, name not heard: {} (try again, or connect by {DEVICE})",
                nameless.join(", ")
            ));
        }
        msg.push_str(&format!(
            "\n  on {}, `blessh server status` says whether it is serving",
            printable(&self.wanted)
        ));
        msg
    }
}

/// The device is another server than the one asked for by name.
#[derive(Debug)]
pub struct OtherServer {
    pub id: String,
    /// The name in its INFO.
    pub name: String,
    wanted: String,
}

impl std::fmt::Display for OtherServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is now the server {:?}, not {:?}",
            self.id, self.name, self.wanted
        )
    }
}

impl std::error::Error for OtherServer {}

/// Whether the server on device `id` is the one wanted by name, if one is:
/// an INFO without a name leaves it at the name the server was found by.
pub fn check_name(info: &str, id: &str, wanted: Option<&str>) -> Result<(), OtherServer> {
    match (protocol::info_name(info), wanted) {
        (Some(n), Some(w)) if !name::same(n, w) => Err(OtherServer {
            id: id.to_owned(),
            name: n.to_owned(),
            wanted: w.to_owned(),
        }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_connected_to() {
        use Tried::*;
        for (heard, remembered, tried, yes) in [
            // The name decides once it is heard, in any case.
            (Some("my-pi"), false, No, true),
            (Some("MY-PI"), false, No, true),
            (Some("other"), false, No, false),
            (Some("other"), true, No, false),
            // Not heard: only a device that is remembered under it.
            (None, true, No, true),
            (None, false, No, false),
            // It turned out to be another server.
            (None, true, Remembered, false),
            (Some("my-pi"), true, Remembered, true),
            (Some("my-pi"), true, Heard, false),
        ] {
            assert_eq!(
                matches("my-pi", heard, remembered, tried),
                yes,
                "{heard:?} {remembered} {tried:?}"
            );
        }
    }

    #[test]
    fn another_server_is_left_out() {
        let mut s = Search::new("my-pi");
        // Remembered, but another server by now: once more if it says so.
        assert!(s.hears("1", None, true));
        s.is_other("1", "attic");
        assert!(!s.hears("1", None, true));
        assert!(s.hears("1", Some("my-pi"), true));
        s.is_other("1", "attic");
        assert!(!s.hears("1", Some("my-pi"), true));
        // Advertises the name and is another: never again.
        assert!(!s.hears("2", None, false));
        assert!(s.hears("2", Some("my-pi"), false));
        s.is_other("2", "cellar");
        assert!(!s.hears("2", Some("my-pi"), false));
        // The one that is wanted is still found.
        assert!(s.hears("3", Some("my-pi"), false));
    }

    #[test]
    fn the_error_tells_who_is_in_range() {
        let mut s = Search::new("my-pi");
        let advice = "\n  on my-pi, `blessh server status` says whether it is serving";
        assert_eq!(
            s.not_found(),
            format!("no blessh server named \"my-pi\" found{advice}")
        );
        s.hears("AA", None, false);
        let nameless = format!("name not heard: AA (try again, or connect by {DEVICE}){advice}");
        assert!(s.not_found().ends_with(&nameless), "{}", s.not_found());
        s.hears("BB", Some(""), false);
        s.hears("AA", Some("attic"), false);
        s.hears("CC", Some("bad\x1b[2J"), false);
        // Known under the wanted name, and another server.
        assert!(s.hears("DD", Some("my-pi"), false));
        s.is_other("DD", "cellar");
        s.hears("DD", Some("my-pi"), false);
        assert_eq!(
            s.not_found(),
            format!(
                "no blessh server named \"my-pi\" found\n  \
                 in range: attic, bad\\u{{1b}}[2J, cellar\n  \
                 in range, name not heard: BB (try again, or connect by {DEVICE}){advice}"
            )
        );
    }

    #[test]
    fn info_has_the_last_word() {
        let info = "name=attic;psm=128;chan=1";
        assert!(check_name(info, "AA", Some("Attic.")).is_ok());
        assert!(check_name(info, "AA", None).is_ok());
        for no_name in ["psm=128;chan=1", "name=;psm=128", "name=bad name", ""] {
            assert!(
                check_name(no_name, "AA", Some("my-pi")).is_ok(),
                "{no_name}"
            );
        }
        let e = check_name(info, "AA", Some("my-pi")).unwrap_err();
        assert_eq!(
            e.to_string(),
            "AA is now the server \"attic\", not \"my-pi\""
        );
    }
}
