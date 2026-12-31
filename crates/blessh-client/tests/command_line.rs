//! Whether a word on the command line is a server or a command: after
//! `blessh` always a server, after `blessh --ctl` always a command. A fake
//! ssh on PATH prints the arguments it got, so nothing here uses Bluetooth.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

const SSH: &str = r#"#!/bin/sh
[ "$1" != "-G" ] || exit 1
for a in "$@"; do printf 'ARG<%s>\n' "$a"; done
"#;

/// A directory with the fake ssh, for one test.
struct Ssh(PathBuf);

impl Ssh {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("blessh-line-{test}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ssh"), SSH).unwrap();
        fs::set_permissions(dir.join("ssh"), fs::Permissions::from_mode(0o755)).unwrap();
        Self(dir)
    }

    fn blessh(&self, args: &[&str]) -> Output {
        let path = std::env::var("PATH").unwrap_or_default();
        Command::new(env!("CARGO_BIN_EXE_blessh"))
            .args(args)
            .env("PATH", format!("{}:{path}", self.0.display()))
            .env("BLESSH_PROXY_ARGS", "--gatt")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// The arguments ssh gets, one a line.
    fn arguments(&self, args: &[&str]) -> String {
        let out = self.blessh(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
}

impl Drop for Ssh {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_word_after_blessh_is_a_server() {
    let ssh = Ssh::new("server");
    for name in [
        "scan", "proxy", "server", "help", "run", "session", "enable", "disable", "status", "ctl",
    ] {
        for rest in [&[][..], &["status"], &["--help"]] {
            let out = ssh.arguments(&[&[name], rest].concat());
            let end: String = [&[name], rest]
                .concat()
                .iter()
                .map(|a| format!("ARG<{a}>\n"))
                .collect();
            assert!(out.ends_with(&end), "{name} {rest:?}: {out}");
            assert!(out.contains(&format!("ARG<HostKeyAlias=blessh-{name}>")));
            // The proxy is this program by its path, whatever PATH has.
            let proxy = format!(
                "ARG<ProxyCommand='{}' --ctl proxy --gatt '{name}'>",
                env!("CARGO_BIN_EXE_blessh")
            );
            assert!(out.contains(&proxy), "{out}");
        }
    }
}

#[test]
fn a_jump_starts_blessh_for_its_first_host() {
    let ssh = Ssh::new("jump");
    let out = ssh.arguments(&["-J", "alice@b,c", "pi", "ls"]);
    let expected = format!(
        "ARG<-o>\nARG<ProxyCommand='{}' -J 'alice@b' -W '[%h]:%p' -- 'c'>\n\
         ARG<-o>\nARG<Compression=yes>\nARG<-o>\nARG<ControlPath=none>\nARG<pi>\nARG<ls>\n",
        env!("CARGO_BIN_EXE_blessh")
    );
    assert_eq!(out, expected);
    // The first host is a server like any other, and `-W` is ssh's.
    let out = ssh.arguments(&["-W", "[pi]:22", "--", "alice@b"]);
    assert!(out.starts_with("ARG<-W>\nARG<[pi]:22>\n"), "{out}");
    assert!(out.contains("--ctl proxy --gatt 'b'>"), "{out}");
    assert!(out.ends_with("ARG<-->\nARG<alice@b>\n"), "{out}");
    // Neither the list nor ssh is started for these.
    for (args, says) in [
        (&["-J", "b"][..], "no destination given"),
        (&["-J", "b,", "pi"], "invalid jump host"),
        (
            &["-o", "ProxyCommand=nc %h %p", "pi"],
            "ProxyCommand cannot",
        ),
        (&["-o", "ProxyCommand=nc %h %p"], "ProxyCommand cannot"),
    ] {
        let out = ssh.blessh(args);
        assert_eq!(out.status.code(), Some(255), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains(says), "{args:?}: {error}");
    }
}

#[test]
fn ctl_counts_only_as_the_first_argument() {
    let ssh = Ssh::new("first");
    let out = ssh.arguments(&["-v", "--ctl", "status"]);
    assert!(
        out.contains("ARG<--ctl>\n") && out.ends_with("ARG<status>\n"),
        "{out}"
    );
    let out = ssh.arguments(&["my-pi", "--ctl", "status"]);
    assert!(
        out.ends_with("ARG<my-pi>\nARG<--ctl>\nARG<status>\n"),
        "{out}"
    );
}

#[test]
fn every_word_after_ctl_is_a_command() {
    let ssh = Ssh::new("ctl");
    let usage = String::from_utf8(ssh.blessh(&["--ctl"]).stdout).unwrap();
    assert!(usage.starts_with("Usage: blesshctl <command>"), "{usage}");
    for help in ["help", "-h", "--help"] {
        let out = ssh.blessh(&["--ctl", help]);
        assert_eq!(String::from_utf8(out.stdout).unwrap(), usage, "{help}");
    }
    for (command, says) in [
        ("enable", "Set the server of this machine up and start it"),
        ("disable", "Stop the server of this machine"),
        ("status", "Show whether the server of this machine runs"),
        ("scan", "List servers in range"),
        ("proxy", "Connect to a server and relay the session"),
    ] {
        let out = ssh.blessh(&["--ctl", command, "--help"]);
        assert!(out.status.success(), "{command}: {out:?}");
        let help = String::from_utf8(out.stdout).unwrap();
        assert!(help.starts_with(says), "{command}: {help}");
        assert!(
            help.contains(&format!("Usage: blesshctl {command}")),
            "{command}: {help}"
        );
    }
    for (args, says) in [
        (
            &["--ctl", "my-pi"][..],
            "to connect to a server: blessh my-pi",
        ),
        (&["--ctl", "server", "status"], "no such command: server"),
        (&["--ctl", "restart"], "to restart the server: "),
        (&["--ctl", "status", "now"], "unexpected argument 'now'"),
        (&["--ctl", "-v", "status"], "no such command: -v"),
        (&["--ctl", ""], "no such command"),
        (&["--ctl", "proxy"], "<SERVER>"),
        (&["--ctl", "scan", "my-pi"], "unexpected argument 'my-pi'"),
    ] {
        let out = ssh.blessh(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains(says), "{args:?}: {error}");
    }
}
