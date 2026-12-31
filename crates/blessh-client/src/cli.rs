//! Command line of `blessh` and `blesshctl`, shared by every platform.
//!
//! ```text
//! blessh [ssh options] [user@]server [command]   run ssh over BLE
//! blesshctl <command> [options]                  the same as blessh --ctl <command>
//! ```
//!
//! `server` is the name a server advertises or its Bluetooth address, and
//! the rest is passed to the system ssh together with a ProxyCommand that
//! runs this program with `--ctl proxy`.

use std::{
    future::Future,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};

use blessh_core::versions::{self, Speaks};
use clap::{builder::NonEmptyStringValueParser, Parser};

use crate::listing::Format;

pub const USAGE: &str = "\
Usage: blessh [ssh options] [user@]server [command]
       blessh [ssh options] [user@]

Runs the system ssh over Bluetooth Low Energy: `server` is the name a
blessh server advertises or its Bluetooth address (AA:BB:CC:DD:EE:FF).
Everything else is passed to ssh, together with a ProxyCommand that runs
`blesshctl proxy`, a HostKeyAlias for the server's host key, Compression=yes
and ControlPath=none; the last three can be set on the command line. An
ssh that hides the rhythm of typing is told to do it with fewer packets,
unless ObscureKeystrokeTiming is set there or in ssh's configuration.

With -J (or -o ProxyJump=), blessh connects to the first jump host and
plain ssh goes on from there: `blessh -J my-pi admin@192.168.1.1`.

Without a server, blessh lists the servers in range on a terminal and
connects to the one whose key you press (1-9, then a-z); 0, q or Esc
quits. Without a terminal, `blessh` alone is `blesshctl scan`.

Environment: BLESSH_ADAPTER names the Bluetooth adapter to use (Linux, by
name, for example hci1, or by address); BLESSH_PROXY_ARGS adds options to
`blesshctl proxy` (for example `--gatt`).

`blesshctl` turns the server of this machine on and off and has the
commands for scripts; `blesshctl --help` lists them.";

/// `run` and `session` are for the system's services and not listed.
pub const CTL_USAGE: &str = "\
Usage: blesshctl <command> [options]

The server of this machine:
  enable    set the server up and start it, now and at every boot or login
  disable   stop the server and undo what enable set up
  status    show whether the server runs and under which name

For scripts and ssh_config:
  scan      list the servers in range
  proxy     connect to a server and relay the session (ssh's ProxyCommand)

`blesshctl <command> --help` lists the options of a command. `blesshctl` is
short for `blessh --ctl`.

To connect to a server: `blessh [user@]server`.";

/// What does to the server what `word` says, where the system has a command
/// for it. On a Mac `restart` is the form that also works in a session over
/// Bluetooth, which it ends (docs/macos-server.md).
fn system_command(word: &str, mac: bool) -> Option<&'static str> {
    Some(match (word, mac) {
        ("start", false) => "sudo systemctl start blessh-server",
        ("stop", false) => "sudo systemctl stop blessh-server",
        ("restart", false) => "sudo systemctl restart blessh-server",
        ("start", true) => "blesshctl enable",
        ("stop", true) => "blesshctl disable",
        ("restart", true) => "nohup brew services restart blessh >/dev/null 2>&1 &",
        _ => return None,
    })
}

/// What `blesshctl` says to a word that is none of its commands: most
/// likely the name of a server, or what systemctl would be told.
pub fn no_such_command(word: &str) -> String {
    let mut msg = format!("blesshctl: no such command: {word} (blesshctl --help lists them)");
    if let Some(command) = system_command(word, cfg!(target_os = "macos")) {
        msg.push_str(&format!("\n  to {word} the server: {command}"));
    } else if !word.is_empty() && !word.starts_with('-') {
        msg.push_str(&format!("\n  to connect to a server: blessh {word}"));
    }
    msg
}

/// List servers in range.
#[derive(Parser, Debug, Clone)]
#[command(name = "blessh", version = blessh_core::VERSION)]
pub struct ScanArgs {
    /// Bluetooth adapter to use, by name or address (Linux); BLESSH_ADAPTER
    /// sets it too.
    #[arg(long)]
    pub adapter: Option<String>,
    /// Seconds to scan; 0 scans until stopped.
    #[arg(long, default_value_t = 10)]
    pub timeout: u64,
    /// Output format: human (columns), tsv or json (one object per line).
    #[arg(long, value_enum, default_value_t = Format::Human)]
    pub format: Format,
}

impl ScanArgs {
    /// How long to scan; "until stopped" is a year.
    pub fn duration(&self) -> std::time::Duration {
        std::time::Duration::from_secs(match self.timeout {
            0 => 365 * 24 * 3600,
            t => t,
        })
    }
}

