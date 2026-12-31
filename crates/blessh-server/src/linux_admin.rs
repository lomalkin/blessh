//! `blessh server enable|disable|status` on Linux: the blessh package
//! installs the systemd units turned off; `enable` turns them on, and
//! `status` checks what the server depends on (BlueZ, the adapter, sshd)
//! and shows what it serves (docs/linux.md).
//!
//! `enable` and `disable` run themselves again through sudo when not
//! root; `status` runs the checks that need root (sshd's view of its
//! configuration) only as root and says so otherwise.

use std::{
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

use clap::Parser;

use crate::{
    linux::{Effective, Source},
    report::{check, info, Level},
};

const UNITS: [&str; 2] = ["blessh-session.socket", "blessh-server.service"];
const UNIT_FILE: &str = "/usr/lib/systemd/system/blessh-server.service";
const DEFAULTS: &str = "/etc/default/blessh";
const SSHD: &str = "/usr/sbin/sshd";
const SSHD_CONFIG: &str = "/etc/blessh/sshd_config";
const SSHD_TEST: &str = "sudo sshd -t -f /etc/blessh/sshd_config";
const HOST_KEY: &str = "/etc/ssh/ssh_host_ed25519_key.pub";
const MAIN_CONF: &str = "/etc/bluetooth/main.conf";
const ECRED: &str = "/sys/module/bluetooth/parameters/enable_ecred";
const RADIOS_DOC: &str =
    "https://github.com/lomalkin/blessh/blob/main/docs/linux.md#bluetooth-blocked-at-start";

#[derive(Parser, Debug)]
struct Args {}

pub fn main(cmd: &str, argv: Vec<String>) -> i32 {
    let _ = Args::parse_from(argv);
    if !Path::new(UNIT_FILE).exists() {
        eprintln!(
            "blessh server: the server's systemd units are not installed; install the blessh package"
        );
        return 1;
    }
    match cmd {
        "enable" => {
            if !Path::new(SSHD).exists() {
                eprintln!("{}", NO_SSHD.trim_end());
                return 1;
            }
            as_root(cmd).unwrap_or_else(|| systemctl(&["enable", "--now"]))
        }
        "disable" => as_root(cmd).unwrap_or_else(|| systemctl(&["disable", "--now"])),
        _ => status(),
    }
}

/// Why `enable` refuses without sshd, and what to do.
pub const NO_SSHD: &str = "\
blessh server: the server needs OpenSSH's server, which is not installed.
  Install it with the system's package manager (the package is openssh-server
  on most systems). Where that turns on network SSH too: BLE does not need it.
  Then: blessh server enable
";

fn is_root() -> bool {
    // SAFETY: no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// Runs `blessh server <cmd>` again through sudo unless root; Some(code)
/// if it could not.
fn as_root(cmd: &str) -> Option<i32> {
    if is_root() {
        return None;
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| "/usr/bin/blessh".into());
    let e = Command::new("sudo").arg(exe).args(["server", cmd]).exec();
    eprintln!("blessh server: cannot run sudo: {e}");
    Some(1)
}

/// Runs systemctl on both units (as root), then shows the status.
fn systemctl(verb: &[&str]) -> i32 {
    match Command::new("systemctl").args(verb).args(UNITS).status() {
        Ok(s) if s.success() => {
            status();
            0
        }
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("blessh server: cannot run systemctl: {e}");
            1
        }
    }
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn unit_state(verb: &str, unit: &str) -> String {
    output("systemctl", &[verb, unit]).unwrap_or_else(|| "unknown".into())
}

/// What keeps the server from serving, for the last lines of status: what
/// is wrong, up to the colon before the command, and the one command that
/// is next.
#[derive(Debug, PartialEq, Eq)]
struct Stop {
    what: String,
    command: &'static str,
}

fn stop(what: impl Into<String>, command: &'static str) -> Option<Stop> {
    Some(Stop {
        what: what.into(),
        command,
    })
}

const STATUS: &str = "blessh server status";
const RESTART: &str = "sudo systemctl restart blessh-server";

/// BlueZ's version as (major, minor), from `bluetoothctl --version`
/// ("bluetoothctl: 5.82").
fn parse_bluez(text: &str) -> Option<(u32, u32)> {
    let v = text.split_whitespace().last()?;
    let (major, minor) = v.split_once('.')?;
    let minor: String = minor.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// The `Channels` setting in bluetoothd's main.conf (the last one wins).
fn parse_channels(main_conf: &str) -> Option<u32> {
    main_conf
        .lines()
        .filter_map(|l| {
            let (k, v) = l.trim().split_once('=')?;
            (k.trim() == "Channels").then(|| v.trim().parse().ok())?
        })
        .next_back()
}

/// A keyword's value in `sshd -T` output. The keywords are in lower case
/// up to OpenSSH 10.5 and as they are spelt in sshd_config from 10.6 on.
fn sshd_value<'a>(dump: &'a str, key: &str) -> Option<&'a str> {
    dump.lines().find_map(|l| {
        let (k, v) = l.split_once(' ')?;
        k.eq_ignore_ascii_case(key).then_some(v)
    })
}

