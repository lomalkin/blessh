//! Settings of the Linux server as variables (docs/linux.md, "Server
//! settings"): one variable per common option. systemd passes them to the
//! server from `/etc/default/blessh`; the server takes them where no flag
//! on its command line (the options in `BLESSH_ARGS`) says otherwise.
//! `blessh server status` reads the same file to show what applies.

use blessh_core::name;

pub const NAME: &str = "BLESSH_NAME";
pub const ADAPTER: &str = "BLESSH_ADAPTER";
pub const MAX_SESSIONS: &str = "BLESSH_MAX_SESSIONS";
pub const L2CAP: &str = "BLESSH_L2CAP";
pub const DISCOVERABLE: &str = "BLESSH_DISCOVERABLE";
/// Read by `unblock-bluetooth`, which systemd runs before the server; the
/// server only reports it.
pub const UNBLOCK: &str = "BLESSH_UNBLOCK_BLUETOOTH_ON_START";
pub const ARGS: &str = "BLESSH_ARGS";

/// The names the settings file may set.
const KNOWN: [&str; 7] = [
    NAME,
    ADAPTER,
    MAX_SESSIONS,
    L2CAP,
    DISCOVERABLE,
    UNBLOCK,
    ARGS,
];

/// What the variables say; `None` where a variable is unset or empty.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Vars {
    pub name: Option<String>,
    pub adapter: Option<String>,
    pub max_sessions: Option<usize>,
    pub l2cap: Option<bool>,
    pub discoverable: Option<bool>,
    pub unblock: Option<bool>,
}

fn yes_no(var: &str, value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err(format!("{var}={value}: yes or no")),
    }
}

/// Reads the variables through `get`. An empty value counts as unset, so
/// that the settings file can list every variable.
pub fn vars(get: impl Fn(&str) -> Option<String>) -> Result<Vars, String> {
    let set = |var: &str| {
        get(var)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let name = set(NAME);
    if let Some(n) = &name {
        name::check(n).map_err(|e| format!("{NAME}={n}: {e}"))?;
    }
    Ok(Vars {
        name,
        adapter: set(ADAPTER),
        max_sessions: set(MAX_SESSIONS)
            .map(|v| match v.parse::<usize>() {
                Ok(n) if n > 0 => Ok(n),
                _ => Err(format!("{MAX_SESSIONS}={v}: a number above 0")),
            })
            .transpose()?,
        l2cap: set(L2CAP).map(|v| yes_no(L2CAP, &v)).transpose()?,
        discoverable: set(DISCOVERABLE)
            .map(|v| yes_no(DISCOVERABLE, &v))
            .transpose()?,
        unblock: set(UNBLOCK).map(|v| yes_no(UNBLOCK, &v)).transpose()?,
    })
}

/// The assignments of a settings file, as systemd reads an
/// `EnvironmentFile`: `NAME=value` lines, `#` and `;` comments, a value
/// in single or double quotes taken without them. A later line wins.
pub fn parse_file(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(';'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| {
            let v = v.trim();
            let v = ['"', '\'']
                .iter()
                .find_map(|q| v.strip_prefix(*q).and_then(|v| v.strip_suffix(*q)))
                .unwrap_or(v);
            (k.trim().to_owned(), v.to_owned())
        })
        .collect()
}

/// The value of a name in the assignments of a file.
pub fn lookup(pairs: &[(String, String)], var: &str) -> Option<String> {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k == var)
        .map(|(_, v)| v.clone())
}

/// Names in the file that look like settings of blessh and are not: a
/// misspelt one would be ignored without a word.
pub fn unknown(pairs: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = pairs
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| k.starts_with("BLESSH_") && !KNOWN.contains(&k.as_str()))
        .collect();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(text: &str) -> Result<Vars, String> {
        let pairs = parse_file(text);
        vars(|k| lookup(&pairs, k))
    }

    #[test]
    fn file_lines() {
        let pairs = parse_file(
            "# a comment\n\nBLESSH_NAME=my-pi\n  BLESSH_ARGS=\"--name other --discoverable\"  \n\
             BLESSH_ADAPTER='hci1'\n; another\nnot an assignment\nBLESSH_NAME=later\n",
        );
        assert_eq!(lookup(&pairs, NAME).as_deref(), Some("later"));
        assert_eq!(
            lookup(&pairs, ARGS).as_deref(),
            Some("--name other --discoverable")
        );
        assert_eq!(lookup(&pairs, ADAPTER).as_deref(), Some("hci1"));
        assert_eq!(lookup(&pairs, L2CAP), None);
    }

    #[test]
    fn empty_values_are_unset() {
        assert_eq!(
            from("BLESSH_NAME=\nBLESSH_ADAPTER=\"\"\nBLESSH_MAX_SESSIONS=\n"),
            Ok(Vars::default())
        );
    }

    #[test]
    fn values() {
        assert_eq!(
            from(
                "BLESSH_NAME=my-pi\nBLESSH_ADAPTER=hci1\nBLESSH_MAX_SESSIONS=8\n\
                 BLESSH_L2CAP=no\nBLESSH_DISCOVERABLE=Yes\nBLESSH_UNBLOCK_BLUETOOTH_ON_START=yes\n"
            ),
            Ok(Vars {
                name: Some("my-pi".into()),
                adapter: Some("hci1".into()),
                max_sessions: Some(8),
                l2cap: Some(false),
                discoverable: Some(true),
                unblock: Some(true),
            })
        );
    }

    #[test]
    fn what_is_wrong_is_named() {
        for (text, part) in [
            ("BLESSH_MAX_SESSIONS=four\n", "BLESSH_MAX_SESSIONS=four"),
            ("BLESSH_MAX_SESSIONS=0\n", "BLESSH_MAX_SESSIONS=0"),
            ("BLESSH_L2CAP=off\n", "BLESSH_L2CAP=off: yes or no"),
            ("BLESSH_DISCOVERABLE=1\n", "BLESSH_DISCOVERABLE=1"),
            ("BLESSH_NAME=my pi\n", "BLESSH_NAME=my pi"),
        ] {
            let e = from(text).unwrap_err();
            assert!(e.contains(part), "{text:?}: {e}");
        }
    }

    #[test]
    fn misspelt_names() {
        let pairs = parse_file("BLESSH_NAME=a\nBLESSH_ADAPTOR=hci1\nPATH=/bin\nBLESSH_ARGS=\n");
        assert_eq!(unknown(&pairs), vec!["BLESSH_ADAPTOR".to_owned()]);
    }
}