/// Connect to a server and relay the session over stdin/stdout
/// (OpenSSH ProxyCommand).
#[derive(Parser, Debug, Clone)]
#[command(name = "blessh", version = blessh_core::VERSION)]
pub struct ProxyArgs {
    /// The server: its advertised name, its address (AA:BB:CC:DD:EE:FF) or,
    /// on macOS, its CoreBluetooth identifier.
    #[arg(value_name = "SERVER", value_parser = NonEmptyStringValueParser::new())]
    pub target: String,
    /// Connect to this device (address, or CoreBluetooth identifier on
    /// macOS) without looking for the server by name, and check that the
    /// server's INFO names it SERVER.
    #[arg(long, value_name = "ID")]
    pub device: Option<String>,
    /// Bluetooth adapter to use, by name or address (Linux); BLESSH_ADAPTER
    /// sets it too.
    #[arg(long)]
    pub adapter: Option<String>,
    /// Seconds to scan for the server.
    #[arg(long, default_value_t = 15)]
    pub scan_timeout: u64,
    /// Use the GATT stream even if the server offers an L2CAP channel.
    #[arg(long)]
    pub gatt: bool,
    /// Usual receive MTU of this client on an L2CAP channel, in bytes: how
    /// much the server sends at a time. Smaller ones are tried by
    /// themselves where they are needed. No effect on macOS, where the
    /// system chooses.
    #[arg(long, value_name = "MTU", default_value_t = 1024,
          value_parser = blessh_core::protocol::parse_mtu)]
    pub l2cap_mtu: u16,
    /// Bytes the server echoes at the start of a channel, to see that the
    /// channel carries data both ways.
    #[arg(long, default_value_t = blessh_core::channel::DEFAULT_PROBE, hide = true)]
    pub probe: u16,
    /// Seconds the echo may stop before the channel counts as stalled and
    /// the next one is tried.
    #[arg(long, default_value_t = 3)]
    pub stall_timeout: u64,
    /// Seconds the handshake of one channel may take as a whole.
    #[arg(long, default_value_t = blessh_core::channel::HANDSHAKE_SECS, hide = true)]
    pub handshake_timeout: u64,
    /// GATT stream: receive window granted to the server, in bytes.
    #[arg(long, default_value_t = 32768)]
    pub window: u32,
    /// GATT stream: upper limit for frames written to the server (default:
    /// from the ATT MTU).
    #[arg(long)]
    pub max_frame: Option<usize>,
    /// Leave the BLE link up on exit, like a phone that keeps it for a few
    /// seconds (for tests).
    #[arg(long, hide = true)]
    pub keep_link: bool,
    /// GATT stream: write frames with response instead of without (for
    /// tests: clients whose platform loses writes without response).
    #[arg(long, hide = true)]
    pub write_with_response: bool,
}

/// ssh options that take a value (OpenSSH's getopt string in ssh.c).
const SSH_OPTIONS_WITH_VALUE: &[char] = &[
    'B', 'b', 'c', 'D', 'E', 'e', 'F', 'I', 'i', 'J', 'L', 'l', 'm', 'O', 'o', 'p', 'P', 'Q', 'R',
    'S', 'W', 'w',
];

/// Where ssh's options end and where the destination (`[user@]host`) is,
/// skipping options and their values. The two differ when `--` ends the
/// options: options added by blessh have to go before it.
fn destination(args: &[String]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            return (i + 1 < args.len()).then_some((i, i + 1));
        }
        let Some(flags) = a.strip_prefix('-').filter(|f| !f.is_empty()) else {
            return Some((i, i));
        };
        let mut chars = flags.chars();
        while let Some(c) = chars.next() {
            if SSH_OPTIONS_WITH_VALUE.contains(&c) {
                if chars.as_str().is_empty() {
                    // The value is the next argument.
                    i += 1;
                }
                break;
            }
        }
        i += 1;
    }
    None
}

/// Index of the destination in ssh's arguments.
pub fn destination_index(args: &[String]) -> Option<usize> {
    destination(args).map(|(_, d)| d)
}

/// ssh's arguments with blessh's own options `own` added after the user's
/// options, before `--` if the user ended them with it.
fn ssh_arguments(args: &[String], own: Vec<String>) -> Option<Vec<String>> {
    let (end, _) = destination(args)?;
    let mut out = args[..end].to_vec();
    out.extend(own);
    out.extend_from_slice(&args[end..]);
    Some(out)
}

/// The server to connect to, from ssh's destination: `[user@]host`, also
/// as `ssh://[user@]host[:port]`.
pub fn target_of(destination: &str) -> String {
    let d = destination.strip_prefix("ssh://").unwrap_or(destination);
    let host = d.rsplit_once('@').map_or(d, |(_, h)| h);
    let host = if destination.starts_with("ssh://") {
        host.rsplit_once(':').map_or(host, |(h, _)| h)
    } else {
        host
    };
    host.to_owned()
}

