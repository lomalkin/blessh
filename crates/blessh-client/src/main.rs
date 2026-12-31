//! blessh: SSH over Bluetooth Low Energy, client and server in one program.
//!
//! `blessh [ssh options] [user@]server [command]` runs the system ssh with
//! a ProxyCommand that relays the session over BLE; without a server it
//! lets the user pick one (`pick`). Everything else is a command after
//! `--ctl`, which counts only as the first argument: `scan`, `proxy` (that
//! ProxyCommand) and those of the server (crate blessh-server). The packages
//! install `blesshctl`, a script that runs `blessh --ctl`. So the name of a
//! server and a command never stand in the same place. See `cli::USAGE` and
//! `cli::CTL_USAGE`.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod cache;
mod cli;
#[cfg(target_os = "linux")]
mod linux;
mod listing;
#[cfg(target_os = "macos")]
mod macos;
mod pick;
#[cfg(target_os = "macos")]
mod responsible;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod search;

use std::io::IsTerminal;

use clap::Parser;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use crate::cli::{ProxyArgs, ScanArgs};

    pub fn scan(_args: ScanArgs) -> i32 {
        eprintln!("blessh: this platform is not supported yet");
        1
    }

    pub fn proxy(_args: ProxyArgs) -> i32 {
        eprintln!("blessh: this platform is not supported yet");
        1
    }
}

/// Commands that only print end quietly when their reader goes away
/// (`blesshctl scan | head`), like other command-line tools; Rust ignores
/// SIGPIPE, which turns that into a panic. Not for the proxy and the
/// server, which write to sockets and must see the error instead.
fn default_sigpipe() {
    // SAFETY: restores the default disposition before any thread starts.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
}

/// Ends this process when its parent goes away: a scan that a list
/// started (`pick`) must not outlive it, even if it was killed. On macOS
/// this is the scan's first process, whose child follows it
/// (`responsible`).
fn exit_with_parent() {
    // SAFETY: no preconditions.
    let parent = unsafe { libc::getppid() };
    let _ = std::thread::Builder::new()
        .name("blessh-parent".into())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            // SAFETY: no preconditions.
            if unsafe { libc::getppid() } != parent {
                std::process::exit(1);
            }
        });
}

/// Runs `blessh --ctl <args>` and returns the exit code.
fn ctl(args: &[String]) -> i32 {
    let command = args.first().map_or("--help", String::as_str);
    if !matches!(command, "proxy" | "run" | "session") {
        default_sigpipe();
    }
    if command == "scan" {
        exit_with_parent();
    }
    // macOS asks about Bluetooth for the responsible process; these
    // commands use or check the permission as blessh itself.
    #[cfg(target_os = "macos")]
    if matches!(command, "scan" | "proxy" | "enable" | "disable" | "status") {
        if let Some(code) = responsible::respawn() {
            return code;
        }
    }
    // The first is what clap prints as the program's name.
    let argv: Vec<String> = std::iter::once(format!("blesshctl {command}"))
        .chain(args.iter().skip(1).cloned())
        .collect();
    match command {
        "scan" => {
            blessh_core::logging::init("warn");
            platform::scan(cli::ScanArgs::parse_from(argv))
        }
        "proxy" => {
            blessh_core::logging::init("warn");
            platform::proxy(cli::ProxyArgs::parse_from(argv))
        }
        "help" | "-h" | "--help" => {
            println!("{}", cli::CTL_USAGE);
            0
        }
        "-V" | "--version" => version(),
        _ => blessh_server::main(command, argv).unwrap_or_else(|| {
            eprintln!("{}", cli::no_such_command(command));
            2
        }),
    }
}

fn version() -> i32 {
    println!("blessh {}", blessh_core::VERSION);
    0
}

/// Runs ssh over BLE to the server in ssh's arguments, to the first host of
/// a jump (`-J`), or to the server the user picks. Returns the exit code when
/// ssh was not started: ssh's own, 255, for arguments that cannot be used.
fn connect(args: &[String]) -> i32 {
    let (args, jump) = match cli::take_jump(args) {
        Ok(taken) => taken,
        Err(e) => {
            eprintln!("blessh: {e}");
            return 255;
        }
    };
    let e = match jump {
        Some(jump) => cli::exec_jump(&args, &jump),
        None if !cli::names_server(&args) => {
            default_sigpipe();
            return pick::run(&args);
        }
        None => cli::exec_ssh(&args, None),
    };
    eprintln!("blessh: cannot run ssh: {e}");
    1
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "macos")]
    let args = blessh_server::arguments(args);
    let code = match args.first().map(String::as_str) {
        Some("--ctl") => ctl(&args[1..]),
        None if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) => {
            ctl(&["scan".to_owned()])
        }
        Some("-h" | "--help") => {
            default_sigpipe();
            println!("{}", cli::USAGE);
            0
        }
        Some("-V" | "--version") => {
            default_sigpipe();
            version()
        }
        _ => connect(&args),
    };
    std::process::exit(code);
}