/// The login policy BLE sessions get, from `sshd -T`.
fn policy(dump: &str) -> String {
    let yes = |k| sshd_value(dump, k) == Some("yes");
    let pw = if yes("passwordauthentication") || yes("kbdinteractiveauthentication") {
        "yes"
    } else {
        "no"
    };
    let root = match sshd_value(dump, "permitrootlogin") {
        // Read as "needs no password" by who does not know the setting.
        Some("without-password" | "prohibit-password") => "by key only",
        v => v.unwrap_or("?"),
    };
    let mut p = format!("as network SSH: passwords {pw}, root {root}");
    for (key, name) in [
        ("allowusers", "AllowUsers"),
        ("allowgroups", "AllowGroups"),
        ("denyusers", "DenyUsers"),
        ("denygroups", "DenyGroups"),
    ] {
        if let Some(v) = sshd_value(dump, key) {
            p.push_str(&format!(", {name} {v}"));
        }
    }
    p
}

/// BlueZ before 5.76 shares a characteristic's sockets between devices
/// and notifies every subscriber (docs/SECURITY.md, S-2).
fn check_bluez() -> Option<(u32, u32)> {
    let text = output("bluetoothctl", &["--version"]).unwrap_or_default();
    let v = parse_bluez(&text);
    match v {
        Some((ma, mi)) if (ma, mi) < (5, 76) => check(
            "BlueZ",
            &format!("{ma}.{mi}"),
            Level::Warn,
            "nearby devices can break sessions (fix: 5.76)",
        ),
        Some((ma, mi)) => check("BlueZ", &format!("{ma}.{mi}"), Level::Ok, ""),
        None => check(
            "BlueZ",
            "unknown",
            Level::Warn,
            "bluetoothctl --version failed",
        ),
    }
    v
}

/// BlueZ before 5.67 opens EATT, which makes phones ask to pair; the
/// service's eatt-off turns it off unless main.conf sets Channels
/// (docs/linux.md, "Bookworm").
fn check_eatt(bluez: Option<(u32, u32)>) {
    if bluez.is_none_or(|v| v >= (5, 67)) {
        return;
    }
    let channels = parse_channels(&std::fs::read_to_string(MAIN_CONF).unwrap_or_default());
    let ecred = std::fs::read_to_string(ECRED).unwrap_or_default();
    match channels {
        Some(1) => check("EATT", "off (Channels = 1)", Level::Ok, ""),
        Some(n) => check(
            "EATT",
            &format!("on (Channels = {n})"),
            Level::Warn,
            "phones are asked to pair",
        ),
        None if ecred.trim() == "Y" => check(
            "EATT",
            "on",
            Level::Note,
            "the server turns it off when it starts",
        ),
        None => check("EATT", "off (kernel ECRED)", Level::Ok, ""),
    }
}

fn check_bluetooth_service() -> Option<Stop> {
    let running = unit_state("is-active", "bluetooth.service") == "active";
    if unit_state("is-enabled", "bluetooth.service") != "enabled" {
        check("bluetooth.service", "disabled", Level::Fail, BLUETOOTH_ON);
        // D-Bus does not start it either.
        if !running {
            return stop("bluetooth.service is disabled. Next", BLUETOOTH_ON);
        }
    } else if running {
        check("bluetooth.service", "enabled, running", Level::Ok, "");
    } else {
        check(
            "bluetooth.service",
            "enabled, stopped",
            Level::Warn,
            "blessh starts it on demand",
        );
    }
    None
}