fn is_address(target: &str) -> bool {
    let octets: Vec<&str> = target.split(':').collect();
    octets.len() == 6
        && octets
            .iter()
            .all(|o| o.len() == 2 && o.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// Whether the target is CoreBluetooth's identifier of a device, a UUID;
/// longer than any server name.
fn is_identifier(target: &str) -> bool {
    let groups: Vec<usize> = target.split('-').map(str::len).collect();
    groups == [8, 4, 4, 4, 12] && target.bytes().all(|c| c == b'-' || c.is_ascii_hexdigit())
}

/// The name the server must have: the target, unless that is a device.
pub fn wanted_name(target: &str) -> Option<&str> {
    Some(target).filter(|t| !is_address(t) && !is_identifier(t))
}

/// Name under which ssh stores the server's host key: the advertised name
/// or the address, so that it does not depend on the user name or on the
/// way the server was selected.
pub fn host_key_alias(target: &str) -> String {
    if is_address(target) {
        format!("blessh-{}", target.to_ascii_lowercase().replace(':', ""))
    } else {
        format!("blessh-{target}")
    }
}

/// The value if `v`, the argument of `-o`, sets the ssh option `name`:
/// `Name=value` or `Name value` (case-insensitive, as ssh does).
fn option_value<'a>(v: &'a str, name: &str) -> Option<&'a str> {
    let v = v.trim_start();
    let (key, value) = (v.get(..name.len())?, &v[name.len()..]);
    let between: &[char] = &['=', ' ', '\t'];
    (key.eq_ignore_ascii_case(name) && value.starts_with(between))
        .then(|| value.trim_start_matches(between))
}

/// Whether the arguments already set an ssh option, as `-oName=value`,
/// `-o Name=value` or `-o Name value`.
fn sets_option(args: &[String], name: &str) -> bool {
    let has = |v: &str| option_value(v, name).is_some();
    args.iter().enumerate().any(|(i, a)| {
        a.strip_prefix("-o").is_some_and(|v| {
            if v.is_empty() {
                args.get(i + 1).is_some_and(|n| has(n))
            } else {
                has(v)
            }
        })
    })
}

/// Whether to tell the user that the server is the newer side: when it is,
/// and once in this process, which is one session. INFO is read more than
/// once on the way to it.
fn advises_update(info: &str, speaks: &Speaks, said: &AtomicBool) -> bool {
    versions::server_is_newer(info, speaks) && !said.swap(true, Ordering::Relaxed)
}

/// Tells the user, once and before SSH starts, that the server speaks a
/// newer version than this client. For a server that a session is possible
/// with: without one, the error says what to update.
pub fn advise_update(info: &str, speaks: &Speaks) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if advises_update(info, speaks, &SAID) {
        eprintln!("blessh: {}", versions::NEWER_SERVER);
    }
}

/// Resolves when ssh ends its ProxyCommand (SIGHUP or SIGTERM).
pub fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    let mut hup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = hup.recv() => {}
            _ = term.recv() => {}
        }
    })
}

/// `s` as one word of a ProxyCommand: ssh replaces `%` sequences in it and
/// gives it to a shell.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''").replace('%', "%%"))
}

/// The jump of `-J` or `-o ProxyJump=`, and what goes to the hosts on the way
/// as well.
#[derive(Debug, PartialEq)]
pub struct Jump {
    /// The last host, `[user@]host`, and its port.
    host: String,
    port: Option<String>,
    /// The ones before it, as given.
    before: Option<String>,
    /// The file of `-F`.
    config: Option<String>,
    /// How many `-v`.
    verbose: usize,
}

