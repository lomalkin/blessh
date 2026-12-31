//! `blesshctl enable|disable|status` on macOS (docs/macos-server.md).
//!
//! The server runs as a Homebrew service (`brew services`, LaunchAgent
//! sh.brew.blessh, homebrew.mxcl.blessh before Homebrew 5) in the user's
//! session. Its sessions go to the
//! launchd job org.blessh.sshd, which `enable` installs once with sudo: the
//! system's sshd on 127.0.0.1 with /etc/blessh/sshd_config, which includes
//! the system configuration. Upgrades of the formula need no sudo, since
//! nothing of blessh runs as root.
//!
//! The commands are idempotent: what is already in place is left alone,
//! and sudo is asked for only when a root-owned file has to change.

use std::{
    io,
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use blessh_ble::corebluetooth::{self, Permission};

use crate::{
    macos::{server_name, valid, NAME_FILE, SSHD_PORT},
    macos_service::{self, LABELS},
};

pub(crate) const DAEMON_PLIST: &str = "/Library/LaunchDaemons/org.blessh.sshd.plist";
const DAEMON_LABEL: &str = "org.blessh.sshd";
const SSHD_CONFIG: &str = "/etc/blessh/sshd_config";
const HOST_KEY: &str = "/etc/ssh/ssh_host_ed25519_key.pub";
const PLIST_TEMPLATE: &str = include_str!("../../../packaging/macos/org.blessh.sshd.plist");
const SSHD_CONFIG_TEXT: &str = include_str!("../../../packaging/macos/sshd_config");
const FORMULA: &str = "blessh";
/// How long macOS may take to say whether Bluetooth is on.
const BLUETOOTH_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the Bluetooth permission prompt may wait for an answer.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

pub fn main(cmd: &str, argv: Vec<String>) -> i32 {
    crate::no_options(cmd, argv);
    // SAFETY: no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!(
            "blesshctl {cmd}: run it without sudo, as the user whose session serves \
             Bluetooth; it asks for sudo itself when it has to"
        );
        return 2;
    }
    let result = match cmd {
        "enable" => enable(),
        "disable" => disable(),
        _ => return status(),
    };
    match result {
        // After disable the server is meant to be stopped: success, even
        // though status reports it as not running.
        Ok(()) if cmd == "disable" => {
            status();
            0
        }
        Ok(()) => status(),
        Err(e) => {
            eprintln!("blesshctl {cmd}: {e}");
            1
        }
    }
}

fn enable() -> Result<(), String> {
    let brew = brew().ok_or(
        "Homebrew not found; the server is set up through it: \
         brew install lomalkin/tap/blessh",
    )?;
    if !run_quiet(Command::new(&brew).args(["list", "--versions", FORMULA])) {
        return Err(format!(
            "blessh is not installed with Homebrew; the server is set up through it: \
             {} install lomalkin/tap/blessh",
            brew.display()
        ));
    }
    if !logged_in() {
        return Err(
            "this user is not logged in on the Mac; log in on its screen first: macOS \
             gives Bluetooth to logged-in users only"
                .into(),
        );
    }
    check_bluetooth()?;

    let installed = std::fs::read_to_string(DAEMON_PLIST).ok();
    let up_to_date = installed.as_deref().is_some_and(is_this_versions)
        && daemon_loaded()
        && Path::new(SSHD_CONFIG).exists()
        && Path::new(HOST_KEY).exists();
    if !up_to_date {
        if installed.is_none() && port_taken() {
            return Err(format!(
                "127.0.0.1 port {SSHD_PORT} is used by another program; the sshd job needs it"
            ));
        }
        install_daemon(&daemon_plist())?;
    }

    // Homebrew leaves the file of a service that runs as it is.
    for label in LABELS {
        match macos_service::renew(&macos_service::agents(), label) {
            Ok(None) => {}
            Ok(Some(f)) => println!("Brought {} up to date.", f.display()),
            Err(e) => println!("Note: the service's file was left as it is: {e}"),
        }
    }
    // On a running service `brew services start` only advises a restart,
    // which cuts off whoever types it over Bluetooth.
    if let Some(Some(_)) = service_pid() {
        return Ok(());
    }
    println!("Starting the server with Homebrew:");
    if !Command::new(&brew)
        .args(["services", "start", FORMULA])
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err(format!(
            "{} services start {FORMULA} failed",
            brew.display()
        ));
    }
    Ok(())
}

fn disable() -> Result<(), String> {
    if let Some(brew) = brew() {
        if service_loaded() {
            println!("Stopping the server with Homebrew:");
            let _ = Command::new(&brew)
                .args(["services", "stop", FORMULA])
                .status();
        }
    }
    if Path::new(DAEMON_PLIST).exists() {
        println!("Removing the sshd job {DAEMON_LABEL} (sudo):");
        sudo_script(&format!(
            "launchctl bootout system/{DAEMON_LABEL} 2>/dev/null || true\n\
             rm -f {DAEMON_PLIST}\n"
        ))?;
    }
    println!("/etc/blessh (sshd_config, name) was kept; remove it with: sudo rm -r /etc/blessh");
    Ok(())
}