const BLUETOOTH_ON: &str = "sudo systemctl enable --now bluetooth";

/// The adapters of the machine, by name.
fn adapters() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/bluetooth")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.contains(':'))
        .collect();
    names.sort();
    names
}

/// An adapter's Bluetooth address, from bluetoothd (as `s
/// "AA:BB:CC:DD:EE:FF"`); sysfs has none.
fn adapter_address(name: &str) -> Option<String> {
    output(
        "timeout",
        &[
            "3",
            "busctl",
            "--system",
            "get-property",
            "org.bluez",
            &format!("/org/bluez/{name}"),
            "org.bluez.Adapter1",
            "Address",
        ],
    )
    .and_then(|v| v.split('"').nth(1).map(str::to_owned))
}

/// Whether a setting names an adapter by its address.
fn is_address(set: &str) -> bool {
    set.split(':').count() == 6 && set.split(':').all(|f| u8::from_str_radix(f, 16).is_ok())
}

/// The adapter the server uses: the one set, by name or by address (as it
/// is written when no adapter has that address), else hci0, else the first
/// by name, as the server chooses (`Session::default_adapter` of bluer).
fn adapter_in_use(
    set: Option<&str>,
    names: &[String],
    address: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    match set {
        Some(a) if is_address(a) => names
            .iter()
            .find(|n| address(n).is_some_and(|own| own.eq_ignore_ascii_case(a)))
            .cloned()
            .or(Some(a.to_owned())),
        Some(a) => Some(a.to_owned()),
        None if names.iter().any(|n| n == "hci0") => Some("hci0".into()),
        None => names.first().cloned(),
    }
}

/// A line per adapter, the server's marked "in use"; what keeps the server
/// from using that one. The rfkill state is left alone: a block is often
/// deliberate.
fn check_adapters(names: &[String], in_use: Option<&str>) -> Option<Stop> {
    let mut stopped = None;
    for hci in names {
        let used = in_use == Some(hci.as_str());
        let state = |s: &str| {
            if used {
                format!("{s}, in use")
            } else {
                s.to_owned()
            }
        };
        let dir = Path::new("/sys/class/bluetooth").join(hci);
        let what = format!("Adapter {hci}");
        let rfkill = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("rfkill"))
            });
        let flag = |name: &str| {
            rfkill
                .as_ref()
                .and_then(|r| std::fs::read_to_string(r.join(name)).ok())
                .is_some_and(|v| v.trim() == "1")
        };
        // What the server cannot use fails only for its own adapter.
        let bad = if used { Level::Fail } else { Level::Note };
        if flag("hard") {
            check(
                &what,
                &state("blocked (hardware)"),
                bad,
                "hardware switch or firmware",
            );
            if used {
                stopped = stop(
                    "Bluetooth is blocked by a hardware switch or the firmware. \
                     Turn it on there, then",
                    STATUS,
                );
            }
            continue;
        }
        if flag("soft") {
            check(&what, &state("blocked (rfkill)"), bad, UNBLOCK);
            if used {
                stopped = stop("Bluetooth is blocked. Next", UNBLOCK);
            }
            continue;
        }
        let path = format!("/org/bluez/{hci}");
        let powered = output(
            "timeout",
            &[
                "3",
                "busctl",
                "--system",
                "get-property",
                "org.bluez",
                &path,
                "org.bluez.Adapter1",
                "Powered",
            ],
        )
        .unwrap_or_default();
        match powered.as_str() {
            "b true" => check(&what, &state("on"), Level::Ok, ""),
            "b false" => {
                let level = if used { Level::Warn } else { Level::Note };
                check(&what, &state("off"), level, ADAPTER_OFF);
                if used {
                    stopped = stop("Bluetooth is off. Next", "bluetoothctl power on");
                }
            }
            _ => check(&what, &state("present"), Level::Ok, ""),
        }
    }
    match in_use {
        None => {
            check("Adapter", "none found", Level::Warn, "blessh waits for one");
            stop("no Bluetooth adapter found. Connect one, then", STATUS)
        }
        Some(a) if !names.iter().any(|n| n == a) => {
            let what = format!("Adapter {a}");
            check(&what, "not found", Level::Fail, ADAPTER_MISSING);
            stop(
                format!("the adapter set for it, {a}, is not there. Connect it or change {DEFAULTS}, then"),
                RESTART,
            )
        }
        Some(_) => stopped,
    }
}

