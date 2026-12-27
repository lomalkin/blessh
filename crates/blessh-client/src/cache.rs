//! What the client keeps between sessions: on macOS the device that had
//! each server name; and the lock that lets one process at a time open a
//! channel to a server. Local to this user.

use std::path::PathBuf;

/// The client's cache directory.
fn dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("blessh"))
}

/// Removes the file in which versions before 0.4.0 remembered the channel
/// that worked for each server, and the directory when that leaves it
/// empty.
pub fn remove_channels() {
    let Some(dir) = dir() else { return };
    let _ = std::fs::remove_file(dir.join("channels"));
    let _ = std::fs::remove_dir(&dir);
}

/// The device identifier a server name had last time (macOS identifies
/// devices by CoreBluetooth identifiers).
#[cfg(target_os = "macos")]
pub fn device_of(name: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir()?.join("devices")).ok()?;
    text.lines().find_map(|l| {
        let (n, id) = l.split_once(' ')?;
        blessh_core::name::same(n, name).then(|| id.to_owned())
    })
}

/// Remembers the device identifier of a server name.
#[cfg(target_os = "macos")]
pub fn put_device(name: &str, id: &str) {
    let Some(p) = dir().map(|d| d.join("devices")) else {
        return;
    };
    if device_of(name).as_deref() == Some(id) {
        return;
    }
    let old = std::fs::read_to_string(&p).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| {
            l.split(' ')
                .next()
                .is_some_and(|n| !blessh_core::name::same(n, name))
        })
        .map(str::to_owned)
        .collect();
    lines.push(format!("{name} {id}"));
    let keep = lines.len().saturating_sub(256);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = p.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, lines[keep..].join("\n") + "\n").is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

/// Held while this process opens a channel to a server: the blessh
/// processes of one user open channels to one server one at a time
/// (a CoreBluetooth server refused one of two channel requests that came
/// at once over one link). Released on drop.
pub struct OpenLock(#[allow(dead_code)] Option<std::fs::File>);

impl OpenLock {
    pub async fn take(server: &str) -> Self {
        use std::os::fd::AsRawFd;
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let name: String = server
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("blessh-open-{name}.lock")))
        else {
            return Self(None);
        };
        // Opening a channel takes seconds at most; do not wait forever for
        // a process that hangs.
        for _ in 0..300 {
            // SAFETY: flock on an open file.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Self(Some(file));
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        Self(None)
    }
}
