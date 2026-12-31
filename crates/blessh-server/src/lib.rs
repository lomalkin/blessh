//! The blessh server: the commands `run`, `enable`, `disable`, `status` and
//! `session` of `blesshctl`, in the one program `blessh`.
//!
//! `run` is the daemon: the platform module registers the BLE service with
//! the system Bluetooth stack and hands every session to sshd. `enable`,
//! `disable` and `status` set the daemon up the platform's way (systemd on
//! Linux, Homebrew services and a localhost sshd job on macOS). `session`
//! is the per-session helper of the Linux session socket.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod linux_admin;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_admin;
#[cfg(any(target_os = "macos", test))]
mod macos_service;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod report;
#[cfg(target_os = "linux")]
mod session;
#[cfg(target_os = "linux")]
mod settings;
#[cfg(target_os = "linux")]
mod sshd_include;

/// The arguments of this process, given as `args`: those of the server when
/// launchd started it as the service (macos_service.rs).
#[cfg(target_os = "macos")]
pub fn arguments(args: Vec<String>) -> Vec<String> {
    match macos_service::label() {
        Some(_) => macos_service::arguments(&args, macos::valid),
        None => args,
    }
}

/// Runs a command of the server and returns the exit code; None when it is
/// none of them. `argv` is what clap parses: how the command was called,
/// then its options.
pub fn main(command: &str, argv: Vec<String>) -> Option<i32> {
    Some(match command {
        "run" => run(argv),
        "enable" | "disable" | "status" => admin(command, argv),
        #[cfg(target_os = "linux")]
        "session" => session::main(argv),
        _ => return None,
    })
}

/// The command line of `enable`, `disable` and `status`, which have no
/// options: `--help` says what the command does, anything else is refused.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn no_options(command: &str, argv: Vec<String>) {
    let about = match command {
        "enable" => {
            "Set the server of this machine up and start it, now and at every boot or login"
        }
        "disable" => {
            "Stop the server of this machine and its sessions, and undo what enable set up"
        }
        _ => "Show whether the server of this machine runs, its name, and what is wrong",
    };
    clap::Command::new("blesshctl")
        .about(about)
        .get_matches_from(argv);
}

#[cfg(target_os = "linux")]
fn run(argv: Vec<String>) -> i32 {
    linux::main(argv)
}

#[cfg(target_os = "macos")]
fn run(argv: Vec<String>) -> i32 {
    macos::main(argv)
}

#[cfg(target_os = "linux")]
fn admin(command: &str, argv: Vec<String>) -> i32 {
    linux_admin::main(command, argv)
}

#[cfg(target_os = "macos")]
fn admin(command: &str, argv: Vec<String>) -> i32 {
    macos_admin::main(command, argv)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn run(_argv: Vec<String>) -> i32 {
    eprintln!("blessh: this platform is not supported yet");
    1
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn admin(_command: &str, _argv: Vec<String>) -> i32 {
    run(Vec::new())
}