/// Takes the jump out of ssh's arguments: ssh would make the first
/// connection itself, over the network. `none` is no jump. Options count
/// after the destination too, up to the command, as they do for ssh.
///
/// A ProxyCommand of the user's is an error: it would replace blessh's, and
/// the session would not go over Bluetooth.
pub fn take_jump(args: &[String]) -> Result<(Vec<String>, Option<Jump>), String> {
    let mut rest = Vec::new();
    let mut hosts: Option<String> = None;
    let mut config = None;
    let mut verbose = 0;
    let mut destination = false;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let Some(flags) = a.strip_prefix('-').filter(|f| !f.is_empty() && a != "--") else {
            // Before the destination `--` ends the options for good.
            if destination || a == "--" {
                break;
            }
            destination = true;
            rest.push(a.clone());
            i += 1;
            continue;
        };
        let with_value = flags
            .char_indices()
            .find(|(_, c)| SSH_OPTIONS_WITH_VALUE.contains(c));
        let plain = &flags[..with_value.map_or(flags.len(), |(at, _)| at)];
        verbose += plain.matches('v').count();
        // The value is the rest of the argument or the next one.
        let (option, value, used) = match with_value {
            Some((at, c)) if at + 1 < flags.len() => (c, Some(&flags[at + 1..]), 1),
            Some((_, c)) => (c, args.get(i + 1).map(String::as_str), 2),
            None => (' ', None, 1),
        };
        let mut taken = None;
        match (option, value) {
            ('J', Some(v)) if hosts.is_some() => {
                return Err(format!(
                    "-J {v}: only one jump can be given (use commas for several hosts)"
                ));
            }
            ('J', v) => taken = v,
            ('o', Some(v)) => {
                if option_value(v, "ProxyCommand").is_some() {
                    return Err(
                        "ProxyCommand cannot be given: it is how blessh connects over Bluetooth"
                            .into(),
                    );
                }
                taken = option_value(v, "ProxyJump");
            }
            ('F', Some(v)) => config = Some(v.to_owned()),
            _ => {}
        }
        if let Some(v) = taken {
            // The first one counts, as for every option of ssh.
            hosts.get_or_insert_with(|| v.to_owned());
            if !plain.is_empty() {
                rest.push(format!("-{plain}"));
            }
        } else {
            rest.extend(args[i..].iter().take(used).cloned());
        }
        i += used;
    }
    rest.extend(args[i.min(args.len())..].iter().cloned());
    let Some(hosts) = hosts.filter(|h| !h.eq_ignore_ascii_case("none")) else {
        return Ok((rest, None));
    };
    let (before, last) = match hosts.rsplit_once(',') {
        Some((before, last)) => (Some(before.to_owned()), last),
        None => (None, hosts.as_str()),
    };
    let Some((host, port)) = jump_host(last) else {
        return Err(format!("invalid jump host: \"{last}\""));
    };
    if !names_server(&rest) {
        return Err(format!(
            "no destination given: blessh -J {hosts} [user@]host"
        ));
    }
    let jump = Jump {
        host,
        port,
        before,
        config,
        verbose,
    };
    Ok((rest, Some(jump)))
}

/// The ProxyCommand for a jump, the one ssh makes of `-J` with blessh (`exe`)
/// in place of ssh: the last host carries the connection to the destination
/// and is itself reached through the ones before it. So the first host is
/// the one that is given to blessh without a jump.
fn jump_command(jump: &Jump, exe: &str) -> String {
    let mut command = shell_quote(exe);
    for (name, value) in [
        ("-p", &jump.port),
        ("-J", &jump.before),
        ("-F", &jump.config),
    ] {
        if let Some(v) = value {
            command.push_str(&format!(" {name} {}", shell_quote(v)));
        }
    }
    if jump.verbose > 0 {
        command.push_str(&format!(" -{}", "v".repeat(jump.verbose.min(3))));
    }
    command.push_str(&format!(" -W '[%h]:%p' -- {}", shell_quote(&jump.host)));
    command
}

/// A host of `-J` as ssh's destination, and its port: ssh takes a port in a
/// destination only from `ssh://`, which is left to it. An address with
/// colons is in brackets, as for ssh; a Bluetooth address needs none.
fn jump_host(hop: &str) -> Option<(String, Option<String>)> {
    if hop.starts_with("ssh://") {
        return (!target_of(hop).is_empty()).then(|| (hop.to_owned(), None));
    }
    let at = hop.rfind('@').map_or(0, |i| i + 1);
    let (user, host) = hop.split_at(at);
    let (host, port) = if is_address(host) {
        (host, None)
    } else if let Some(h) = host.strip_prefix('[') {
        let (h, after) = h.split_once(']')?;
        match after.strip_prefix(':') {
            None if !after.is_empty() => return None,
            port => (h, port),
        }
    } else {
        host.split_once(':')
            .map_or((host, None), |(h, p)| (h, Some(p)))
    };
    let port = port.filter(|p| !p.is_empty());
    if host.is_empty() || user == "@" || port.is_some_and(|p| p.parse::<u16>().is_err()) {
        return None;
    }
    Some((format!("{user}{host}"), port.map(str::to_owned)))
}

/// Whether the arguments name a server; without one, blessh lets the user
/// pick it (`blessh`, `blessh alice@`, `blessh -l alice`).
pub fn names_server(args: &[String]) -> bool {
    destination_index(args).is_some_and(|d| !target_of(&args[d]).is_empty())
}

/// The arguments with `server` as ssh's destination: in place of an empty
/// one (`alice@` becomes `alice@server`), else appended.
pub fn with_server(args: &[String], server: &str) -> Vec<String> {
    let mut args = args.to_vec();
    match destination_index(&args) {
        Some(d) => args[d].push_str(server),
        None => args.push(server.to_owned()),
    }
    args
}

/// Whether the arguments say who logs in: a destination with `user@`,
/// `-l user` or `-o User=user`.
pub fn names_user(args: &[String]) -> bool {
    if sets_option(args, "User") {
        return true;
    }
    let (end, dest) = match destination(args) {
        Some((end, dest)) => (end, Some(dest)),
        None => (args.len(), None),
    };
    if dest.is_some_and(|d| args[d].contains('@')) {
        return true;
    }
    // `-l`, alone or after flags without a value (`-vl alice`, `-lalice`).
    let mut i = 0;
    while i < end {
        let flags = args[i].strip_prefix('-').unwrap_or_default();
        let mut chars = flags.chars();
        while let Some(c) = chars.next() {
            if c == 'l' {
                return true;
            }
            if SSH_OPTIONS_WITH_VALUE.contains(&c) {
                if chars.as_str().is_empty() {
                    i += 1;
                }
                break;
            }
        }
        i += 1;
    }
    false
}

