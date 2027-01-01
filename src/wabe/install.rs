//! `imkr wabe install`: installs or upgrades the Wabe through the Wabe's own
//! `install.sh` (#11838), which keeps the old version, writes the service and
//! goes back by itself if the new one does not answer. imkr brings no
//! installer of its own. It fetches the bundle `wabe.pin` names (the program
//! and the `install.sh` of the same version), checks both files against the
//! sums compiled in here, and only then runs anything of it.
//!
//! Only this command does it, run by a person: `imkr upgrade`, `install.sh`
//! and `imkr hosts sync` name it and install nothing. It never calls `--back`
//! or `--to-package`, and never makes imkr a trusted reporter: all three are
//! for people.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::{Installed, NEEDED, Version, installed, shown, version_of};

/// The Wabe this imkr installs, out of `wabe.pin`.
#[derive(Debug, Deserialize)]
struct Pin {
    version: String,
    /// The sha256 of the program `wabe`.
    wabe: String,
    /// The sha256 of its `install.sh`.
    install_sh: String,
}

impl Pin {
    fn compiled_in() -> Result<Self> {
        toml::from_str(include_str!("../../wabe.pin")).context("wabe.pin is broken")
    }

    /// Where the bundle for `system` is: a release of its own in imkr's
    /// repository, one for each version of the Wabe.
    fn url(&self, system: &str) -> String {
        let version = &self.version;
        format!(
            "https://github.com/bastianhenneberg/imkr/releases/download/\
             wabe-v{version}/imkr-wabe-{version}-{system}.tar.gz"
        )
    }
}

/// How long the service may take to greet, to tell whether it runs.
const GREETS_WITHIN: Duration = Duration::from_secs(2);

/// Seconds `install.sh` waits for another program that installs the Wabe.
const WAIT: &str = "60";

/// What `imkr wabe install` comes to: whether imkr's agents can reach a Wabe
/// now, and the line that says it.
struct Outcome {
    usable: bool,
    line: String,
}

/// `imkr wabe install`; exits 1 if there is no Wabe imkr can use after it.
/// Its last line starts with `wabe:`, for `imkr hosts sync --wabe`.
pub fn run() {
    let outcome = install().unwrap_or_else(|e| Outcome {
        usable: false,
        line: format!("not installed: {e:#}"),
    });
    println!("wabe: {}", crate::plain::line(&outcome.line));
    if !outcome.usable {
        std::process::exit(1);
    }
}

fn install() -> Result<Outcome> {
    let system = match crate::platform::WABE_SYSTEM {
        Ok(system) => system,
        Err(why) => {
            return Ok(Outcome {
                usable: false,
                line: format!("none to install, the Wabe {why}; imkr runs without it"),
            });
        }
    };
    let pin = Pin::compiled_in()?;
    // Before anything of that home runs, `wabe --version` included.
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    if !crate::platform::owned_by_us(&home) {
        bail!(
            "{} belongs to another user; run it as that user, without sudo",
            home.display()
        );
    }
    let here = installed();
    if let Installed::Fine(path, version) = &here
        && let Some(pinned) = Version::parse(&pin.version)
        && *version >= pinned
        && running().is_some_and(|running| running >= pinned)
    {
        return Ok(Outcome {
            usable: true,
            line: format!(
                "{version} ({}) is here and answers, nothing to install",
                shown(path)
            ),
        });
    }
    // Asked before the download: without it `install.sh` only ends with 20.
    if !crate::platform::user_services() {
        return Ok(not_here(&here));
    }

    let dir = crate::persist::state_dir()?.join("wabe");
    crate::platform::private_dir(&dir)
        .with_context(|| format!("cannot write to {}", dir.display()))?;
    let Some(lock) = crate::platform::lock_file(&dir.join("lock"), false)? else {
        return Ok(outcome(BUSY, &Answer::default(), &pin.version, false));
    };
    // Held alone: what lies here was left by a run that was cut off.
    let bundle = dir.join("bundle");
    remove(&bundle)?;
    std::fs::create_dir(&bundle)?;
    let result =
        fetch(&pin, system, &bundle).and_then(|()| run_install_sh(&bundle, lock.try_clone()?));
    let _ = remove(&bundle);
    drop(lock); // Held until here: the next run uses the same folder.
    let (code, answer) = result?;
    if code == NOT_HERE {
        return Ok(not_here(&here));
    }
    let usable = match &answer.path {
        Some(path) if code == FOREIGN => {
            version_of(Path::new(path)).is_ok_and(|version| version >= NEEDED)
        }
        _ => installed().usable(),
    };
    Ok(outcome(code, &answer, &pin.version, usable))
}