fn status() -> i32 {
    use crate::report::{check, info, Level};
    let running = service_pid();
    let mut bluetooth = false;
    if logged_in() {
        let (line, usable) = bluetooth_check(
            corebluetooth::permission(),
            || corebluetooth::is_on(BLUETOOTH_TIMEOUT),
            running.is_some(),
        );
        println!("{line}");
        bluetooth = usable;
        match running {
            Some(Some(pid)) => check("Server", &format!("running (pid {pid})"), Level::Ok, ""),
            Some(None) => check(
                "Server",
                "started, not running",
                Level::Fail,
                &format!("brew services info {FORMULA}"),
            ),
            None => check("Server", "off", Level::Note, "blesshctl enable"),
        }
    } else {
        for line in logged_out_checks(starts_at_login()) {
            println!("{line}");
        }
    }
    let mut left_alone = None;
    for label in LABELS {
        match macos_service::outdated(&macos_service::agents(), label) {
            Ok(None) => {}
            // The server writes it when it starts.
            Ok(Some(_)) => check(
                "Service file",
                "of another version",
                Level::Note,
                "blesshctl enable brings it up to date",
            ),
            Err(e) => {
                check("Service file", "left as it is", Level::Note, "see Service");
                left_alone = Some(e);
            }
        }
        let line = macos_service::line(&macos_service::agents(), label);
        if let Some(o) = macos_service::dropped(&line, valid) {
            check(
                "Service options",
                "none used",
                Level::Note,
                &format!("not valid: {o}"),
            );
        }
    }
    let sshd = Path::new(DAEMON_PLIST).exists() && daemon_loaded();
    println!(
        "{}",
        sshd_job_check(
            sshd,
            sshd_job_is_old(),
            running.is_some() || starts_at_login()
        )
    );
    check(
        "Visible",
        "also in device lists",
        Level::Note,
        "macOS decides (docs/macos-server.md)",
    );
    println!();
    match server_name(None, Path::new(NAME_FILE)) {
        Ok(n) => info("Name", &format!("{n} (another one: put it in {NAME_FILE})")),
        Err(e) => info("Name", &e),
    }
    if let Some(fp) = crate::report::fingerprint(HOST_KEY) {
        info("Host key", &format!("{fp} (same as Remote Login)"));
    }
    if let Some(why) = &left_alone {
        info("Service", why);
    }
    info("Override", SSHD_CONFIG);
    if let Some(prefix) = brew().and_then(|b| b.parent()?.parent().map(Path::to_path_buf)) {
        info(
            "Logs",
            &prefix.join("var/log/blessh.log").display().to_string(),
        );
    }
    if bluetooth && matches!(running, Some(Some(_))) && sshd {
        0
    } else {
        3
    }
}

/// The Homebrew executable: next to this program when it was installed
/// by Homebrew, else in the standard prefixes or on PATH.
fn brew() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|e| std::fs::canonicalize(e).ok())
        .and_then(|e| {
            e.ancestors()
                .find(|a| a.file_name().is_some_and(|n| n == "Cellar"))
                .and_then(Path::parent)
                .map(|p| p.join("bin/brew"))
        });
    let path = std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("brew"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    beside
        .into_iter()
        .chain([
            PathBuf::from("/opt/homebrew/bin/brew"),
            PathBuf::from("/usr/local/bin/brew"),
        ])
        .chain(path)
        .find(|p| p.is_file())
}

/// Makes sure blessh may use Bluetooth, asking now if macOS has not
/// decided: the service could not answer the prompt in the background.
fn check_bluetooth() -> Result<(), String> {
    match corebluetooth::permission() {
        // Homebrew's words for a server that ends at once say nothing.
        Permission::Allowed => match corebluetooth::is_on(BLUETOOTH_TIMEOUT) {
            Ok(true) => Ok(()),
            Ok(false) => Err(
                "Bluetooth is off: switch it on in System Settings, Bluetooth, \
                              then run this again"
                    .into(),
            ),
            Err(e) => Err(e.to_string()),
        },
        Permission::Denied => Err(
            "blessh may not use Bluetooth: allow it in System Settings, Privacy & Security, \
             Bluetooth, then run this again"
                .into(),
        ),
        Permission::Undecided => {
            println!("macOS asks whether blessh may use Bluetooth; answer on the Mac's screen.");
            corebluetooth::ask_permission(PROMPT_TIMEOUT).map_err(|e| e.to_string())?;
            match corebluetooth::permission() {
                Permission::Allowed => Ok(()),
                _ => Err("blessh was not allowed to use Bluetooth".into()),
            }
        }
    }
}