/// Lifts a block of Bluetooth that is not the hardware's.
const UNBLOCK: &str = "sudo rfkill unblock bluetooth";

/// What to do about an adapter that is off and not blocked. Status does
/// not know why it is off: switched off, or taken down by the kernel
/// after its controller failed, where switching it on fails.
const ADAPTER_OFF: &str = "bluetoothctl power on; if it fails: reboot";
/// For the adapter the settings name when the machine does not have it.
const ADAPTER_MISSING: &str = "set for the server, which waits for it";
/// What to do when the controller is silent, and where it is explained.
const CONTROLLER_SILENT: &str = "reboot (docs/linux.md, the controller)";
/// How long the controller has to answer; it answers in milliseconds.
const CONTROLLER_TIMEOUT: Duration = Duration::from_secs(2);

/// Asks the controller of the server's adapter for its version: the one
/// check here that reaches the controller itself. The kernel and
/// bluetoothd go on reporting an adapter as on after its controller has
/// stopped answering.
fn check_controller(adapter: &str) -> Option<Stop> {
    let index = blessh_ble::hci::index(adapter)?;
    match blessh_ble::hci::read_local_version(index, CONTROLLER_TIMEOUT) {
        Ok(v) => check(
            "Controller",
            &match v.bluetooth() {
                Some(b) => format!("answers, Bluetooth {b}"),
                None => format!("answers, HCI version {}", v.hci_version),
            },
            Level::Ok,
            "",
        ),
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
            check(
                "Controller",
                "does not answer",
                Level::Fail,
                CONTROLLER_SILENT,
            );
            return stop(
                "the Bluetooth controller does not answer. Next",
                "sudo reboot",
            );
        }
        Err(e) => check(
            "Controller",
            "not checked",
            Level::Note,
            &match e.raw_os_error() {
                Some(n) => format!("cannot ask it (os error {n})"),
                None => "cannot ask it".into(),
            },
        ),
    }
    None
}

/// A system that starts with its radios blocked (Raspberry Pi OS) keeps
/// Bluetooth usable only through a state saved per device path; a kernel
/// upgrade can lose it (docs/linux.md, "Bluetooth blocked at start").
/// Returns whether status is to say where that is explained.
fn check_radios_at_boot(unblocks: bool) -> bool {
    let blocked = std::fs::read_to_string("/sys/module/rfkill/parameters/default_state")
        .is_ok_and(|v| v.trim() == "0");
    if !blocked {
        return false;
    }
    if unblocks {
        check("Radios at boot", "blocked, blessh unblocks", Level::Ok, "");
    } else {
        check(
            "Radios at boot",
            "blocked by default",
            Level::Note,
            RADIOS_AT_BOOT,
        );
    }
    !unblocks
}

/// What the block at boot means for a machine whose Bluetooth works now.
const RADIOS_AT_BOOT: &str = "an unblock is kept; a new kernel can undo it";

/// What status says when the BLE configuration includes no file that
/// exists (sshd_include.rs).
const NO_SYSTEM_CONFIG: &str = "sessions are refused (docs/linux.md)";

/// What sshd says when it finds no host key to use.
const NO_HOST_KEYS: &str = "no hostkeys available";

