//! The `Include` lines of the sshd configuration for BLE sessions. sshd
//! skips an `Include` that matches no file without a word. When that is the
//! line that brings in the system's configuration, sessions would run on
//! OpenSSH's built-in defaults instead of the system's settings, so a
//! configuration whose `Include` lines match nothing is not served.

use std::{ffi::CString, path::Path};

/// Where sshd looks for an `Include` that is not an absolute path.
const SSH_DIR: &str = "/etc/ssh";

/// The arguments of a configuration line after its keyword: separated by
/// white space, in double quotes when they contain some, up to a comment.
fn arguments(rest: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut chars = rest.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut arg = String::new();
        match chars.peek() {
            None | Some('#') => return args,
            Some('"') => {
                chars.next();
                arg.extend(chars.by_ref().take_while(|c| *c != '"'));
            }
            Some(_) => {
                while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                    arg.push(c);
                }
            }
        }
        args.push(arg);
    }
}

/// The patterns of the `Include` lines of a configuration, as written.
pub fn patterns(config: &str) -> Vec<String> {
    config
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
            let rest = line[end..].trim_start();
            line[..end]
                .eq_ignore_ascii_case("include")
                .then(|| arguments(rest.strip_prefix('=').unwrap_or(rest)))
        })
        .flatten()
        .collect()
}

/// Whether a pattern matches a file that exists, with glob(3) as in sshd.
fn matches(pattern: &str) -> bool {
    let path = if pattern.starts_with('/') {
        pattern.to_owned()
    } else {
        format!("{SSH_DIR}/{pattern}")
    };
    let Ok(path) = CString::new(path) else {
        return false;
    };
    // SAFETY: a zeroed glob_t is what glob() expects to fill in.
    let mut found: libc::glob_t = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and glob_t; gl_pathv holds gl_pathc C
    // strings after a successful call, and globfree() releases them.
    unsafe {
        let ok = libc::glob(path.as_ptr(), 0, None, &mut found) == 0;
        let any = ok
            && (0..found.gl_pathc).any(|i| {
                let file = std::ffi::CStr::from_ptr(*found.gl_pathv.add(i));
                file.to_str().is_ok_and(|f| Path::new(f).exists())
            });
        libc::globfree(&mut found);
        any
    }
}

/// The `Include` patterns of the configuration at `path`, when it has
/// some and none of them matches a file. A configuration without an
/// `Include`, or one that cannot be read, is left to sshd.
pub fn unmatched(path: &str) -> Option<Vec<String>> {
    let patterns = patterns(&std::fs::read_to_string(path).ok()?);
    (!patterns.is_empty() && !patterns.iter().any(|p| matches(p))).then_some(patterns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_lines() {
        let config = "\
# Include /commented/out
SetEnv BLESSH=1
Include /etc/ssh/sshd_config
  include a.conf \"b c.conf\" # the rest
INCLUDE=/usr/etc/ssh/sshd_config
Included /not/a/keyword
";
        assert_eq!(
            patterns(config),
            [
                "/etc/ssh/sshd_config",
                "a.conf",
                "b c.conf",
                "/usr/etc/ssh/sshd_config"
            ]
        );
        assert!(patterns("SetEnv BLESSH=1\nInclude\n").is_empty());
    }

    #[test]
    fn files() {
        let dir = std::env::temp_dir().join(format!("blessh-include-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let config = dir.join("sshd_config");
        let config = config.to_str().unwrap();
        let write = |text: String| std::fs::write(config, text).unwrap();

        assert_eq!(unmatched(&format!("{d}/none")), None);
        write("SetEnv BLESSH=1\n".into());
        assert_eq!(unmatched(config), None);
        write(format!("Include {d}/system\n"));
        assert_eq!(unmatched(config), Some(vec![format!("{d}/system")]));
        write(format!("Include {d}/system {d}/*.conf\n"));
        assert!(unmatched(config).is_some());
        std::fs::write(dir.join("x.conf"), "").unwrap();
        assert_eq!(unmatched(config), None);
        // One of two places is enough.
        write(format!("Include {d}/system\nInclude {d}/x.conf\n"));
        assert_eq!(unmatched(config), None);
        // A link to nothing is not a file.
        std::os::unix::fs::symlink(dir.join("gone"), dir.join("system")).unwrap();
        write(format!("Include {d}/system\n"));
        assert!(unmatched(config).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