/// Whether this user is logged in on the Mac: macOS gives Bluetooth to
/// logged-in users only, and the server is a service of that session.
/// Without it the permission reads as denied and the service as not
/// loaded, whatever their real state.
fn logged_in() -> bool {
    run_quiet(Command::new("launchctl").args(["print", &format!("gui/{}", uid())]))
}

/// Whether the Homebrew service is set up to start at the user's login.
fn starts_at_login() -> bool {
    LABELS.iter().any(|label| {
        macos_service::agents()
            .join(format!("{label}.plist"))
            .exists()
    })
}

/// The line of Bluetooth, and whether a server can use it. Without it a
/// server that is `started` ends and is started again, over and over, and can
/// look as if it ran.
fn bluetooth_check(
    permission: Permission,
    is_on: impl FnOnce() -> io::Result<bool>,
    started: bool,
) -> (String, bool) {
    use crate::report::{check_line, Level};
    let line = |state: &str, level, hint: &str| check_line("Bluetooth", state, level, hint);
    match permission {
        Permission::Allowed => match is_on() {
            Ok(true) => (line("on, allowed", Level::Ok, ""), true),
            Ok(false) => (
                line("off", Level::Fail, "System Settings, Bluetooth"),
                false,
            ),
            Err(e) => (line("not usable", Level::Fail, &e.to_string()), false),
        },
        Permission::Undecided => {
            let level = if started { Level::Fail } else { Level::Note };
            (
                line("not decided yet", level, "blesshctl enable asks"),
                false,
            )
        }
        Permission::Denied => (
            line(
                "denied",
                Level::Fail,
                "System Settings, Privacy & Security, Bluetooth",
            ),
            false,
        ),
    }
}

/// The line of the sshd job. Without the job a server that is set up runs
/// and refuses every session, so there it is a failure.
fn sshd_job_check(installed: bool, old: bool, server_set_up: bool) -> String {
    use crate::report::{check_line, Level};
    if installed && old {
        check_line(
            "sshd job",
            "of another version",
            Level::Note,
            "works; blesshctl enable brings it up to date",
        )
    } else if installed {
        let state = format!("127.0.0.1 port {SSHD_PORT}");
        check_line("sshd job", &state, Level::Ok, "")
    } else if server_set_up {
        check_line(
            "sshd job",
            "not installed",
            Level::Fail,
            "sessions are refused; blesshctl enable",
        )
    } else {
        check_line("sshd job", "not installed", Level::Note, "blesshctl enable")
    }
}

/// The Bluetooth and Server lines of status while the user is logged out.
fn logged_out_checks(starts_at_login: bool) -> [String; 2] {
    use crate::report::{check_line, Level};
    [
        check_line(
            "Bluetooth",
            "no login session",
            Level::Note,
            "macOS gives it to logged-in users only",
        ),
        if starts_at_login {
            check_line(
                "Server",
                "stopped",
                Level::Fail,
                "nobody is logged in; it starts at this user's login",
            )
        } else {
            check_line(
                "Server",
                "off",
                Level::Note,
                "log in on the Mac, then blesshctl enable",
            )
        },
    ]
}

fn run_quiet(c: &mut Command) -> bool {
    c.stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The sshd job's file as this version installs it.
fn daemon_plist() -> String {
    PLIST_TEMPLATE.replace("@PORT@", &SSHD_PORT.to_string())
}

fn is_this_versions(plist: &str) -> bool {
    without_comment(plist) == without_comment(&daemon_plist())
}

/// Whether the installed sshd job is that of another version. An upgrade
/// leaves it: Homebrew does not run as root.
pub(crate) fn sshd_job_is_old() -> bool {
    std::fs::read_to_string(DAEMON_PLIST).is_ok_and(|p| !is_this_versions(&p))
}

fn daemon_loaded() -> bool {
    run_quiet(Command::new("launchctl").args(["print", &format!("system/{DAEMON_LABEL}")]))
}

fn uid() -> u32 {
    // SAFETY: no preconditions.
    unsafe { libc::getuid() }
}

fn service_loaded() -> bool {
    service_pid().is_some()
}

/// The Homebrew service: None when not loaded, Some(pid) when loaded.
fn service_pid() -> Option<Option<u32>> {
    LABELS.iter().find_map(|label| {
        let out = Command::new("launchctl")
            .args(["print", &format!("gui/{}/{label}", uid())])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        Some(
            text.lines()
                .find_map(|l| l.trim().strip_prefix("pid = "))
                .and_then(|p| p.trim().parse().ok()),
        )
    })
}

/// The sshd job's file without its comment, which does not make it another
/// job: replacing the file takes sudo.
fn without_comment(plist: &str) -> String {
    match (plist.find("<!--"), plist.find("-->")) {
        (Some(from), Some(to)) if from < to => [&plist[..from], &plist[to..]].concat(),
        _ => plist.to_owned(),
    }
}

fn port_taken() -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, SSHD_PORT));
    TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok()
}

