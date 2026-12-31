//! What the client keeps between sessions: on macOS the device that had
//! each server name; and the lock that lets one process at a time open a
//! channel to a server. Local to this user.

use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use log::debug;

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

/// Opens a lock file that the blessh processes of this user share. It is in
/// XDG_RUNTIME_DIR, where only the user can write, or else in the temporary
/// directory, where others can put something under its name first. With
/// `create` it is made if it is not there.
pub fn open_lock(name: &str, create: bool) -> io::Result<File> {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => lock_options(create).open(Path::new(&dir).join(name)),
        None => open_in_shared(&std::env::temp_dir().join(name), create),
    }
}

fn lock_options(create: bool) -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(create).read(true).write(true).mode(0o600);
    options
}

/// Opens a lock file in a directory where others can write too: only a file
/// of this user, and no link. The file is emptied and written to, and what
/// is in it is believed.
pub fn open_in_shared(path: &Path, create: bool) -> io::Result<File> {
    let file = lock_options(create)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    // SAFETY: no preconditions.
    let user = unsafe { libc::geteuid() };
    // Another name of the file can be one that must not be written to.
    if !meta.is_file() || meta.uid() != user || meta.nlink() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "not a lock file of this user",
        ));
    }
    Ok(file)
}

/// Held while this process opens a channel to a server: the blessh
/// processes of one user open channels to one server one at a time
/// (a CoreBluetooth server refused one of two channel requests that came
/// at once over one link). Released on drop.
pub struct OpenLock(#[allow(dead_code)] Option<File>);

impl OpenLock {
    pub async fn take(server: &str) -> Self {
        use std::os::fd::AsRawFd;
        let name: String = server
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let name = format!("blessh-open-{name}.lock");
        let file = match open_lock(&name, true) {
            Ok(f) => f,
            Err(e) => {
                debug!("cannot open the lock file {name}, going on without it: {e}");
                return Self(None);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory for one test.
    struct Dir(PathBuf);

    impl Dir {
        fn new(test: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("blessh-cache-{test}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_lock_file_is_made_for_its_user_alone_and_opened_again() {
        let dir = Dir::new("own");
        let path = dir.0.join("lock");
        assert!(open_in_shared(&path, false).is_err());
        assert!(!path.exists());
        let made = open_in_shared(&path, true).unwrap();
        assert_eq!(made.metadata().unwrap().mode() & 0o777, 0o600);
        assert!(open_in_shared(&path, true).is_ok());
        assert!(open_in_shared(&path, false).is_ok());
    }

    #[test]
    fn a_link_in_place_of_a_lock_file_is_refused() {
        let dir = Dir::new("link");
        let target = dir.0.join("target");
        std::fs::write(&target, "precious").unwrap();
        let (soft, hard, gone) = (
            dir.0.join("soft"),
            dir.0.join("hard"),
            dir.0.join("dangling"),
        );
        std::os::unix::fs::symlink(&target, &soft).unwrap();
        std::os::unix::fs::symlink(dir.0.join("new"), &gone).unwrap();
        std::fs::hard_link(&target, &hard).unwrap();
        for path in [&soft, &hard, &gone] {
            for create in [true, false] {
                assert!(open_in_shared(path, create).is_err(), "{path:?} {create}");
            }
        }
        assert!(!dir.0.join("new").exists());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "precious");
    }

    /// Only root can give a file away, as the tests of CI can: root could
    /// open and write it, and must not.
    #[test]
    fn a_file_of_another_user_is_refused() {
        // SAFETY: no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            eprintln!("not root: not tried");
            return;
        }
        let dir = Dir::new("other");
        let path = dir.0.join("lock");
        std::fs::write(&path, "psm=128;chan=1").unwrap();
        std::os::unix::fs::chown(&path, Some(65534), None).unwrap();
        for create in [true, false] {
            let e = open_in_shared(&path, create).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        }
    }
}
