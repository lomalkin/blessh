//! The server as the Homebrew service of the Mac: how it knows that it is
//! one, and the file with its command line.
//!
//! `brew upgrade` leaves `~/Library/LaunchAgents/<label>.plist` as the
//! version before wrote it, and launchd goes on with the line it read at the
//! login. So a process that launchd started as the service serves, whatever
//! its arguments are, and writes the line of its own version into the file,
//! for the next login. It takes the line from the file that Homebrew puts
//! beside every installed version.

use std::{
    fs::{self, File},
    io::{self, Write},
    ops::Range,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// The labels the service has had, today's first.
pub(crate) const LABELS: [&str; 2] = ["sh.brew.blessh", "homebrew.mxcl.blessh"];

/// The label of the service that launchd started this process as.
#[cfg(target_os = "macos")]
pub(crate) fn label() -> Option<&'static str> {
    let name = std::env::var("XPC_SERVICE_NAME").ok()?;
    LABELS.into_iter().find(|l| *l == name)
}

/// Where the files of the user's services are.
#[cfg(target_os = "macos")]
pub(crate) fn agents() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/LaunchAgents")
}

/// Restarts the service, also from a session over Bluetooth: that ends when
/// Homebrew stops the server, and without nohup Homebrew ends with it,
/// before it has started the server again.
pub(crate) const RESTART: &str = "nohup brew services restart blessh >/dev/null 2>&1 &";

/// The arguments of the service: those that run the server, with the options
/// that `args` has after `run`, in this version's line or an older one's.
/// Options that are not `valid` are dropped: a server that ends over them
/// cannot be reached to correct them.
pub(crate) fn arguments(args: &[String], valid: impl Fn(&[String]) -> bool) -> Vec<String> {
    let options = Some(after_run(args))
        .filter(|o| valid(o))
        .unwrap_or_default();
    let run = ["--ctl", "run"].map(str::to_owned);
    [&run[..], options].concat()
}

/// The options in `args` that `arguments` drops.
pub(crate) fn dropped(args: &[String], valid: impl Fn(&[String]) -> bool) -> Option<String> {
    let options = after_run(args);
    (!valid(options)).then(|| options.join(" "))
}

/// The command line in the service's file; empty without one.
pub(crate) fn line(agents: &Path, label: &str) -> Vec<String> {
    let text = fs::read_to_string(agents.join(format!("{label}.plist"))).unwrap_or_default();
    let line = command_line(&text).map(|(_, args)| args);
    line.unwrap_or_default()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// What follows the word `run`; nothing without it.
fn after_run<T: AsRef<str>>(args: &[T]) -> &[T] {
    let run = args.iter().position(|a| a.as_ref() == "run");
    run.map_or(&[], |i| &args[i + 1..])
}

/// Writes the command line of the installed version into the service's file
/// in `agents`. Returns the file if it changed; an error says why it was left
/// as it is.
pub(crate) fn renew(agents: &Path, label: &str) -> Result<Option<PathBuf>, String> {
    let Some((path, text)) = outdated(agents, label)? else {
        return Ok(None);
    };
    replace(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(path))
}

/// The service's file and what it should be, when it has the command line of
/// another version. An error says why the file is left alone, and what makes
/// it Homebrew's again.
pub(crate) fn outdated(agents: &Path, label: &str) -> Result<Option<(PathBuf, String)>, String> {
    // A link (somebody keeps such files elsewhere) stays one.
    let Ok(path) = fs::canonicalize(agents.join(format!("{label}.plist"))) else {
        return Ok(None);
    };
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match with_line_of_installed(&text, label) {
        Ok(new) => Ok(new.map(|t| (path, t))),
        Err(e) => Err(format!(
            "{}: {e}; to have Homebrew's own again: {RESTART}",
            path.display()
        )),
    }
}

fn with_line_of_installed(text: &str, label: &str) -> Result<Option<String>, &'static str> {
    if string_after(text, "Label") != Some(label) {
        return Err("it has another label");
    }
    let (at, args) = command_line(text).ok_or("no command line found in it")?;
    // <prefix>/opt/blessh/bin/blessh; Homebrew's own file is in opt/blessh.
    let shipped = args
        .first()
        .and_then(|program| Path::new(program).parent()?.parent())
        .and_then(|version| {
            LABELS
                .iter()
                .find_map(|l| fs::read_to_string(version.join(format!("{l}.plist"))).ok())
        })
        .ok_or("its program is not the one that Homebrew installed")?;
    let (ours_at, ours) = command_line(&shipped).ok_or("no command line in Homebrew's own file")?;
    if args.starts_with(&ours) {
        return Ok(None);
    }
    // Options that somebody added stay.
    let options = after_run(&args);
    if args[0] != ours[0] || args.len() - options.len() > ours.len() {
        return Err("its command line was changed by hand");
    }
    let mut line = shipped[ours_at].to_owned();
    let end = line.rfind("</string>").map_or(0, |i| i + "</string>".len());
    let options: String = options
        .iter()
        .map(|o| format!("\n\t\t<string>{o}</string>"))
        .collect();
    line.insert_str(end, &options);
    Ok(Some([&text[..at.start], &line, &text[at.end..]].concat()))
}