/// sshd's view of the BLE configuration: what keeps sessions from using
/// it, and its dump for the login policy. Asking sshd needs root (it reads
/// the host keys).
fn check_sshd() -> (Option<Stop>, Option<String>) {
    if !Path::new(SSHD).exists() {
        check(
            "sshd",
            "not installed",
            Level::Fail,
            "install OpenSSH's server",
        );
        let what = "OpenSSH's server is not installed. Install it, then";
        return (stop(what, STATUS), None);
    }
    if crate::sshd_include::unmatched(SSHD_CONFIG).is_some() {
        check(
            "sshd configuration",
            "system's file not found",
            Level::Fail,
            NO_SYSTEM_CONFIG,
        );
        let what = format!("no Include in {SSHD_CONFIG} matches a file. Correct it, then");
        return (stop(what, STATUS), None);
    }
    if !is_root() {
        check(
            "sshd configuration",
            "not checked",
            Level::Note,
            "needs root: sudo blessh server status",
        );
        return (None, None);
    }
    // sshd -t wants its privilege separation directory, which only
    // ssh.service or a session creates.
    if !Path::new("/run/sshd").exists() {
        let _ = std::fs::create_dir("/run/sshd");
    }
    let test = Command::new(SSHD)
        .args(["-t", "-f", SSHD_CONFIG])
        .stdout(Stdio::null())
        .output();
    let ok = test.as_ref().is_ok_and(|t| t.status.success());
    if test.is_ok_and(|t| String::from_utf8_lossy(&t.stderr).contains(NO_HOST_KEYS)) {
        // A system where the network SSH server never started.
        check("sshd host keys", "none", Level::Fail, "sudo ssh-keygen -A");
        let what = "this machine has no SSH host keys. Next";
        return (stop(what, "sudo ssh-keygen -A"), None);
    }
    if !ok {
        check("sshd configuration", "rejected", Level::Fail, SSHD_TEST);
        let what = "sshd rejects its configuration. This says why";
        return (stop(what, SSHD_TEST), None);
    }
    check("sshd configuration", "valid", Level::Ok, "");
    (None, output(SSHD, &["-T", "-f", SSHD_CONFIG]))
}

/// What to do about a server that is on and does not run; "Logs" is a line
/// below the table.
const SERVER_STOPPED: &str = "sudo systemctl start blessh-server; see Logs";

/// The server's units: what keeps them from running, first when they are
/// not to run now at all, whatever else is wrong, then when they fail to.
fn check_units(adapter_ok: bool) -> (Option<Stop>, Option<Stop>) {
    let enabled = unit_state("is-enabled", "blessh-server.service");
    let state = unit_state("is-active", "blessh-server.service");
    let active = state == "active";
    let sockets = unit_state("is-active", "blessh-session.socket") == "active";
    match (enabled.as_str(), active) {
        ("enabled", true) if !adapter_ok => check(
            "Server",
            "running, waiting",
            Level::Warn,
            "starts serving once the adapter is on",
        ),
        ("enabled", true) => check("Server", "running", Level::Ok, ""),
        ("enabled", false) => check("Server", "not running", Level::Fail, SERVER_STOPPED),
        (_, true) => check(
            "Server",
            "running, not at boot",
            Level::Note,
            "blessh server enable",
        ),
        _ => check("Server", "off", Level::Note, "blessh server enable"),
    }
    if active && !sockets {
        check(
            "Sessions",
            "socket not listening",
            Level::Fail,
            "journalctl -u blessh-session.socket",
        );
    }
    let booted = Path::new("/run/systemd/system").exists();
    (
        not_on(enabled == "enabled", active, booted),
        not_running(&state, sockets),
    )
}

fn not_on(enabled: bool, active: bool, booted: bool) -> Option<Stop> {
    if active {
        None
    } else if !enabled {
        stop("the server is off. To turn it on", "blessh server enable")
    } else if !booted {
        let what = "systemd is not running here. The server starts at the next boot; then";
        stop(what, STATUS)
    } else {
        None
    }
}

fn not_running(state: &str, sockets: bool) -> Option<Stop> {
    match state {
        "active" if sockets => None,
        "active" => stop(
            "the socket for its sessions is not listening. Next",
            "sudo systemctl restart blessh-session.socket",
        ),
        "inactive" => stop(
            "the server is not running. Next",
            "sudo systemctl start blessh-server",
        ),
        _ => stop(
            "the server did not start. Its log says why",
            "sudo journalctl -u blessh-server -n 20",
        ),
    }
}

/// How a value came to be, for the facts of status.
fn source(from: Source) -> String {
    match from {
        Source::Default => "default".into(),
        Source::Flag(f) => format!("{f} in {}", crate::settings::ARGS),
        Source::Var(v) => v.into(),
    }
}