fn install_daemon(plist: &str) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("blessh-enable-{}", std::process::id()));
    let write = |dir: &Path| -> io::Result<()> {
        // Root installs what is in it: a directory of our own, not one that
        // somebody made before.
        std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        std::fs::write(dir.join("plist"), plist)?;
        std::fs::write(dir.join("sshd_config"), SSHD_CONFIG_TEXT)
    };
    write(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let d = dir.display();
    println!(
        "Installing the sshd job {DAEMON_LABEL}: the system's sshd on 127.0.0.1 port \
         {SSHD_PORT} with {SSHD_CONFIG}, which includes /etc/ssh/sshd_config (sudo, once):"
    );
    // bootout returns before the job is gone; bootstrap fails until it is.
    let script = format!(
        "set -e\n\
         install -d -m 0755 /etc/blessh\n\
         [ -e {SSHD_CONFIG} ] || install -m 0644 {d}/sshd_config {SSHD_CONFIG}\n\
         ssh-keygen -A > /dev/null\n\
         install -o root -g wheel -m 0644 {d}/plist {DAEMON_PLIST}\n\
         launchctl bootout system/{DAEMON_LABEL} 2>/dev/null || true\n\
         for i in 1 2 3 4 5 6 7 8 9 10; do\n\
             launchctl print system/{DAEMON_LABEL} > /dev/null 2>&1 || break\n\
             sleep 0.5\n\
         done\n\
         launchctl bootstrap system {DAEMON_PLIST}\n"
    );
    let result = sudo_script(&script);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn sudo_script(script: &str) -> Result<(), String> {
    let ok = Command::new("sudo")
        .args(["/bin/sh", "-c", script])
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        Ok(())
    } else {
        Err("the step with sudo failed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_of_a_logged_out_user_names_the_login() {
        let [bluetooth, server] = logged_out_checks(true);
        assert!(bluetooth.contains("no login session"));
        assert!(!bluetooth.contains("FAIL"));
        assert!(server.contains("stopped") && server.contains("FAIL"));
        let [_, server] = logged_out_checks(false);
        assert!(server.contains("off") && server.contains("NOTE"));
    }

    #[test]
    fn a_server_needs_bluetooth_on_and_allowed() {
        let never = || -> io::Result<bool> { panic!("asked without the permission") };
        let (line, usable) = bluetooth_check(Permission::Allowed, || Ok(true), true);
        assert!(line.contains("OK") && usable);
        let (line, usable) = bluetooth_check(Permission::Allowed, || Ok(false), true);
        assert!(line.contains("off") && line.contains("FAIL") && !usable);
        let gone = || Err(io::Error::other("this machine has no Bluetooth LE"));
        let (line, usable) = bluetooth_check(Permission::Allowed, gone, true);
        assert!(line.contains("no Bluetooth LE") && line.contains("FAIL") && !usable);
        let (line, usable) = bluetooth_check(Permission::Denied, never, true);
        assert!(line.contains("denied") && line.contains("FAIL") && !usable);
        for (started, level) in [(true, "FAIL"), (false, "NOTE")] {
            let (line, usable) = bluetooth_check(Permission::Undecided, never, started);
            assert!(line.contains(level) && !usable, "{line}");
        }
    }

    #[test]
    fn another_comment_does_not_make_another_job() {
        let old = PLIST_TEMPLATE.replace("installed by", "of an older version, installed by");
        assert_ne!(old, PLIST_TEMPLATE);
        assert_eq!(without_comment(&old), without_comment(PLIST_TEMPLATE));
        assert_ne!(
            without_comment(&PLIST_TEMPLATE.replace("127.0.0.1", "0.0.0.0")),
            without_comment(PLIST_TEMPLATE)
        );
        assert!(without_comment(PLIST_TEMPLATE).contains("<string>/usr/sbin/sshd</string>"));
    }

    #[test]
    fn a_missing_sshd_job_fails_only_where_the_server_is_set_up() {
        assert!(sshd_job_check(true, false, true).contains("OK"));
        let refusing = sshd_job_check(false, false, true);
        assert!(refusing.contains("FAIL") && refusing.contains("sessions are refused"));
        assert!(sshd_job_check(false, false, false).contains("NOTE"));
    }

    #[test]
    fn a_job_of_another_version_is_noticed() {
        assert!(is_this_versions(&daemon_plist()));
        let old = daemon_plist().replace("<key>Instances</key>", "<key>Other</key>");
        assert!(!is_this_versions(&old));
        let line = sshd_job_check(true, true, true);
        assert!(line.contains("NOTE") && line.contains("blesshctl enable"));
    }
}