/// How ssh hides the rhythm of typing in blessh's sessions. By default it
/// sends a packet every 20 ms, and the server answers each: that fills a slow
/// link, and packets both ways at once can hang the Bluetooth controller of
/// small Raspberry Pi boards.
const KEYSTROKE_TIMING: &str = "interval:100";

/// What ssh makes of these arguments and its configuration files, as
/// `ssh -G` prints it.
pub fn ssh_settings(args: &[String]) -> Option<String> {
    let out = Command::new("ssh")
        .arg("-G")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The option for KEYSTROKE_TIMING, by ssh's `settings`: only for an ssh
/// that knows it (OpenSSH 9.5; an older one would end with an error) and has
/// its default there. A `yes` that the user wrote looks like the default.
fn keystroke_option(settings: &str) -> Vec<String> {
    if settings.lines().any(|l| l == "obscurekeystroketiming yes") {
        vec![
            "-o".into(),
            format!("ObscureKeystrokeTiming={KEYSTROKE_TIMING}"),
        ]
    } else {
        Vec::new()
    }
}

/// The options blessh gives ssh, to go after the user's own in `args`:
/// for a session with the server `target`, or, without one, with a host
/// behind a jump. That is a host of the network, whose key has its own name.
fn own_options(args: &[String], target: Option<&str>, proxy: &str) -> Vec<String> {
    let mut own = vec!["-o".to_owned(), format!("ProxyCommand={proxy}")];
    if let Some(target) = target {
        if !sets_option(args, "HostKeyAlias") {
            own.push("-o".into());
            own.push(format!("HostKeyAlias={}", host_key_alias(target)));
        }
    }
    // BLE is slow: compress unless told otherwise. Behind a jump too: what
    // the first host carries is encrypted already and does not compress.
    if !sets_option(args, "Compression") {
        own.push("-o".into());
        own.push("Compression=yes".into());
    }
    // ssh asks a ControlMaster before it starts the ProxyCommand, and the
    // user's configuration can lead it to one that runs over the network.
    // Always added: ssh keeps a path given before it, and `-S` anywhere.
    own.push("-o".into());
    own.push("ControlPath=none".into());
    own
}

/// Runs ssh with a ProxyCommand through this program; returns only on
/// error. With `device`, the proxy connects to that device and checks that
/// it is the server named in the arguments.
pub fn exec_ssh(args: &[String], device: Option<&str>) -> std::io::Error {
    let Some(dest) = destination_index(args) else {
        return std::io::Error::other(format!("no destination given\n\n{USAGE}"));
    };
    let target = target_of(&args[dest]);
    let exe = this_program();
    let extra = std::env::var("BLESSH_PROXY_ARGS").unwrap_or_default();
    let proxy = format!(
        "{} --ctl proxy {}{}",
        shell_quote(&exe),
        if extra.is_empty() {
            String::new()
        } else {
            format!("{extra} ")
        },
        match device {
            Some(d) => format!("--device {} {}", shell_quote(d), shell_quote(&target)),
            None => shell_quote(&target),
        }
    );
    run_ssh(args, own_options(args, Some(&target), &proxy))
}

/// Runs ssh to the destination in `args` through `jump`, whose first host
/// blessh connects to; returns only on error.
pub fn exec_jump(args: &[String], jump: &Jump) -> std::io::Error {
    let proxy = jump_command(jump, &this_program());
    run_ssh(args, own_options(args, None, &proxy))
}

fn this_program() -> String {
    match std::env::current_exe() {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(_) => "blessh".into(),
    }
}

/// Runs ssh with blessh's options `own` after the user's.
fn run_ssh(args: &[String], mut own: Vec<String>) -> std::io::Error {
    // Asked with blessh's options: with a ProxyCommand ssh looks up no name.
    if let Some(settings) = ssh_arguments(args, own.clone()).and_then(|a| ssh_settings(&a)) {
        own.extend(keystroke_option(&settings));
    }
    let mut cmd = Command::new("ssh");
    cmd.args(ssh_arguments(args, own).unwrap_or_else(|| args.to_vec()));
    cmd.exec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_receive_mtu_is_one_number() {
        let parse = |v: &str| ProxyArgs::try_parse_from(["proxy", "pi", "--l2cap-mtu", v]);
        let default = ProxyArgs::try_parse_from(["proxy", "pi"]).unwrap();
        assert_eq!(default.l2cap_mtu, 1024);
        assert_eq!(parse("64").unwrap().l2cap_mtu, 64);
        for bad in ["22", "0", "1024,64", "big"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_proxy_needs_a_server() {
        for none in [&["proxy"][..], &["proxy", ""], &["proxy", "--gatt"]] {
            assert!(ProxyArgs::try_parse_from(none).is_err(), "{none:?}");
        }
    }

    #[test]
    fn a_name_is_wanted_unless_a_device_is_given() {
        for name in ["my-pi", "my-pi.", "deadbeef", "a-b-c-d-e"] {
            assert_eq!(wanted_name(name), Some(name));
        }
        for device in [
            "AA:BB:CC:dd:ee:ff",
            "5bf49971-fdc4-b2cd-b17c-4da2874bd0c2",
            "5BF49971-FDC4-B2CD-B17C-4DA2874BD0C2",
        ] {
            assert_eq!(wanted_name(device), None);
        }
    }

    #[test]
    fn an_update_is_advised_once() {
        let speaks = Speaks {
            l2cap: &[1],
            gatt: &[1],
        };
        let said = AtomicBool::new(false);
        assert!(!advises_update("psm=128;chan=1", &speaks, &said));
        assert!(advises_update("psm=128;chan=1,2", &speaks, &said));
        assert!(!advises_update("psm=128;chan=1,2", &speaks, &said));
    }

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn finds_the_destination() {
        assert_eq!(destination_index(&v(&["user@pi"])), Some(0));
        assert_eq!(destination_index(&v(&["-p", "22", "pi", "ls"])), Some(2));
        assert_eq!(destination_index(&v(&["-p22", "-v", "pi"])), Some(2));
        assert_eq!(destination_index(&v(&["-vvp", "22", "pi"])), Some(2));
        assert_eq!(
            destination_index(&v(&["-o", "User=x", "-t", "pi", "-l"])),
            Some(3)
        );
        assert_eq!(destination_index(&v(&["-oUser=x", "pi"])), Some(1));
        assert_eq!(
            destination_index(&v(&["-N", "-L", "8080:h:80", "pi"])),
            Some(3)
        );
        assert_eq!(destination_index(&v(&["--", "-weird"])), Some(1));
        assert_eq!(destination_index(&v(&["-v"])), None);
        assert_eq!(destination_index(&v(&[])), None);
    }

    #[test]
    fn own_options_go_before_the_destination_and_before_a_double_dash() {
        let own = || v(&["-o", "X=1"]);
        assert_eq!(
            ssh_arguments(&v(&["-p", "22", "pi", "ls"]), own()),
            Some(v(&["-p", "22", "-o", "X=1", "pi", "ls"]))
        );
        // What `scp -S blessh` and `sftp -S blessh` run.
        assert_eq!(
            ssh_arguments(&v(&["-x", "-l", "alice", "-s", "--", "pi", "sftp"]), own()),
            Some(v(&[
                "-x", "-l", "alice", "-s", "-o", "X=1", "--", "pi", "sftp"
            ]))
        );
        // `--` as the value of an option does not end the options.
        assert_eq!(
            ssh_arguments(&v(&["-l", "--", "pi"]), own()),
            Some(v(&["-l", "--", "-o", "X=1", "pi"]))
        );
        assert_eq!(ssh_arguments(&v(&["-v"]), own()), None);
    }

    #[test]
    fn a_control_path_of_the_command_line_comes_before_none() {
        let run = |args: &[&str]| {
            let args = v(args);
            ssh_arguments(&args, own_options(&args, Some("pi"), "relay pi")).unwrap()
        };
        assert_eq!(
            run(&["pi", "ls"]),
            v(&[
                "-o",
                "ProxyCommand=relay pi",
                "-o",
                "HostKeyAlias=blessh-pi",
                "-o",
                "Compression=yes",
                "-o",
                "ControlPath=none",
                "pi",
                "ls"
            ])
        );
        for given in [
            &["-S", "/s"][..],
            &["-S/s"],
            &["-o", "ControlPath=/s"],
            &["-oControlPath=/s"],
            &["-S", "/s", "-O", "exit"],
        ] {
            let out = run(&[given, &["--", "pi"]].concat());
            assert_eq!(out[..given.len()], v(given));
            assert_eq!(out[out.len() - 3..], v(&["ControlPath=none", "--", "pi"]));
        }
    }

    fn jump(args: &[&str]) -> (Vec<String>, String) {
        let (rest, jump) = take_jump(&v(args)).unwrap();
        (rest, jump_command(&jump.unwrap(), "/bin/blessh"))
    }

    #[test]
    fn a_jump_is_blessh_to_the_first_host() {
        let to = |host: &str| format!("'/bin/blessh' -W '[%h]:%p' -- '{host}'");
        for (args, rest) in [
            (&["-J", "b", "pi", "ls"][..], &["pi", "ls"][..]),
            (&["-Jb", "pi"], &["pi"]),
            (&["-tJ", "b", "pi"], &["-t", "pi"]),
            (&["-o", "ProxyJump=b", "pi"], &["pi"]),
            (&["-oproxyjump b", "pi"], &["pi"]),
            (&["-to", "ProxyJump = b", "pi"], &["-t", "pi"]),
            // The first one counts, as for every option.
            (&["-J", "b", "-o", "ProxyJump=c", "pi"], &["pi"]),
            // ssh takes options after the destination too.
            (
                &["pi", "-J", "b", "ls", "-J", "c"],
                &["pi", "ls", "-J", "c"],
            ),
            // What `scp -S blessh -J b` runs.
            (
                &[
                    "-x",
                    "-oRemoteCommand=none",
                    "-J",
                    "b",
                    "-l",
                    "al",
                    "--",
                    "pi",
                    "scp",
                ],
                &["-x", "-oRemoteCommand=none", "-l", "al", "--", "pi", "scp"],
            ),
        ] {
            assert_eq!(jump(args), (v(rest), to("b")), "{args:?}");
        }
        for (hop, host) in [
            ("al@b", "al@b"),
            ("al@AA:BB:CC:DD:EE:FF", "al@AA:BB:CC:DD:EE:FF"),
            ("[AA:BB:CC:DD:EE:FF]", "AA:BB:CC:DD:EE:FF"),
            ("ssh://al@b:2222", "ssh://al@b:2222"),
            ("o'b%", "o'\\''b%%"),
        ] {
            assert_eq!(jump(&["-J", hop, "pi"]).1, to(host), "{hop}");
        }
    }

    #[test]
    fn the_hosts_after_the_first_are_ssh_s() {
        // The last host is reached through the ones before it, as with ssh;
        // of `-F` and `-v` they get their part, of other options nothing.
        assert_eq!(
            jump(&[
                "-vF",
                "my conf",
                "-i",
                "k",
                "-vv",
                "-vJ",
                "a:1,al@b:22",
                "-p",
                "9",
                "pi"
            ]),
            (
                v(&["-vF", "my conf", "-i", "k", "-vv", "-v", "-p", "9", "pi"]),
                "'/bin/blessh' -p '22' -J 'a:1' -F 'my conf' -vvv -W '[%h]:%p' -- 'al@b'".into()
            )
        );
        assert_eq!(
            jump(&["-J", "a,[fe80::1]:22", "pi"]).1,
            "'/bin/blessh' -p '22' -J 'a' -W '[%h]:%p' -- 'fe80::1'"
        );
        // What the first of these runs: blessh to `a`, then ssh.
        assert_eq!(
            jump(&["-J", "a", "-W", "[pi]:22", "--", "b"]),
            (
                v(&["-W", "[pi]:22", "--", "b"]),
                "'/bin/blessh' -W '[%h]:%p' -- 'a'".into()
            )
        );
        // The destination's key has its own name, and its stream is the one
        // that can be compressed.
        let own = |args: &[&str]| own_options(&v(args), None, "relay").join(" ");
        assert_eq!(
            own(&["pi"]),
            "-o ProxyCommand=relay -o Compression=yes -o ControlPath=none"
        );
        assert_eq!(
            own(&["-o", "Compression=no", "pi"]),
            "-o ProxyCommand=relay -o ControlPath=none"
        );
    }

    #[test]
    fn without_a_jump_the_arguments_stay() {
        for args in [
            &["pi"][..],
            &[],
            &["alice@"],
            &["pi", "ssh", "-J", "b", "x"],
            &["pi", "--", "-J", "b"],
            &["--", "pi", "-J", "b"],
            &["-i", "-J", "pi"],
            &["-vW", "h:80", "pi"],
            &["-W", "[fe80::1]:22", "pi"],
            &["-J"],
            &["-o"],
        ] {
            let args = v(args);
            assert_eq!(take_jump(&args), Ok((args.clone(), None)), "{args:?}");
        }
        for none in [&["-J", "none"][..], &["-oProxyJump=None"], &["-Jnone"]] {
            let args = v(&[none, &["pi", "ls"]].concat());
            assert_eq!(take_jump(&args), Ok((v(&["pi", "ls"]), None)));
        }
    }

    #[test]
    fn what_a_jump_cannot_be() {
        for (args, says) in [
            (&["-J", "a", "-J", "b", "pi"][..], "only one jump"),
            (&["-J", "none", "-J", "b", "pi"], "only one jump"),
            (&["-J", "b"], "no destination given: blessh -J b"),
            (&["-J", "b", "alice@"], "no destination given"),
            (&["-J", "", "pi"], "invalid jump host: \"\""),
            (&["-J", "a,", "pi"], "invalid jump host"),
            (&["-J", "@b", "pi"], "invalid jump host"),
            (&["-J", "al@", "pi"], "invalid jump host"),
            (&["-J", "b:ssh", "pi"], "invalid jump host"),
            (&["-J", "fe80::1", "pi"], "invalid jump host"),
            (&["-J", "[fe80::1", "pi"], "invalid jump host"),
            (&["-J", "[b]x", "pi"], "invalid jump host"),
            (&["-J", "ssh://", "pi"], "invalid jump host"),
            (
                &["-o", "ProxyCommand=nc %h %p", "pi"],
                "ProxyCommand cannot",
            ),
            (&["-oproxycommand none", "pi"], "ProxyCommand cannot"),
            (&["pi", "-to", "ProxyCommand\tx"], "ProxyCommand cannot"),
        ] {
            let e = take_jump(&v(args)).unwrap_err();
            assert!(e.contains(says), "{args:?}: {e}");
        }
    }

    #[test]
    fn the_rhythm_of_typing_is_left_to_the_user_and_to_an_older_ssh() {
        let given = format!("ObscureKeystrokeTiming={KEYSTROKE_TIMING}");
        assert_eq!(
            keystroke_option("user pi\nobscurekeystroketiming yes\nport 22\n"),
            v(&["-o", &given])
        );
        for settings in [
            "",
            "user pi\nport 22\n",
            "obscurekeystroketiming no\n",
            "obscurekeystroketiming 50\n",
        ] {
            assert!(keystroke_option(settings).is_empty(), "{settings:?}");
        }
    }

    #[test]
    fn target_and_alias() {
        assert_eq!(target_of("alice@my-pi"), "my-pi");
        assert_eq!(target_of("my-pi"), "my-pi");
        assert_eq!(target_of("ssh://alice@my-pi:22"), "my-pi");
        assert_eq!(target_of("alice@AA:BB:CC:DD:EE:FF"), "AA:BB:CC:DD:EE:FF");
        assert_eq!(host_key_alias("my-pi"), "blessh-my-pi");
        assert_eq!(host_key_alias("AA:BB:CC:DD:EE:FF"), "blessh-aabbccddeeff");
    }

    #[test]
    fn server_to_pick() {
        assert!(names_server(&v(&["pi"])));
        assert!(names_server(&v(&["-l", "alice", "pi", "ls"])));
        assert!(!names_server(&v(&[])));
        assert!(!names_server(&v(&["alice@"])));
        assert!(!names_server(&v(&["-l", "alice"])));
        assert!(!names_server(&v(&["-L", "8080:localhost:80"])));
        assert_eq!(
            with_server(&v(&["alice@", "ls"]), "pi"),
            v(&["alice@pi", "ls"])
        );
        assert_eq!(
            with_server(&v(&["-l", "alice"]), "pi"),
            v(&["-l", "alice", "pi"])
        );
        assert_eq!(with_server(&v(&[]), "pi"), v(&["pi"]));
    }

    #[test]
    fn sees_a_user_in_the_arguments() {
        assert!(names_user(&v(&["alice@"])));
        assert!(names_user(&v(&["-p", "22", "alice@", "uname"])));
        assert!(names_user(&v(&["-l", "alice"])));
        assert!(names_user(&v(&["-lalice"])));
        assert!(names_user(&v(&["-vl", "alice"])));
        assert!(names_user(&v(&["-o", "User=alice"])));
        assert!(names_user(&v(&["-oUser=alice"])));
        assert!(!names_user(&v(&[])));
        assert!(!names_user(&v(&["-p", "22"])));
        assert!(!names_user(&v(&["-L", "8080:localhost:80"])));
        // The value of another option is not `-l`.
        assert!(!names_user(&v(&["-i", "-l"])));
        assert!(!names_user(&v(&["-o", "UserKnownHostsFile=x"])));
    }

    #[test]
    fn a_word_that_is_no_command_is_taken_for_a_server() {
        assert!(no_such_command("my-pi").ends_with("\n  to connect to a server: blessh my-pi"));
        for word in ["", "--gatt"] {
            assert!(!no_such_command(word).contains("to connect"), "{word:?}");
        }
    }

    #[test]
    fn what_the_system_does_to_the_server_is_named() {
        for word in ["start", "stop", "restart"] {
            let command = format!("sudo systemctl {word} blessh-server");
            assert_eq!(system_command(word, false), Some(command.as_str()));
            assert!(system_command(word, true).is_some_and(|c| !c.contains("systemctl")));
            let says = no_such_command(word);
            assert!(
                says.contains(&format!("\n  to {word} the server: ")),
                "{says}"
            );
            assert!(!says.contains("to connect"), "{says}");
        }
        assert_eq!(system_command("my-pi", false), None);
    }

    #[test]
    fn detects_options_already_set() {
        assert!(sets_option(&v(&["-oHostKeyAlias=x", "pi"]), "HostKeyAlias"));
        assert!(sets_option(
            &v(&["-o", "hostkeyalias x", "pi"]),
            "HostKeyAlias"
        ));
        assert!(!sets_option(&v(&["-o", "User=x", "pi"]), "HostKeyAlias"));
        assert!(!sets_option(&v(&["-oHostKeyAliasX=1"]), "HostKeyAlias"));
    }
}