/// The settings that apply, in a line: the value of each, and where it
/// comes from when that is not the default.
fn settings_line(e: &Effective) -> String {
    let with = |text: String, from: Source| match from {
        Source::Default => text,
        from => format!("{text} ({})", source(from)),
    };
    [
        with(
            format!(
                "{} session{}",
                e.max_sessions,
                if e.max_sessions == 1 { "" } else { "s" }
            ),
            e.max_sessions_from,
        ),
        with(
            format!("L2CAP {}", if e.l2cap { "on" } else { "off" }),
            e.l2cap_from,
        ),
        with(
            (if e.discoverable {
                "discoverable"
            } else {
                "not discoverable"
            })
            .to_owned(),
            e.discoverable_from,
        ),
    ]
    .into_iter()
    .chain(
        e.unblock
            .then(|| format!("unblocks Bluetooth at start ({})", crate::settings::UNBLOCK)),
    )
    .collect::<Vec<_>>()
    .join(", ")
}

/// Whether the settings file was changed after the server started: the
/// server reads it only then.
fn changed_since_start() -> bool {
    let pid = output(
        "systemctl",
        &["show", "blessh-server.service", "-p", "MainPID", "--value"],
    )
    .unwrap_or_default();
    let pid = pid.trim();
    if pid.is_empty() || pid == "0" {
        return false;
    }
    let time = |path: &str| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    match (time(DEFAULTS), time(&format!("/proc/{pid}"))) {
        (Some(file), Some(started)) => file > started,
        _ => false,
    }
}

/// The line of the checks about the settings file, when it has something
/// to say.
fn check_settings(settings: &Result<Effective, String>) {
    match settings {
        Err(e) => check("Settings", "not valid", Level::Fail, e),
        Ok(e) if !e.unknown.is_empty() => check(
            "Settings",
            "unknown name",
            Level::Note,
            &format!("{} in {DEFAULTS} is not a setting", e.unknown.join(", ")),
        ),
        Ok(_) if changed_since_start() => check(
            "Settings",
            "changed since the start",
            Level::Note,
            "sudo systemctl restart blessh-server",
        ),
        Ok(_) => {}
    }
}

fn status() -> i32 {
    let settings = crate::linux::effective(&std::fs::read_to_string(DEFAULTS).unwrap_or_default());
    let bluez = check_bluez();
    check_eatt(bluez);
    let service = check_bluetooth_service();
    let names = adapters();
    let in_use = adapter_in_use(
        settings.as_ref().ok().and_then(|e| e.adapter.as_deref()),
        &names,
        adapter_address,
    );
    let adapter = check_adapters(&names, in_use.as_deref());
    let radios = check_radios_at_boot(settings.as_ref().is_ok_and(|e| e.unblock));
    let (sshd, dump) = check_sshd();
    let (off, down) = check_units(adapter.is_none());
    let controller = match (&adapter, &in_use) {
        (None, Some(a)) => check_controller(a),
        _ => None,
    };
    check_settings(&settings);
    if settings.as_ref().is_ok_and(|e| e.discoverable) {
        check("Visible", "also in device lists", Level::Ok, "");
    } else {
        check("Visible", "to blessh clients only", Level::Ok, "");
    }
    println!();
    let (name, name_from) = match &settings {
        Ok(e) => (e.name.as_deref(), e.name_from),
        Err(_) => (None, Source::Default),
    };
    let name = crate::linux::server_name(name);
    match &name {
        Ok(n) if name_from == Source::Default => info(
            "Name",
            &format!(
                "{n} (the static host name; {} in {DEFAULTS} sets another)",
                crate::settings::NAME
            ),
        ),
        Ok(n) => info("Name", &format!("{n} ({})", source(name_from))),
        Err(e) => info("Name", e),
    }
    if let Some(a) = &in_use {
        let address = adapter_address(a).unwrap_or_default();
        let from = match &settings {
            Ok(e) => source(e.adapter_from),
            Err(_) => source(Source::Default),
        };
        let name = if address.is_empty() {
            a.clone()
        } else {
            format!("{a} {address}")
        };
        info("Adapter", &format!("{name} ({from})"));
    }
    if let Ok(e) = &settings {
        info("Settings", &settings_line(e));
    }
    if let Some(fp) = crate::report::fingerprint(HOST_KEY) {
        info("Host key", &format!("{fp} (same as network SSH)"));
    }
    if let Some(d) = &dump {
        info("Policy", &policy(d));
    }
    info("Override", SSHD_CONFIG);
    info(
        "Options",
        &format!("{DEFAULTS}, then sudo systemctl restart blessh-server"),
    );
    info("Logs", "journalctl -u blessh-server -u 'blessh-session@*'");
    if radios {
        info("Radios", RADIOS_DOC);
    }
    // A server that started before the file was changed runs on.
    let invalid = if settings.is_err() && !changed_since_start() {
        let what = format!("a setting is not valid (above). Correct {DEFAULTS}, then");
        stop(what, RESTART)
    } else {
        None
    };
    let stopped = off
        .or(service)
        .or(adapter)
        .or(invalid)
        .or(sshd)
        .or(down)
        .or(controller);
    let user = ["SUDO_USER", "USER"].iter().find_map(|v| {
        std::env::var(v)
            .ok()
            .filter(|u| !u.is_empty() && u != "root")
    });
    println!();
    println!(
        "{}",
        last_lines(
            stopped.as_ref(),
            name.as_deref().unwrap_or("<name>"),
            user.as_deref().unwrap_or("<user>")
        )
    );
    exit_status(stopped.as_ref())
}

