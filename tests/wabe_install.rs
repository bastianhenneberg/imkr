//! An install or upgrade of imkr says how the machine's Wabe stands (#11837):
//! there and new enough, too old for protocol 2, or missing. It installs and
//! upgrades no Wabe and never fails because of it. `imkr wabe install` does,
//! through the Wabe's own `install.sh` (#11838).
//!
//! Each world has its own HOME, PATH, XDG folders and D-Bus addresses, a fake
//! `curl` that serves this build as the release, a fake `systemctl`, and fake
//! `wabe` programs and bundles: the real Wabe of the machine and its service
//! are never asked.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// The tag the fake release carries: another version than this build, so
/// `imkr upgrade` replaces its binary.
const NEWER: &str = "v99.0.0";

struct World {
    root: PathBuf,
    run: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-wabe-install-{name}-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-wi-{name}-{id}"));
        for dir in [&root, &run] {
            let _ = std::fs::remove_dir_all(dir);
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        for dir in ["home", "bin", "tmp", "release"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        let world = World { root, run };
        world.script("notify-send", "exit 0");
        world.script("systemctl", "exit 0");
        // This build as the release: a link to the archive the worlds share.
        std::fs::hard_link(Shared::archive(), world.root.join("release/imkr.tar.gz")).unwrap();
        world.serve_release(NEWER);
        // The fakes resolve before any imkr starts.
        let found = world.sh("command -v notify-send; command -v curl; command -v systemctl");
        let found = String::from_utf8_lossy(&found.stdout);
        let bin = world.root.join("bin");
        assert_eq!(
            found.lines().collect::<Vec<_>>(),
            [
                bin.join("notify-send").display().to_string(),
                bin.join("curl").display().to_string(),
                bin.join("systemctl").display().to_string()
            ],
            "the fakes do not come first on the PATH"
        );
        world
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn path(&self) -> String {
        format!("{}:/usr/bin:/bin", self.root.join("bin").display())
    }

    /// The whole environment of this world's processes.
    fn env(&self) -> Vec<(&'static str, String)> {
        let at = |p: PathBuf| p.display().to_string();
        vec![
            ("PATH", self.path()),
            ("HOME", at(self.home())),
            ("SHELL", "/bin/sh".to_owned()),
            ("TMPDIR", at(self.root.join("tmp"))),
            ("XDG_STATE_HOME", at(self.root.join("state"))),
            ("XDG_CONFIG_HOME", at(self.root.join("xdg-config"))),
            ("XDG_DATA_HOME", at(self.root.join("xdg-data"))),
            ("XDG_RUNTIME_DIR", at(self.run.clone())),
            ("IMKR_CONFIG", at(self.root.join("config.toml"))),
            ("IMKR_HOSTNAME", "testhost".to_owned()),
            (
                "DBUS_SESSION_BUS_ADDRESS",
                "unix:path=/nonexistent".to_owned(),
            ),
            (
                "DBUS_SYSTEM_BUS_ADDRESS",
                "unix:path=/nonexistent".to_owned(),
            ),
        ]
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let file = self.root.join("bin").join(name);
        write_program(&file, body);
        file
    }

    /// The fake release: `release/imkr.tar.gz`, its checksum, the
    /// repository's install.sh, and `tag` as the latest release.
    fn serve_release(&self, tag: &str) {
        let release = self.root.join("release");
        let install = Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh");
        std::fs::copy(install, release.join("install.sh")).unwrap();
        let archive = release.join("imkr.tar.gz");
        self.script(
            "curl",
            &format!(
                r#"out=""; url=""; write=""
while [ $# -gt 0 ]; do
	case $1 in
	-o) out=$2; shift ;;
	-w) write=$2; shift ;;
	--version) echo "curl (fake)"; exit 0 ;;
	-*) ;;
	*) url=$1 ;;
	esac
	shift
done
echo "$url" >> '{log}'
case $url in
https://api.github.com/*/releases/latest)
	printf '{{"tag_name": "{tag}"}}\n'
	exit 0 ;;
*/releases/latest)
	[ -n "$write" ] && printf '%s' "https://github.com/bastianhenneberg/imkr/releases/tag/{tag}"
	exit 0 ;;
*/install.sh) from='{install}' ;;
*/wabe-v*/imkr-wabe-*.tar.gz) from='{release}/bundle.tar.gz' ;;
*.tar.gz.sha256)
	name=${{url##*/}}; name=${{name%.sha256}}
	sum=$( (sha256sum '{archive}' 2>/dev/null || shasum -a 256 '{archive}') | cut -d' ' -f1)
	printf '%s  %s\n' "$sum" "$name" > '{release}/sum'
	from='{release}/sum' ;;
*.tar.gz) from='{archive}' ;;
*) exit 22 ;;
esac
if [ -n "$out" ]; then cp "$from" "$out"; else cat "$from"; fi"#,
                log = self.root.join("curl.log").display(),
                install = release.join("install.sh").display(),
                archive = archive.display(),
                release = release.display(),
            ),
        );
    }

    /// A fake `wabe` at `file` that says `version` and notes each call.
    fn wabe_at(&self, file: &Path, version: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        write_program(
            file,
            &format!(
                "echo \"$*\" >> '{}'\n[ \"$1\" = --version ] && echo 'wabe {version}'\nexit 0",
                self.root.join("wabe-asked").display()
            ),
        );
    }

    /// What the fake Wabes were asked.
    fn wabe_asked(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("wabe-asked"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn sh(&self, script: &str) -> Output {
        Command::new("/bin/sh")
            .args(["-c", script])
            .env_clear()
            .envs(self.env())
            .output()
            .unwrap()
    }

    fn imkr(&self, imkr: &Path, args: &[&str]) -> Output {
        Command::new(imkr)
            .args(args)
            .env_clear()
            .envs(self.env())
            .output()
            .unwrap()
    }

    /// install.sh as the README runs it, into `~/.local`.
    fn install(&self) -> Output {
        self.sh(&format!(
            "IMKR_VERSION={NEWER} sh '{}'",
            self.root.join("release/install.sh").display()
        ))
    }

    /// An imkr of its own in `~/.local/bin`, as an install leaves it.
    fn installed_imkr(&self) -> PathBuf {
        let imkr = self.home().join(".local/bin/imkr");
        std::fs::create_dir_all(imkr.parent().unwrap()).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_imkr"), &imkr).unwrap();
        imkr
    }
}

/// This build packed as a release, made once for the worlds of this test
/// process (packing the debug binary takes seconds) and removed with the
/// last of them.
struct Shared;

static SHARED: std::sync::Mutex<(usize, Option<PathBuf>)> = std::sync::Mutex::new((0, None));

impl Shared {
    fn archive() -> PathBuf {
        let mut shared = SHARED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        shared.0 += 1;
        if let Some(archive) = &shared.1 {
            return archive.clone();
        }
        let dir =
            std::env::temp_dir().join(format!("imkr-wabe-install-release-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_imkr"), dir.join("imkr")).unwrap();
        let archive = dir.join("imkr.tar.gz");
        let tar = Command::new("/bin/sh")
            .arg("-c")
            .arg("tar -cf - -C \"$1\" imkr | gzip -1 > \"$2\"")
            .arg("sh")
            .arg(&dir)
            .arg(&archive)
            .output()
            .unwrap();
        assert!(tar.status.success(), "{}", said(&tar));
        let _ = std::fs::remove_file(dir.join("imkr"));
        shared.1 = Some(archive.clone());
        archive
    }

    fn release() {
        let mut shared = SHARED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        shared.0 = shared.0.saturating_sub(1);
        if shared.0 == 0
            && let Some(archive) = shared.1.take()
        {
            let _ = std::fs::remove_dir_all(archive.parent().unwrap());
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
        Shared::release();
    }
}

fn write_program(file: &Path, body: &str) {
    // A new file each time, written whole before it is made executable.
    let staged = file.with_extension("new");
    std::fs::write(&staged, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&staged, file).unwrap();
}

fn said(output: &Output) -> String {
    format!(
        "exit {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The one `wabe:` line of `text`.
fn wabe_line(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text);
    let lines: Vec<_> = text.lines().filter(|l| l.starts_with("wabe:")).collect();
    assert_eq!(lines.len(), 1, "not one wabe: line in {text:?}");
    lines[0].to_owned()
}

/// Whether the Wabe has a bundle for this system.
const OFFERED: bool = cfg!(all(target_os = "linux", target_arch = "x86_64"));

fn none_here() -> &'static str {
    if cfg!(target_os = "macos") {
        "wabe: none here, the Wabe does not run on macOS yet; imkr runs without it"
    } else if !OFFERED {
        "wabe: none here, the Wabe is not offered for this processor yet; imkr runs without it"
    } else {
        "wabe: none here; imkr runs without it, its agents are not reported \
         until a Wabe 0.8.0 or later is set up; `imkr wabe install` sets it up"
    }
}

const OLD: &str = if OFFERED {
    "wabe: 0.7.4 (~/.local/bin/wabe) is older than the 0.8.0 imkr needs; \
     imkr's agents are not reported to it until the Wabe is upgraded; \
     `imkr wabe install` sets it up"
} else {
    "wabe: 0.7.4 (~/.local/bin/wabe) is older than the 0.8.0 imkr needs; \
     imkr's agents are not reported to it until the Wabe is upgraded"
};

#[test]
fn imkr_wabe_tells_missing_old_and_new_enough() {
    let world = World::new("check");
    let imkr = Path::new(env!("CARGO_BIN_EXE_imkr"));

    let missing = world.imkr(imkr, &["wabe"]);
    assert_eq!(missing.status.code(), Some(1), "{}", said(&missing));
    assert_eq!(wabe_line(&missing.stdout), none_here());

    // In ~/.local/bin, which is not on this PATH: found all the same.
    let local = world.home().join(".local/bin/wabe");
    world.wabe_at(&local, "0.7.4");
    let old = world.imkr(imkr, &["wabe"]);
    assert_eq!(old.status.code(), Some(1), "{}", said(&old));
    assert_eq!(wabe_line(&old.stdout), OLD);

    // The one on the PATH comes first.
    world.wabe_at(&world.root.join("bin/wabe"), "0.8.0");
    let fine = world.imkr(imkr, &["wabe"]);
    assert_eq!(fine.status.code(), Some(0), "{}", said(&fine));
    assert_eq!(
        wabe_line(&fine.stdout),
        format!(
            "wabe: 0.8.0 ({}), new enough for imkr",
            world.root.join("bin/wabe").display()
        )
    );
    world.wabe_at(&world.root.join("bin/wabe"), "0.10.2");
    let later = world.imkr(imkr, &["wabe"]);
    assert_eq!(later.status.code(), Some(0), "{}", said(&later));

    // Asked for its version, nothing else.
    assert!(
        world.wabe_asked().iter().all(|asked| asked == "--version"),
        "{:?}",
        world.wabe_asked()
    );
}

#[test]
fn a_wabe_that_hangs_costs_the_limit_and_no_more() {
    let world = World::new("hangs");
    world.script("wabe", "exec sleep 60");
    let start = Instant::now();
    let out = world.imkr(Path::new(env!("CARGO_BIN_EXE_imkr")), &["wabe"]);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    let line = wabe_line(&out.stdout);
    assert!(
        line.contains("did not say its version (no answer within 3s)"),
        "{line}"
    );
}

#[test]
fn install_sh_says_how_the_wabe_stands_and_installs_anyway() {
    let world = World::new("installsh");
    let imkr = world.home().join(".local/bin/imkr");

    let missing = world.install();
    assert!(missing.status.success(), "{}", said(&missing));
    assert!(imkr.is_file(), "no imkr installed: {}", said(&missing));
    assert_eq!(wabe_line(&missing.stderr), none_here());

    let wabe = world.home().join(".local/bin/wabe");
    world.wabe_at(&wabe, "0.7.4");
    let old = world.install();
    assert!(old.status.success(), "{}", said(&old));
    assert_eq!(wabe_line(&old.stderr), OLD);

    // A Wabe new enough stays as it was.
    world.wabe_at(&wabe, "0.8.0");
    let before = (
        std::fs::read(&wabe).unwrap(),
        std::fs::metadata(&wabe).unwrap().modified().unwrap(),
    );
    let fine = world.install();
    assert!(fine.status.success(), "{}", said(&fine));
    assert_eq!(
        wabe_line(&fine.stderr),
        "wabe: 0.8.0 (~/.local/bin/wabe), new enough for imkr"
    );
    let after = (
        std::fs::read(&wabe).unwrap(),
        std::fs::metadata(&wabe).unwrap().modified().unwrap(),
    );
    assert_eq!(before, after, "the Wabe was changed");
    assert!(
        world.wabe_asked().iter().all(|asked| asked == "--version"),
        "{:?}",
        world.wabe_asked()
    );
}

#[test]
fn install_sh_of_a_release_without_the_check_says_nothing_of_it() {
    let world = World::new("oldrelease");
    // A release before `imkr wabe`: it fails on the unknown command.
    let release = world.root.join("release");
    write_program(
        &release.join("imkr"),
        "[ \"$1\" = version ] && { echo 'imkr 0.21.220'; exit 0; }\n\
         echo 'imkr: unknown arguments' >&2\nexit 1",
    );
    // A file of its own, not the shared one the link points at.
    std::fs::remove_file(release.join("imkr.tar.gz")).unwrap();
    let tar = Command::new("tar")
        .arg("-czf")
        .arg(release.join("imkr.tar.gz"))
        .arg("-C")
        .arg(&release)
        .arg("imkr")
        .output()
        .unwrap();
    assert!(tar.status.success(), "{}", said(&tar));
    let out = world.install();
    assert!(out.status.success(), "{}", said(&out));
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("installed imkr 0.21.220"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("wabe")), "{text}");
    assert!(!text.contains("unknown arguments"), "{text}");
}

#[test]
fn imkr_upgrade_says_how_the_wabe_stands() {
    let world = World::new("upgrade");
    let imkr = world.installed_imkr();
    world.wabe_at(&world.home().join(".local/bin/wabe"), "0.7.4");

    let upgraded = world.imkr(&imkr, &["upgrade"]);
    assert!(upgraded.status.success(), "{}", said(&upgraded));
    let text = String::from_utf8_lossy(&upgraded.stdout);
    assert!(
        text.contains(&format!("-> {}", &NEWER[1..])),
        "no upgrade: {}",
        said(&upgraded)
    );
    assert_eq!(wabe_line(&upgraded.stdout), OLD);

    // Already the latest: said all the same, by this binary.
    world.serve_release(&format!("v{}", env!("CARGO_PKG_VERSION")));
    let current = world.imkr(&imkr, &["upgrade"]);
    assert!(current.status.success(), "{}", said(&current));
    assert!(
        String::from_utf8_lossy(&current.stdout).contains("already the latest"),
        "{}",
        said(&current)
    );
    assert_eq!(wabe_line(&current.stdout), OLD);
}

/// Lets `here` reach `there` as the machine `bare`.
fn reach(here: &World, there: &World) {
    // `ssh` here runs the remote command (its last word) in `there`'s world,
    // whose login shell keeps the world's PATH: macOS's /etc/profile puts
    // /usr/bin first, and the real curl fetched the real release.
    let shell = there.script(
        "login-sh",
        "[ \"$1\" = -lc ] && shift\nexec /bin/sh -c \"$1\"",
    );
    let vars: Vec<String> = there
        .env()
        .into_iter()
        .map(|(key, value)| match key {
            "SHELL" => format!("'SHELL={}'", shell.display()),
            _ => format!("'{key}={value}'"),
        })
        .collect();
    here.script(
        "ssh",
        &format!(
            "for last; do :; done\nexec /usr/bin/env -i {} /bin/sh -c \"$last\"",
            vars.join(" ")
        ),
    );
}

#[test]
fn hosts_sync_shows_the_wabe_of_each_machine() {
    let here = World::new("synchere");
    let there = World::new("syncthere");
    std::fs::write(
        here.root.join("config.toml"),
        "notifications = \"off\"\nhosts = [\"bare\"]\n",
    )
    .unwrap();
    reach(&here, &there);
    let imkr = Path::new(env!("CARGO_BIN_EXE_imkr"));

    // No imkr there yet: installed through install.sh.
    let first = here.imkr(imkr, &["hosts", "sync"]);
    let text = String::from_utf8_lossy(&first.stdout);
    let line = text
        .lines()
        .find(|line| line.starts_with("bare") && line.contains("installed"))
        .unwrap_or_else(|| panic!("no install line: {}", said(&first)));
    assert!(
        line.ends_with(&format!("installed the latest release; {}", none_here())),
        "{line}"
    );
    assert!(there.home().join(".local/bin/imkr").is_file());
    let served = || std::fs::read_to_string(there.root.join("curl.log")).unwrap_or_default();
    assert!(
        served().contains("/install.sh"),
        "not this release: {}",
        served()
    );

    // imkr there now: upgraded, and the Wabe it finds there is told.
    there.wabe_at(&there.home().join(".local/bin/wabe"), "0.8.0");
    let second = here.imkr(imkr, &["hosts", "sync"]);
    let text = String::from_utf8_lossy(&second.stdout);
    let line = text
        .lines()
        .find(|line| line.starts_with("bare") && line.contains("wabe:"))
        .unwrap_or_else(|| panic!("no wabe line: {}", said(&second)));
    assert!(
        line.contains("wabe: 0.8.0 (~/.local/bin/wabe), new enough for imkr"),
        "{line}"
    );
    assert!(
        served().contains(".tar.gz.sha256"),
        "not this release: {}",
        served()
    );
}

/// On a system without a bundle nothing is downloaded.
#[test]
#[cfg(target_os = "macos")]
fn wabe_install_says_where_there_is_none() {
    let world = World::new("nosystem");
    let out = world.imkr(Path::new(env!("CARGO_BIN_EXE_imkr")), &["wabe", "install"]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert_eq!(
        wabe_line(&out.stdout),
        "wabe: none to install, the Wabe does not run on macOS yet; imkr runs without it"
    );
    assert!(!world.root.join("curl.log").exists());
}

/// `imkr wabe install`, where the Wabe has a bundle.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod install {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    /// The version `wabe.pin` names.
    fn pinned() -> &'static str {
        include_str!("../wabe.pin")
            .lines()
            .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
            .unwrap()
    }

    /// The answer of an `install.sh` as the Wabe's docs give it.
    fn answer(previous: &str, installed: &str, path: &str) -> String {
        let text = |t: &str| {
            if t.is_empty() {
                "null".to_owned()
            } else {
                format!("\"{t}\"")
            }
        };
        format!(
            r#"{{"result":"x","code":0,"version":"0.15.0","previous":{},"installed":{},"path":{},"same_bytes":null,"message":"why it is so"}}"#,
            text(previous),
            text(installed),
            text(path)
        )
    }

    impl World {
        /// A bundle whose `install.sh` notes how it was called and with what
        /// beside it, prints `json` and ends with `code`.
        fn serve_bundle(&self, code: i32, json: &str) {
            self.serve_bundle_that(
                &format!("echo 'words for people' >&2\nprintf '%s\\n' '{json}'"),
                code,
            );
        }

        /// The same with `body` as what its `install.sh` does.
        fn serve_bundle_that(&self, body: &str, code: i32) {
            let dir = self.root.join("bundle");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("wabe"), "the program").unwrap();
            std::fs::write(
                dir.join("install.sh"),
                format!(
                    "#!/bin/bash\n\
                     echo \"$* lang=$WABE_LANG\" >> '{log}'\n\
                     [ -x \"$2/wabe\" ] && [ -f \"$2/wabe.sha256\" ] || exit 99\n\
                     {body}\n\
                     exit {code}\n",
                    log = self.root.join("install.log").display()
                ),
            )
            .unwrap();
            let tar = Command::new("tar")
                .arg("-czf")
                .arg(self.root.join("release/bundle.tar.gz"))
                .arg("-C")
                .arg(&dir)
                .args(["wabe", "install.sh"])
                .output()
                .unwrap();
            assert!(tar.status.success(), "{}", said(&tar));
        }

        /// Takes every file for the pinned one: the bundles here are not
        /// the Wabe. The sums themselves are tested with the real tool.
        fn believe_sums(&self) {
            self.script("sha256sum", "exit 0");
        }

        fn install_wabe(&self) -> Output {
            self.imkr(Path::new(env!("CARGO_BIN_EXE_imkr")), &["wabe", "install"])
        }

        /// How the bundle's `install.sh` was called, one line each time.
        fn installs(&self) -> Vec<String> {
            std::fs::read_to_string(self.root.join("install.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn asked_for_a_bundle(&self) -> bool {
            std::fs::read_to_string(self.root.join("curl.log"))
                .unwrap_or_default()
                .contains("imkr-wabe-")
        }

        fn bundle_dir(&self) -> PathBuf {
            self.root.join("state/imkr/wabe/bundle")
        }
    }

    #[test]
    fn each_exit_code_has_its_line_and_exit() {
        let world = World::new("codes");
        world.believe_sums();
        let theirs = world.root.join("theirs/wabe");
        world.wabe_at(&theirs, "0.9.0");
        let theirs = theirs.display().to_string();
        let imkr = env!("CARGO_BIN_EXE_imkr");
        for (code, json, exit, line) in [
            (
                0,
                answer("0.15.0", "0.15.0", ""),
                0,
                "0.15.0 is installed and answers".to_owned(),
            ),
            (
                10,
                answer("", "0.15.0", ""),
                0,
                format!(
                    "0.15.0 installed; it takes imkr's reports once you allow it, in a \
                     terminal: ~/.local/bin/wabe reporter add imkr --exe {imkr}"
                ),
            ),
            (
                11,
                answer("0.7.4", "0.15.0", ""),
                0,
                "upgraded from 0.7.4 to 0.15.0".to_owned(),
            ),
            (
                11,
                answer("0.15.0", "0.15.0", ""),
                0,
                "0.15.0 runs now, its service was still an older one".to_owned(),
            ),
            (
                13,
                answer("0.15.0", "0.15.0", ""),
                1,
                "0.15.0 is installed but does not answer, see: journalctl --user -u wabe"
                    .to_owned(),
            ),
            (
                14,
                answer("0.16.0", "0.16.0", ""),
                0,
                format!(
                    "one newer than the {} imkr brings is here, left as it is",
                    pinned()
                ),
            ),
            (
                15,
                answer("", "", ""),
                1,
                "another install of it is running, try again when that is done".to_owned(),
            ),
            (
                20,
                answer("", "", ""),
                1,
                "nothing installed, that needs a systemd user session and there is none in \
                 this login; imkr runs without it"
                    .to_owned(),
            ),
            (
                21,
                answer("", "", ""),
                1,
                "it belongs to pacman here, upgrade it there; imkr needs 0.8.0 or later".to_owned(),
            ),
            // Neither on the PATH nor in ~/.local/bin: asked where it is.
            (
                22,
                answer("", "", &theirs),
                0,
                format!("another one is here ({theirs}), left as it is"),
            ),
            (
                1,
                answer("", "", ""),
                1,
                "not installed: why it is so".to_owned(),
            ),
            // No answer, or half of one: the code alone decides.
            (
                10,
                "{\"result\":".to_owned(),
                0,
                format!(
                    "{} installed; it takes imkr's reports once you allow it, in a \
                     terminal: ~/.local/bin/wabe reporter add imkr --exe {imkr}",
                    pinned()
                ),
            ),
            (
                77,
                String::new(),
                1,
                "not installed: its install.sh ended with 77".to_owned(),
            ),
        ] {
            world.serve_bundle(code, &json);
            let out = world.install_wabe();
            assert_eq!(wabe_line(&out.stdout), format!("wabe: {line}"), "{code}");
            assert_eq!(out.status.code(), Some(exit), "{code}: {}", said(&out));
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("words for people"),
                "{code}: {}",
                said(&out)
            );
        }
    }

    /// From its own folder, waiting for others, and never the ways that are
    /// for people; what a run that was cut off left is cleared first.
    #[test]
    fn the_bundles_own_script_is_called_and_nothing_stays() {
        let world = World::new("call");
        world.believe_sums();
        world.serve_bundle(10, &answer("", "0.15.0", ""));
        let bundle = world.bundle_dir();
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(bundle.join("wabe"), "left over").unwrap();
        let out = world.install_wabe();
        assert!(out.status.success(), "{}", said(&out));
        assert_eq!(
            world.installs(),
            [format!("--from {} --wait 60 lang=en", bundle.display())]
        );
        assert!(!bundle.exists());
        let mode = std::fs::metadata(bundle.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        let asked = std::fs::read_to_string(world.root.join("curl.log")).unwrap();
        assert_eq!(
            asked.trim(),
            format!(
                "https://github.com/bastianhenneberg/imkr/releases/download/\
                 wabe-v{0}/imkr-wabe-{0}-x86_64-linux.tar.gz",
                pinned()
            )
        );
    }

    /// Killed or hung up halfway, imkr leaves the script running to its end
    /// in a session of its own, and no second install starts beside it.
    #[test]
    fn the_script_outlives_a_killed_imkr_and_keeps_the_lock() {
        let world = World::new("killed");
        world.believe_sums();
        let (started, go) = (world.root.join("started"), world.root.join("go"));
        world.serve_bundle_that(
            &format!(
                "read -r _ _ _ _ _ session _ < /proc/$$/stat\n\
                 [ \"$session\" = $$ ] && echo own > '{started}.new' || echo shared > '{started}.new'\n\
                 mv '{started}.new' '{started}'\n\
                 for _ in $(seq 300); do [ -e '{go}' ] && break; sleep 0.1; done",
                started = started.display(),
                go = go.display()
            ),
            10,
        );
        let mut first = Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(["wabe", "install"])
            .env_clear()
            .envs(world.env())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while !started.exists() {
            assert!(Instant::now() < until, "the script did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        first.kill().unwrap();
        first.wait().unwrap();
        assert_eq!(std::fs::read_to_string(&started).unwrap(), "own\n");

        let second = world.install_wabe();
        assert!(
            wabe_line(&second.stdout).contains("another install of it is running"),
            "{}",
            said(&second)
        );
        assert!(world.bundle_dir().join("wabe").exists());

        std::fs::write(&go, "").unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let third = world.install_wabe();
            if third.status.success() {
                break;
            }
            assert!(Instant::now() < until, "{}", said(&third));
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(world.installs().len(), 2);
    }

    #[test]
    fn a_bundle_other_than_pinned_never_runs() {
        let world = World::new("swapped");
        world.serve_bundle(10, &answer("", "0.15.0", ""));
        let out = world.install_wabe();
        assert_eq!(out.status.code(), Some(1), "{}", said(&out));
        assert_eq!(
            wabe_line(&out.stdout),
            "wabe: not installed: the downloaded bundle is not the Wabe this imkr was \
             built for; nothing of it ran"
        );
        assert_eq!(world.installs(), Vec::<String>::new());
        assert!(!world.bundle_dir().exists());
    }

    #[test]
    fn a_bundle_that_is_not_there_is_said() {
        let world = World::new("nobundle");
        let out = world.install_wabe();
        assert_eq!(out.status.code(), Some(1), "{}", said(&out));
        let line = wabe_line(&out.stdout);
        assert!(line.contains("could not download https://"), "{line}");
    }

    #[test]
    fn without_a_systemd_session_nothing_is_downloaded() {
        let world = World::new("nosystemd");
        world.script("systemctl", "exit 1");
        world.serve_bundle(10, &answer("", "0.15.0", ""));
        let out = world.install_wabe();
        assert_eq!(out.status.code(), Some(1), "{}", said(&out));
        assert!(
            wabe_line(&out.stdout).contains("needs a systemd user session"),
            "{}",
            said(&out)
        );
        assert!(!world.asked_for_a_bundle());
    }

    #[test]
    fn a_second_install_at_the_same_time_is_turned_away() {
        let world = World::new("busy");
        world.serve_bundle(10, &answer("", "0.15.0", ""));
        let dir = world.bundle_dir().parent().unwrap().to_owned();
        std::fs::create_dir_all(&dir).unwrap();
        let held = std::fs::File::create(dir.join("lock")).unwrap();
        held.lock().unwrap();
        let out = world.install_wabe();
        assert_eq!(out.status.code(), Some(1), "{}", said(&out));
        assert!(
            wabe_line(&out.stdout).contains("another install of it is running"),
            "{}",
            said(&out)
        );
        assert!(!world.asked_for_a_bundle());
    }

    /// `sudo` may leave HOME as it was: root's files would end up there.
    #[test]
    fn in_the_home_of_another_user_nothing_happens() {
        use std::os::unix::fs::MetadataExt;
        let world = World::new("sudo");
        if std::fs::metadata(&world.root).unwrap().uid() == 0 {
            return; // Run as root, which `/` belongs to.
        }
        world.serve_bundle(10, &answer("", "0.15.0", ""));
        // That user's programs do not run as root either.
        world.wabe_at(&world.root.join("bin/wabe"), "0.7.4");
        let out = Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(["wabe", "install"])
            .env_clear()
            .envs(world.env())
            .env("HOME", "/")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{}", said(&out));
        assert!(
            wabe_line(&out.stdout).contains("belongs to another user"),
            "{}",
            said(&out)
        );
        assert!(!world.asked_for_a_bundle());
        assert_eq!(world.wabe_asked(), Vec::<String>::new());
    }

    /// As new as the pinned one and answering: nothing to do. Installed but
    /// silent: its `install.sh` starts it or says why not.
    #[test]
    fn a_wabe_that_answers_is_left_alone_and_a_silent_one_is_not() {
        let world = World::new("answers");
        world.believe_sums();
        world.serve_bundle(0, &answer("0.15.0", "0.15.0", ""));
        world.wabe_at(&world.home().join(".local/bin/wabe"), pinned());

        let silent = world.install_wabe();
        assert!(silent.status.success(), "{}", said(&silent));
        assert_eq!(world.installs().len(), 1);

        let dir = world.run.join("wabe");
        std::fs::create_dir_all(&dir).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(dir.join("wabe.sock")).unwrap();
        let daemon = std::thread::spawn(move || {
            let (stream, _) = socket.accept().unwrap();
            let mut hello = String::new();
            BufReader::new(&stream).read_line(&mut hello).unwrap();
            (&stream)
                .write_all(b"{\"wabe\":2,\"daemon\":\"0.15.0\"}\n")
                .unwrap();
            hello
        });
        let answering = world.install_wabe();
        assert!(answering.status.success(), "{}", said(&answering));
        assert_eq!(
            wabe_line(&answering.stdout),
            format!(
                "wabe: {} (~/.local/bin/wabe) is here and answers, nothing to install",
                pinned()
            )
        );
        assert!(daemon.join().unwrap().contains("\"imkr\""));
        assert_eq!(world.installs().len(), 1, "installed again");
    }

    /// The program is the pinned one, but the service still runs an older
    /// one that speaks protocol 2: `install.sh` restarts it (11).
    #[test]
    fn an_older_service_behind_the_pinned_program_is_not_called_answering() {
        let world = World::new("oldservice");
        world.believe_sums();
        world.serve_bundle(11, &answer("0.15.0", "0.15.0", ""));
        world.wabe_at(&world.home().join(".local/bin/wabe"), pinned());
        let dir = world.run.join("wabe");
        std::fs::create_dir_all(&dir).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(dir.join("wabe.sock")).unwrap();
        std::thread::spawn(move || {
            for stream in socket.incoming() {
                let stream = stream.unwrap();
                let mut hello = String::new();
                let _ = BufReader::new(&stream).read_line(&mut hello);
                let _ = (&stream).write_all(b"{\"wabe\":2,\"daemon\":\"0.9.0\"}\n");
            }
        });
        let out = world.install_wabe();
        assert_eq!(world.installs().len(), 1, "{}", said(&out));
    }

    /// Without a systemd session a Wabe that is there is not "none": the
    /// line names it, whether imkr sees that or only `install.sh` does.
    #[test]
    fn without_a_systemd_session_a_wabe_that_is_there_is_not_denied() {
        let world = World::new("thereall");
        world.believe_sums();
        world.serve_bundle(20, &answer("", "", ""));
        for systemctl in ["exit 1", "exit 0"] {
            world.script("systemctl", systemctl);
            for (version, exit, stays) in [
                ("0.9.0", 0, "stays as it is"),
                ("0.7.4", 1, "stays as it is, imkr needs 0.8.0 or later"),
            ] {
                world.wabe_at(&world.home().join(".local/bin/wabe"), version);
                let out = world.install_wabe();
                assert_eq!(
                    wabe_line(&out.stdout),
                    format!(
                        "wabe: nothing installed, that needs a systemd user session and there is \
                         none in this login; {version} (~/.local/bin/wabe) {stays}"
                    )
                );
                assert_eq!(out.status.code(), Some(exit), "{}", said(&out));
            }
        }
        assert_eq!(world.installs().len(), 2, "only with a session");
    }

    /// The comparison that guards the upload takes no pin it cannot read,
    /// whichever of the two sums is mistyped and how.
    #[test]
    fn the_bundle_script_refuses_a_pin_with_a_broken_sum() {
        let world = World::new("brokenpin");
        // tar asks for it by name, and not every machine has it.
        world.script("zstd", "exec gzip \"$@\"");
        let body = r#"set -eu
mkdir -p repo/.github/scripts wabe/packaging wabe/dist pk/x; cp "$SCRIPT" repo/.github/scripts/
cd wabe; git init -q .; echo script > packaging/install.sh; touch LICENSE-MIT LICENSE-APACHE
git add -A; git -c user.name=t -c user.email=t@t commit -qm x; commit=$(git rev-parse HEAD); cd ..
echo program > pk/x/wabe; echo x > pk/x/REVISION
tar --zstd -cf "wabe/dist/wabe-$(echo "$commit" | cut -c1-12).tar.zst" -C pk x
program=$(sha256sum < pk/x/wabe | cut -d' ' -f1)
script=$(sha256sum < wabe/packaging/install.sh | cut -d' ' -f1)
pack() {
	printf 'version = "1.0.0"\ncommit = "%s"\n%s\n%s\n' "$commit" "$2" "$3" > repo/wabe.pin
	if bash repo/.github/scripts/wabe-bundle.sh pack wabe out >&2; then echo "$1 packed"; else echo "$1 refused"; fi
}
w="wabe = \"$program\""; i="install_sh = \"$script\""
pack right "$w" "$i"
pack short-script "$w" "install_sh = \"${script%?}\""
pack short-wabe "wabe = \"${program%?}\"" "$i"
pack no-blanks "$w" "install_sh=\"$script\""
pack comment "$w # the program" "$i"
pack wrong "$w" "install_sh = \"$program\"""#;
        let out = Command::new("/bin/sh")
            .args(["-c", body])
            .current_dir(world.root.join("tmp"))
            .env_clear()
            .envs(world.env())
            .env(
                "SCRIPT",
                Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/scripts/wabe-bundle.sh"),
            )
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", said(&out));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "right packed\nshort-script refused\nshort-wabe refused\nno-blanks refused\n\
             comment refused\nwrong refused\n",
            "{}",
            said(&out)
        );
    }

    /// Only with `--wabe`; the row then shows what became of it, also when
    /// it failed, and the sync goes on.
    #[test]
    fn hosts_sync_installs_the_wabe_only_when_told_to() {
        let here = World::new("wabehere");
        let there = World::new("wabethere");
        std::fs::write(
            here.root.join("config.toml"),
            "notifications = \"off\"\nhosts = [\"bare\"]\n",
        )
        .unwrap();
        reach(&here, &there);
        there.believe_sums();
        there.installed_imkr();
        there.serve_release(&format!("v{}", env!("CARGO_PKG_VERSION")));
        there.serve_bundle(11, &answer("0.7.4", "0.15.0", ""));
        let imkr = Path::new(env!("CARGO_BIN_EXE_imkr"));
        let row = |out: &Output| {
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.lines()
                .find(|line| line.starts_with("bare") && line.contains("wabe:"))
                .unwrap_or_else(|| panic!("no wabe line: {}", said(out)))
                .to_owned()
        };

        let plain = here.imkr(imkr, &["hosts", "sync"]);
        assert!(row(&plain).ends_with(none_here()), "{}", said(&plain));
        assert_eq!(there.installs(), Vec::<String>::new());

        let told = here.imkr(imkr, &["hosts", "sync", "--wabe"]);
        assert!(
            row(&told).ends_with("already the latest release; wabe: upgraded from 0.7.4 to 0.15.0"),
            "{}",
            said(&told)
        );
        assert_eq!(there.installs().len(), 1);

        there.serve_bundle(13, &answer("0.15.0", "0.15.0", ""));
        let silent = here.imkr(imkr, &["hosts", "sync", "--wabe"]);
        assert!(
            row(&silent).contains("wabe: 0.15.0 is installed but does not answer"),
            "{}",
            said(&silent)
        );
        assert_eq!(
            silent.status.code(),
            plain.status.code(),
            "{}",
            said(&silent)
        );
        assert!(here.installs().is_empty(), "installed on this machine");

        // An imkr there from before `wabe install`: its error, not its help.
        there.script(
            "imkr-before",
            "echo 'Error: unknown arguments: wabe install' >&2; echo >&2; echo 'Usage: all of it' >&2; exit 1",
        );
        let now = there.home().join(".local/bin/imkr");
        let real = there.home().join("imkr-real");
        std::fs::rename(&now, &real).unwrap();
        write_program(
            &now,
            &format!(
                "case \"$*\" in *'wabe install'*) exec '{}' ;; esac\nexec '{}' \"$@\"",
                there.root.join("bin/imkr-before").display(),
                real.display()
            ),
        );
        let older = here.imkr(imkr, &["hosts", "sync", "--wabe"]);
        assert!(
            row(&older).ends_with("wabe: not installed: Error: unknown arguments: wabe install"),
            "{}",
            said(&older)
        );
        assert!(
            !said(&older).contains("Usage: all of it"),
            "{}",
            said(&older)
        );
    }

    #[test]
    fn an_install_script_that_is_killed_is_called_that() {
        let world = World::new("sigkill");
        world.believe_sums();
        world.serve_bundle_that("kill -9 $$", 0);
        let out = world.install_wabe();
        assert_eq!(
            wabe_line(&out.stdout),
            "wabe: not installed: its install.sh was killed before its end"
        );
        assert_eq!(out.status.code(), Some(1));
    }

    /// The sums are checked in their folder, and a state folder given as a
    /// relative path is found from there too. What bash would run before the
    /// script does not run.
    #[test]
    fn a_relative_state_folder_and_a_bash_env_do_no_harm() {
        let world = World::new("relative");
        world.script("sha256sum", "[ -f \"$2\" ]");
        world.serve_bundle(10, &answer("", "0.15.0", ""));
        let before = world.root.join("before.sh");
        std::fs::write(
            &before,
            format!("touch '{}'", world.root.join("ran").display()),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(["wabe", "install"])
            .current_dir(&world.root)
            .env_clear()
            .envs(world.env())
            .env("XDG_STATE_HOME", "state")
            .env("BASH_ENV", &before)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", said(&out));
        assert_eq!(world.installs().len(), 1);
        assert!(!world.root.join("ran").exists(), "BASH_ENV ran");
    }
}