/// The `<array>` of `ProgramArguments`: where it is, and its strings.
fn command_line(plist: &str) -> Option<(Range<usize>, Vec<&str>)> {
    let value = value_after(plist, "ProgramArguments")?;
    let array = value.strip_prefix("<array>")?;
    let array = &array[..array.find("</array>")?];
    let args: Vec<&str> = array
        .split("<string>")
        .skip(1)
        .map(|s| s.split("</string>").next().unwrap_or_default())
        .collect();
    let start = plist.len() - value.len();
    let end = start + "<array>".len() + array.len() + "</array>".len();
    (!args.is_empty()).then_some((start..end, args))
}

fn string_after<'a>(plist: &'a str, key: &str) -> Option<&'a str> {
    let s = value_after(plist, key)?.strip_prefix("<string>")?;
    s.split("</string>").next()
}

/// The text from the value of `key` on.
fn value_after<'a>(plist: &'a str, key: &str) -> Option<&'a str> {
    let key = format!("<key>{key}</key>");
    Some(plist[plist.find(&key)? + key.len()..].trim_start())
}

/// Puts `text` in the place of a file of this user, with its mode.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let old = fs::metadata(path)?;
    // SAFETY: no preconditions.
    if old.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("it belongs to another user"));
    }
    // launchd reads *.plist only.
    let new = path.with_extension("plist.new");
    let written = File::create(&new).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        f.set_permissions(old.permissions())?;
        f.sync_all()?;
        fs::rename(&new, path)
    });
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A home directory and a Homebrew prefix with this version installed.
    struct Mac(PathBuf);

    impl Mac {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("blessh-service-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("agents")).unwrap();
            fs::create_dir_all(dir.join("opt/blessh/bin")).unwrap();
            let mac = Self(dir);
            mac.ship(&["--ctl", "run"]);
            mac
        }

        fn program(&self) -> String {
            format!("{}/opt/blessh/bin/blessh", self.0.display())
        }

        /// The file as Homebrew writes it.
        fn plist(&self, label: &str, args: &[&str]) -> String {
            let strings: String = std::iter::once(self.program().as_str())
                .chain(args.iter().copied())
                .map(|a| format!("\t\t<string>{a}</string>\n"))
                .collect();
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\
                 \t<key>KeepAlive</key>\n\t<true/>\n\t<key>Label</key>\n\t<string>{label}</string>\n\
                 \t<key>LimitLoadToSessionType</key>\n\t<array>\n\t\t<string>Aqua</string>\n\t</array>\n\
                 \t<key>ProgramArguments</key>\n\t<array>\n{strings}\t</array>\n\
                 \t<key>RunAtLoad</key>\n\t<true/>\n</dict>\n</plist>\n"
            )
        }

        fn ship(&self, args: &[&str]) {
            let file = self.0.join("opt/blessh/sh.brew.blessh.plist");
            fs::write(file, self.plist(LABELS[0], args)).unwrap();
        }

        fn agents(&self) -> PathBuf {
            self.0.join("agents")
        }

        fn file(&self, label: &str) -> PathBuf {
            self.agents().join(format!("{label}.plist"))
        }

        fn read(&self, label: &str) -> String {
            fs::read_to_string(self.file(label)).unwrap()
        }
    }

    impl Drop for Mac {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_service_serves_whatever_its_arguments_are() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let run = v(&["--ctl", "run"]);
        for other in [&[][..], &["a", "b"], &["--ctl"], &["--ctl", "status"]] {
            assert_eq!(arguments(&v(other), |_| true), run, "{other:?}");
        }
        // Options stay, those of an older line too, unless they are wrong.
        let own = v(&["--ctl", "run", "--name", "my-mac"]);
        for line in [own.clone(), v(&["old", "run", "--name", "my-mac"])] {
            assert_eq!(arguments(&line, |_| true), own);
            assert_eq!(arguments(&line, |o| o.is_empty()), run);
            assert_eq!(dropped(&line, |_| true), None);
            let named = Some("--name my-mac".to_owned());
            assert_eq!(dropped(&line, |o| o.is_empty()), named);
        }
    }

    #[test]
    fn the_line_of_another_version_is_replaced_and_nothing_else() {
        for label in LABELS {
            let mac = Mac::new(&format!("renew-{label}"));
            // What somebody added stays.
            let mark = "\t<key>RunAtLoad</key>";
            let mine = "\t<key>Nice</key>\n\t<integer>5</integer>\n\t<key>RunAtLoad</key>";
            let file = |args: &[&str]| mac.plist(label, args).replace(mark, mine);
            fs::write(mac.file(label), file(&["old", "words"])).unwrap();
            fs::set_permissions(mac.file(label), fs::Permissions::from_mode(0o600)).unwrap();
            assert!(renew(&mac.agents(), label).unwrap().is_some());
            assert_eq!(mac.read(label), file(&["--ctl", "run"]));
            let mode = fs::metadata(mac.file(label)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            assert_eq!(fs::read_dir(mac.agents()).unwrap().count(), 1);
            // The second time there is nothing to write.
            assert_eq!(renew(&mac.agents(), label), Ok(None));
        }
    }

    #[test]
    fn options_added_to_the_line_of_this_version_stay() {
        let mac = Mac::new("options");
        let text = mac.plist(LABELS[0], &["--ctl", "run", "--name", "my-mac"]);
        fs::write(mac.file(LABELS[0]), &text).unwrap();
        assert_eq!(renew(&mac.agents(), LABELS[0]), Ok(None));
        assert_eq!(mac.read(LABELS[0]), text);
    }

    #[test]
    fn options_added_to_an_older_line_are_taken_over() {
        let mac = Mac::new("old-options");
        let options = ["--name", "my-mac", "--max-sessions", "2"];
        let line = |words: &[&str]| mac.plist(LABELS[0], &[words, &options[..]].concat());
        fs::write(mac.file(LABELS[0]), line(&["old", "run"])).unwrap();
        assert!(renew(&mac.agents(), LABELS[0]).unwrap().is_some());
        assert_eq!(mac.read(LABELS[0]), line(&["--ctl", "run"]));
        assert_eq!(renew(&mac.agents(), LABELS[0]), Ok(None));
        let written = super::line(&mac.agents(), LABELS[0]);
        assert_eq!(written[1..3], ["--ctl", "run"]);
        assert_eq!(written[3..], options);
        assert!(super::line(&mac.agents(), LABELS[1]).is_empty());
    }

    #[test]
    fn a_file_that_is_not_as_homebrew_wrote_it_is_left_alone() {
        let mac = Mac::new("foreign");
        let old = mac.plist(LABELS[0], &["old", "words"]);
        for (text, why) in [
            (mac.plist("org.example", &["old", "words"]), "another label"),
            (
                mac.plist(LABELS[0], &["old", "words", "--name", "my-mac"]),
                "changed by hand",
            ),
            (
                old.replace(&mac.program(), "/usr/local/bin/my-build"),
                "not the one that Homebrew installed",
            ),
            (
                old.replace("ProgramArguments", "Program"),
                "no command line",
            ),
            (String::new(), "another label"),
        ] {
            fs::write(mac.file(LABELS[0]), &text).unwrap();
            let e = renew(&mac.agents(), LABELS[0]).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
            assert!(e.contains(RESTART), "{e}");
            assert_eq!(mac.read(LABELS[0]), text);
        }
    }

    #[test]
    fn without_a_file_there_is_nothing_to_do() {
        let mac = Mac::new("none");
        assert_eq!(renew(&mac.agents(), LABELS[0]), Ok(None));
        assert_eq!(fs::read_dir(mac.agents()).unwrap().count(), 0);
    }

    #[test]
    fn a_link_stays_one() {
        let mac = Mac::new("link");
        let real = mac.0.join("kept-elsewhere.plist");
        fs::write(&real, mac.plist(LABELS[0], &["old", "words"])).unwrap();
        std::os::unix::fs::symlink(&real, mac.file(LABELS[0])).unwrap();
        assert!(renew(&mac.agents(), LABELS[0]).unwrap().is_some());
        assert!(fs::symlink_metadata(mac.file(LABELS[0]))
            .unwrap()
            .is_symlink());
        assert_eq!(mac.read(LABELS[0]), mac.plist(LABELS[0], &["--ctl", "run"]));
    }

    #[test]
    fn a_file_that_cannot_be_written_is_an_error_and_stays() {
        // SAFETY: no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return; // root writes anywhere
        }
        let mac = Mac::new("readonly");
        let old = mac.plist(LABELS[0], &["old", "words"]);
        fs::write(mac.file(LABELS[0]), &old).unwrap();
        fs::set_permissions(mac.agents(), fs::Permissions::from_mode(0o500)).unwrap();
        let result = renew(&mac.agents(), LABELS[0]);
        fs::set_permissions(mac.agents(), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert_eq!(mac.read(LABELS[0]), old);
    }
}