/// The version of the Wabe that answers at the socket with imkr's protocol:
/// what runs, not what is installed.
fn running() -> Option<Version> {
    let (_, version) = super::greet(&super::socket()?, Instant::now() + GREETS_WITHIN).ok()?;
    version
}

fn remove(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Downloads the bundle into `dir` and checks it.
fn fetch(pin: &Pin, system: &str, dir: &Path) -> Result<()> {
    let archive = dir.join("bundle.tar.gz");
    eprintln!("downloading the Wabe {}", pin.version);
    std::fs::write(&archive, crate::release::fetch(&pin.url(system))?)?;
    unpack(pin, &archive, dir)
}

/// Takes `wabe` and `install.sh` out of `archive` into `dir` and checks both
/// against `pin`; an error if either is another file than the pin names.
fn unpack(pin: &Pin, archive: &Path, dir: &Path) -> Result<()> {
    for name in ["wabe", "install.sh"] {
        // Through a pipe into a file made here: the archive cannot place
        // anything itself, no link and no path out of `dir`.
        let file = crate::platform::new_program(&dir.join(name))?;
        let status = Command::new("tar")
            .arg("-xzOf")
            .arg(archive)
            .arg(name)
            .stdin(Stdio::null())
            .stdout(file)
            .stderr(Stdio::null())
            .status()
            .context("could not run tar")?;
        if !status.success() {
            bail!("no {name} in the downloaded bundle");
        }
    }
    let sums = dir.join("sums");
    std::fs::write(
        &sums,
        format!("{}  wabe\n{}  install.sh\n", pin.wabe, pin.install_sh),
    )?;
    if !crate::release::sums_match(&sums)? {
        bail!("the downloaded bundle is not the Wabe this imkr was built for; nothing of it ran");
    }
    // `install.sh` wants the sum beside the program. From the pin, not from
    // the archive.
    std::fs::write(dir.join("wabe.sha256"), format!("{}  wabe\n", pin.wabe))?;
    Ok(())
}

/// The JSON line `install.sh` ends with; what it leaves out is `None`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Answer {
    version: Option<String>,
    previous: Option<String>,
    installed: Option<String>,
    path: Option<String>,
    message: Option<String>,
}

impl Answer {
    fn read(stdout: &str) -> Self {
        stdout
            .lines()
            .rev()
            .find_map(|line| serde_json::from_str(line).ok())
            .unwrap_or_default()
    }
}

/// Runs the bundle's `install.sh`: its exit code and its answer. What it
/// says to people goes to stderr as it comes.
fn run_install_sh(bundle: &Path, lock: File) -> Result<(i32, Answer)> {
    let mut script = Command::new("bash");
    script
        .arg(bundle.join("install.sh"))
        .arg("--from")
        .arg(bundle)
        .args(["--wait", WAIT])
        .env("WABE_LANG", "en")
        // A file bash would run before the script.
        .env_remove("BASH_ENV")
        // Not read: this way the script holds the lock too, and its folder
        // stays should this imkr be killed.
        .stdin(lock)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    // No time limit and no Ctrl+C for it: cut off halfway it would leave the
    // Wabe stopped until the next run takes that back.
    crate::platform::detach(&mut script);
    let out = script.output().context("could not run bash")?;
    let Some(code) = out.status.code() else {
        bail!("its install.sh was killed before its end");
    };
    Ok((code, Answer::read(&String::from_utf8_lossy(&out.stdout))))
}

