//! The version every command prints: the package's version when a package
//! build passes one (`BLESSH_VERSION`), else the workspace version, then
//! the commit it was built from, when that is known.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && !text.trim().is_empty()).then(|| text.trim().to_owned())
}

fn main() {
    println!("cargo:rerun-if-env-changed=BLESSH_VERSION");
    println!("cargo:rerun-if-env-changed=BLESSH_COMMIT");
    let version = std::env::var("BLESSH_VERSION")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap());
    // Builds outside a git work tree (a source tarball) have no commit.
    let commit = std::env::var("BLESSH_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(|| {
            // The reflog changes with every commit and checkout.
            let dir = git(&["rev-parse", "--absolute-git-dir"])?;
            println!("cargo:rerun-if-changed={dir}/HEAD");
            println!("cargo:rerun-if-changed={dir}/logs/HEAD");
            git(&["rev-parse", "HEAD"])
        });
    let build = match commit {
        Some(c) => format!("{version} ({})", c.chars().take(7).collect::<String>()),
        None => version,
    };
    println!("cargo:rustc-env=BLESSH_BUILD={build}");
}