/// The last lines of `status`, and so of `enable` and of the installer
/// script: how to connect, or why nobody can and what is next.
fn last_lines(stopped: Option<&Stop>, name: &str, user: &str) -> String {
    match stopped {
        None => format!(
            "Serving as {name}. From another computer in range that has blessh:\n  \
             blessh {user}@{name}"
        ),
        Some(s) => format!("Not serving: {}:\n  {}", s.what, s.command),
    }
}

/// What `status` ends with: 0 when a client can connect, 3 when the
/// server is not serving, whatever the reason.
fn exit_status(stopped: Option<&Stop>) -> i32 {
    if stopped.is_none() {
        0
    } else {
        3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bluez_versions() {
        assert_eq!(parse_bluez("bluetoothctl: 5.82"), Some((5, 82)));
        assert_eq!(parse_bluez("bluetoothctl: 5.66"), Some((5, 66)));
        assert_eq!(parse_bluez("5.72-0ubuntu5"), Some((5, 72)));
        assert_eq!(parse_bluez(""), None);
        assert!((5, 66) < (5, 67) && (5, 100) > (5, 76));
    }

    #[test]
    fn channels() {
        assert_eq!(parse_channels("[GATT]\n#Channels = 3\n"), None);
        assert_eq!(parse_channels("[GATT]\nChannels = 1\n"), Some(1));
        assert_eq!(
            parse_channels("[GATT]\n  Channels=3\nChannels = 2"),
            Some(2)
        );
    }

    #[test]
    fn radios_line_fits() {
        assert!(format!("  {:<9} {RADIOS_DOC}", "Radios").len() <= 100);
    }

    #[test]
    fn the_adapter_the_server_uses() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let address = |name: &str| (name == "hci1").then(|| "B0:82:E2:21:12:AE".to_owned());
        assert_eq!(
            adapter_in_use(None, &n(&["hci0", "hci1"]), address).as_deref(),
            Some("hci0")
        );
        assert_eq!(
            adapter_in_use(None, &n(&["hci1", "hci2"]), address).as_deref(),
            Some("hci1")
        );
        assert_eq!(adapter_in_use(None, &n(&[]), address), None);
        // The one set is the one in use, there or not.
        assert_eq!(
            adapter_in_use(Some("hci3"), &n(&["hci0"]), address).as_deref(),
            Some("hci3")
        );
        // By address: the adapter that has it, whatever its name.
        assert_eq!(
            adapter_in_use(Some("b0:82:e2:21:12:ae"), &n(&["hci0", "hci1"]), address).as_deref(),
            Some("hci1")
        );
        assert_eq!(
            adapter_in_use(Some("B0:82:E2:21:12:67"), &n(&["hci0", "hci1"]), address).as_deref(),
            Some("B0:82:E2:21:12:67")
        );
        assert!(!is_address("hci1") && !is_address("B0:82:E2:21:12"));
    }

    #[test]
    fn settings_in_a_line() {
        let e = crate::linux::effective("").unwrap();
        assert_eq!(settings_line(&e), "4 sessions, L2CAP on, not discoverable");
        let e = crate::linux::effective(
            "BLESSH_MAX_SESSIONS=1\nBLESSH_ARGS=\"--no-l2cap\"\nBLESSH_DISCOVERABLE=yes\n",
        )
        .unwrap();
        assert_eq!(
            settings_line(&e),
            "1 session (BLESSH_MAX_SESSIONS), L2CAP off (--no-l2cap in BLESSH_ARGS), \
             discoverable (BLESSH_DISCOVERABLE)"
        );
        let e = crate::linux::effective("BLESSH_UNBLOCK_BLUETOOTH_ON_START=yes\n").unwrap();
        assert_eq!(
            settings_line(&e),
            "4 sessions, L2CAP on, not discoverable, \
             unblocks Bluetooth at start (BLESSH_UNBLOCK_BLUETOOTH_ON_START)"
        );
    }

    #[test]
    fn status_ends_with_3_unless_a_client_can_connect() {
        assert_eq!(exit_status(None), 0);
        assert_eq!(exit_status(stop("no", STATUS).as_ref()), 3);
    }

    #[test]
    fn the_last_lines_say_how_things_stand() {
        assert_eq!(
            last_lines(None, "my-pi", "alice"),
            "Serving as my-pi. From another computer in range that has blessh:\n  blessh alice@my-pi"
        );
        assert_eq!(
            last_lines(
                stop("Bluetooth is blocked. Next", UNBLOCK).as_ref(),
                "my-pi",
                "alice"
            ),
            "Not serving: Bluetooth is blocked. Next:\n  sudo rfkill unblock bluetooth"
        );
    }

    #[test]
    fn units_that_do_not_run() {
        let command = |s: Option<Stop>| s.map(|s| s.command);
        assert_eq!(not_on(true, true, true), None);
        assert_eq!(not_on(false, true, true), None);
        assert_eq!(not_on(true, false, true), None);
        assert_eq!(
            command(not_on(false, false, true)),
            Some("blessh server enable")
        );
        assert_eq!(command(not_on(true, false, false)), Some(STATUS));
        assert_eq!(not_running("active", true), None);
        assert!(not_running("active", false).is_some());
        assert_eq!(
            command(not_running("inactive", true)),
            Some("sudo systemctl start blessh-server")
        );
        // In a loop of failed starts.
        assert_eq!(
            command(not_running("activating", true)),
            Some("sudo journalctl -u blessh-server -n 20")
        );
    }

    #[test]
    fn hints_leave_room_in_a_line_of_100_columns() {
        // A check line gives its hint 45 columns.
        for hint in [
            ADAPTER_OFF,
            ADAPTER_MISSING,
            CONTROLLER_SILENT,
            RADIOS_AT_BOOT,
            NO_SYSTEM_CONFIG,
            SERVER_STOPPED,
            "cannot ask it (os error 97)",
        ] {
            assert!(hint.len() <= 45, "{hint}");
        }
    }

    #[test]
    fn login_policy() {
        let dump = "permitrootlogin without-password\npasswordauthentication no\n\
                    kbdinteractiveauthentication no\nallowusers alice bob\n";
        assert_eq!(
            policy(dump),
            "as network SSH: passwords no, root by key only, AllowUsers alice bob"
        );
        assert_eq!(
            policy("permitrootlogin no\nkbdinteractiveauthentication yes\n"),
            "as network SSH: passwords yes, root no"
        );
        // OpenSSH 10.6 prints the keywords as sshd_config spells them.
        assert_eq!(
            policy(
                "PermitRootLogin prohibit-password\nPasswordAuthentication yes\n\
                 KbdInteractiveAuthentication no\nAllowGroups ssh\n"
            ),
            "as network SSH: passwords yes, root by key only, AllowGroups ssh"
        );
    }
}