// The exit codes of `install.sh`, see the Wabe's docs/install.md.
const CURRENT: i32 = 0;
const INSTALLED: i32 = 10;
const UPGRADED: i32 = 11;
const NO_ANSWER: i32 = 13;
const NEWER: i32 = 14;
const BUSY: i32 = 15;
const NOT_HERE: i32 = 20;
const PACKAGE: i32 = 21;
const FOREIGN: i32 = 22;

/// What `code` of `install.sh` means for imkr. `usable`: whether the Wabe
/// now here is new enough, for the codes that leave it to another.
fn outcome(code: i32, answer: &Answer, pinned: &str, usable: bool) -> Outcome {
    let here = answer.installed.as_deref().unwrap_or(pinned);
    let too_old = if usable {
        String::new()
    } else {
        format!("; imkr needs {NEEDED} or later")
    };
    let (usable, line) = match code {
        CURRENT => (true, format!("{here} is installed and answers")),
        INSTALLED => (
            true,
            format!(
                "{here} installed; it takes imkr's reports once you allow it, in a terminal: {}",
                super::reporter_command("~/.local/bin/wabe")
            ),
        ),
        UPGRADED => (
            true,
            match answer.previous.as_deref() {
                Some(previous) if previous != here => {
                    format!("upgraded from {previous} to {here}")
                }
                _ => format!("{here} runs now, its service was still an older one"),
            },
        ),
        NEWER => (
            true,
            format!("one newer than the {pinned} imkr brings is here, left as it is"),
        ),
        NO_ANSWER => (
            false,
            format!("{here} is installed but does not answer, see: journalctl --user -u wabe"),
        ),
        BUSY => (
            false,
            "another install of it is running, try again when that is done".to_owned(),
        ),
        PACKAGE => (
            usable,
            format!("it belongs to pacman here, upgrade it there{too_old}"),
        ),
        FOREIGN => (
            usable,
            format!(
                "another one is here ({}), left as it is{too_old}",
                answer.path.as_deref().unwrap_or("path unknown")
            ),
        ),
        _ => (
            false,
            format!(
                "not installed: {}",
                answer
                    .message
                    .clone()
                    .unwrap_or_else(|| format!("its install.sh ended with {code}"))
            ),
        ),
    };
    Outcome { usable, line }
}

