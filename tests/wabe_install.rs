//! An install or upgrade of imkr says how the machine's Wabe stands (#11837):
//! there and new enough, too old for protocol 2, or missing. It installs and
//! upgrades no Wabe (that waits for the Wabe's own install path, #11838) and
//! never fails because of it.
//!
//! Each world has its own HOME, PATH, XDG folders and D-Bus addresses, a fake
//! `curl` that serves this build as the release, and fake `wabe` programs: the
//! real Wabe of the machine is never asked.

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
        // This build as the release: a link to the archive the worlds share.
        std::fs::hard_link(Shared::archive(), world.root.join("release/imkr.tar.gz")).unwrap();
        world.serve_release(NEWER);
        // The fakes resolve before any imkr starts.
        let found = world.sh("command -v notify-send; command -v curl");
        let found = String::from_utf8_lossy(&found.stdout);
        let bin = world.root.join("bin");
        assert_eq!(
            found.lines().collect::<Vec<_>>(),
            [
                bin.join("notify-send").display().to_string(),
                bin.join("curl").display().to_string()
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

fn none_here() -> &'static str {
    if cfg!(target_os = "macos") {
        "wabe: none here, the Wabe does not run on macOS yet; imkr runs without it"
    } else {
        "wabe: none here; imkr runs without it, its agents are not reported \
         until a Wabe 0.8.0 or later is set up"
    }
}

const OLD: &str = "wabe: 0.7.4 (~/.local/bin/wabe) is older than the 0.8.0 imkr needs; \
     imkr's agents are not reported to it until the Wabe is upgraded";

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

#[test]
fn hosts_sync_shows_the_wabe_of_each_machine() {
    let here = World::new("synchere");
    let there = World::new("syncthere");
    std::fs::write(
        here.root.join("config.toml"),
        "notifications = \"off\"\nhosts = [\"bare\"]\n",
    )
    .unwrap();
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