/// What `NOT_HERE` means with the Wabe `here` that was there before and still
/// is: one in a login systemd does not know of may well be running.
fn not_here(here: &Installed) -> Outcome {
    let stays = match here {
        Installed::Missing => "imkr runs without it".to_owned(),
        Installed::Fine(path, version) => format!("{version} ({}) stays as it is", shown(path)),
        Installed::Old(path, version) => format!(
            "{version} ({}) stays as it is, imkr needs {NEEDED} or later",
            shown(path)
        ),
        Installed::Unreadable(path, _) => {
            format!("{} stays as it is, it did not say its version", shown(path))
        }
    };
    Outcome {
        usable: here.usable(),
        line: format!(
            "nothing installed, that needs a systemd user session and there is none in this login; \
             {stays}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A folder of its own, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = crate::testdir::root()
                .join(format!("imkr-wabe-bundle-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("in")).unwrap();
            std::fs::create_dir_all(dir.join("out")).unwrap();
            Self(dir)
        }

        fn input(&self) -> PathBuf {
            self.0.join("in")
        }

        fn out(&self) -> PathBuf {
            self.0.join("out")
        }

        /// Packs `names` of the input folder.
        fn pack(&self, names: &[&str]) -> PathBuf {
            let archive = self.0.join("bundle.tar.gz");
            let status = Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(self.input())
                .args(names)
                .status()
                .unwrap();
            assert!(status.success());
            archive
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // sha256 of "program\n" and "script\n".
    const PROGRAM: &str = "fba13a37a73d657dc0f1e671f0dc714f9891dd4da15ec45bd2a6f83e0434648e";
    const SCRIPT: &str = "5708c28ed70f5aeb31081a46b1ff4b62f772a424563ab73c1132ca08a38ca4e7";

    fn pin(wabe: &str, install_sh: &str) -> Pin {
        Pin {
            version: "0.15.0".into(),
            wabe: wabe.into(),
            install_sh: install_sh.into(),
        }
    }

    fn bundle(folder: &Folder) -> PathBuf {
        std::fs::write(folder.input().join("wabe"), "program\n").unwrap();
        std::fs::write(folder.input().join("install.sh"), "script\n").unwrap();
        folder.pack(&["wabe", "install.sh"])
    }

    #[test]
    fn the_pin_names_a_version_imkr_can_use() {
        let pin = Pin::compiled_in().unwrap();
        assert!(Version::parse(&pin.version).unwrap() >= NEEDED);
        for sum in [&pin.wabe, &pin.install_sh] {
            assert!(
                sum.len() == 64 && sum.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
                "{sum}"
            );
        }
    }

    #[test]
    fn a_bundle_as_pinned_is_unpacked_with_the_sum_of_the_pin() {
        let folder = Folder::new("fine");
        unpack(&pin(PROGRAM, SCRIPT), &bundle(&folder), &folder.out()).unwrap();
        let read = |name| std::fs::read_to_string(folder.out().join(name)).unwrap();
        assert_eq!(read("wabe"), "program\n");
        assert_eq!(read("install.sh"), "script\n");
        assert_eq!(read("wabe.sha256"), format!("{PROGRAM}  wabe\n"));
    }

    #[test]
    fn a_program_or_script_other_than_pinned_is_refused() {
        for (name, pin) in [
            ("program", pin(SCRIPT, SCRIPT)),
            ("script", pin(PROGRAM, PROGRAM)),
        ] {
            let folder = Folder::new(name);
            let refused = unpack(&pin, &bundle(&folder), &folder.out()).unwrap_err();
            assert!(
                refused.to_string().contains("not the Wabe this imkr"),
                "{name}: {refused}"
            );
        }
    }

    #[test]
    fn a_bundle_without_the_script_is_refused() {
        let folder = Folder::new("half");
        bundle(&folder);
        let archive = folder.pack(&["wabe"]);
        let refused = unpack(&pin(PROGRAM, SCRIPT), &archive, &folder.out()).unwrap_err();
        assert!(refused.to_string().contains("no install.sh"), "{refused}");
    }

    /// A link in the archive places nothing and is not followed, even where
    /// it leads to a file with the right content.
    #[test]
    fn a_link_in_the_bundle_is_refused() {
        let folder = Folder::new("link");
        bundle(&folder);
        let elsewhere = folder.0.join("elsewhere");
        std::fs::write(&elsewhere, "program\n").unwrap();
        std::fs::remove_file(folder.input().join("wabe")).unwrap();
        symlink(&elsewhere, folder.input().join("wabe")).unwrap();
        let archive = folder.pack(&["wabe", "install.sh"]);
        assert!(unpack(&pin(PROGRAM, SCRIPT), &archive, &folder.out()).is_err());
        let placed = std::fs::symlink_metadata(folder.out().join("wabe")).unwrap();
        assert!(placed.is_file());
    }

    #[test]
    fn the_answer_is_the_json_line_or_nothing() {
        let answer = Answer::read(
            "noise\n{\"result\":\"upgraded\",\"code\":11,\"version\":\"0.15.0\",\
             \"previous\":\"0.14.0\",\"installed\":\"0.15.0\",\"path\":null,\
             \"same_bytes\":null,\"message\":\"m\"}\n",
        );
        assert_eq!(answer.previous.as_deref(), Some("0.14.0"));
        assert_eq!(answer.path, None);
        for broken in ["", "{\"result\":", "Killed"] {
            assert_eq!(Answer::read(broken).version, None, "{broken:?}");
        }
    }

    /// 21 and 22 leave the Wabe to another: whether that is good enough
    /// depends on the one that is there, and the line says so.
    #[test]
    fn a_wabe_left_to_another_counts_only_if_new_enough() {
        for code in [PACKAGE, FOREIGN] {
            let fine = outcome(code, &Answer::default(), "0.15.0", true);
            assert!(fine.usable && !fine.line.contains("needs"), "{}", fine.line);
            let old = outcome(code, &Answer::default(), "0.15.0", false);
            assert!(
                !old.usable && old.line.contains("imkr needs 0.8.0"),
                "{}",
                old.line
            );
        }
    }
}
