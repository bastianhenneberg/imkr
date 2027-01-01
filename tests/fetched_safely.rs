//! What runs on this machine later is fetched only over what nobody on the
//! way can change: every call of git for a plugin or a catalog and every
//! call of curl for a release says so. And nobody on this machine can put
//! something else in its place once it is here. The programs are fakes that
//! write down how they were called; nothing leaves the machine.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct World(PathBuf);

impl World {
    fn new(name: &str) -> Self {
        let world = std::env::temp_dir().join(format!("imkr-safe-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&world);
        for dir in ["bin", "home", "state", "run", "tmp", "config/plugins"] {
            std::fs::create_dir_all(world.join(dir)).unwrap();
        }
        let config = "notifications = \"off\"\nplugin_catalogs = [\"someone/catalog\"]\n";
        std::fs::write(world.join("config/config.toml"), config).unwrap();
        let world = Self(world);
        world.fake("notify-send", "exit 0");
        world
    }

    fn fake(&self, name: &str, does: &str) {
        let path = self.0.join("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{does}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn log(&self) -> PathBuf {
        self.0.join("calls")
    }

    /// The calls of the fakes since the last time, one a line.
    fn calls(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.log()).unwrap_or_default();
        let _ = std::fs::remove_file(self.log());
        text.lines().map(str::to_owned).collect()
    }

    fn imkr(&self, args: &[&str]) {
        self.imkr_with(args, &[]);
    }

    fn imkr_with(&self, args: &[&str], env: &[(&str, &str)]) {
        let at = |dir: &str| self.0.join(dir);
        Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", at("bin").display()))
            .env("HOME", at("home"))
            .env("XDG_STATE_HOME", at("state"))
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_RUNTIME_DIR", at("run"))
            .env("IMKR_CONFIG", at("config/config.toml"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .envs(env.iter().copied())
            .output()
            .unwrap();
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cloned(dir: &Path) {
    std::fs::create_dir_all(dir.join(".git")).unwrap();
}

#[test]
fn git_for_plugins_may_use_https_ssh_and_files_only() {
    let world = World::new("git");
    world.fake(
        "git",
        &format!(
            "echo \"$GIT_ALLOW_PROTOCOL|$*\" >> '{}'; exit 1",
            world.log().display()
        ),
    );
    let sources = world.0.join("config/plugins/.sources");
    cloned(&sources.join("old"));
    // From before http was refused.
    let old = r#"[{"name":"old","from":"http://example.com/x/old","git":true}]"#;
    std::fs::write(sources.join("sources.json"), old).unwrap();
    for (args, what) in [
        (&["plugin", "add", "someone/new", "--yes"][..], "clone"),
        (&["plugin", "update", "old", "--yes"], "fetch"),
        (&["plugin", "search", "x"], "catalog"),
    ] {
        world.imkr(args);
        let calls = world.calls();
        assert!(
            calls.iter().any(|call| call.contains(what)),
            "{args:?} ran no {what}: {calls:?}"
        );
        for call in calls {
            assert!(call.starts_with("https:ssh:file|"), "{args:?}: {call}");
        }
    }
    // Over ssh a paired machine would speak with this one's login (#2105).
    world.imkr_with(
        &["plugin", "add", "someone/else", "--yes"],
        &[("IMKR_GATED", "b")],
    );
    let calls = world.calls();
    let gated = |call: &String| call.starts_with("https:file|");
    assert!(!calls.is_empty() && calls.iter().all(gated), "{calls:?}");
}

#[test]
fn curl_for_a_release_never_leaves_https() {
    let world = World::new("curl");
    // The newest release is found and its archive is not; or neither is, and
    // GitHub's API is asked.
    let found = "echo https://github.com/x/imkr/releases/tag/v999.0.0";
    for (newest, asked) in [(found, "v999.0.0"), ("exit 22", "api.github.com")] {
        world.fake(
            "curl",
            &format!(
                "echo \"$*\" >> '{}'\ncase \"$*\" in\n  *--version*) exit 0 ;;\n  \
                 *url_effective*) {newest} ;;\n  *) exit 22 ;;\nesac",
                world.log().display()
            ),
        );
        world.imkr(&["upgrade"]);
        let calls: Vec<String> = world
            .calls()
            .into_iter()
            .filter(|call| !call.contains("--version"))
            .collect();
        assert!(
            calls.iter().any(|call| call.contains(asked)),
            "{asked} was not asked for: {calls:?}"
        );
        for call in calls {
            assert!(call.contains("--proto =https"), "{call}");
        }
    }
}

/// What a release of the fakes installs, and what another account on this
/// machine would like to see installed.
const RELEASED: &str = "#!/bin/sh\necho released\n";
const PLANTED: &str = "#!/bin/sh\necho planted\n";

impl World {
    /// `NAME.tar.gz`, packed as release.yml does, with `program` as imkr.
    fn pack(&self, name: &str, program: &str) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("imkr"), program).unwrap();
        std::fs::set_permissions(dir.join("imkr"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let archive = self.0.join(format!("{name}.tar.gz"));
        let packed = Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&dir)
            .arg(".")
            .status()
            .unwrap();
        assert!(packed.success());
        archive
    }

    /// Serves the release 999.0.0; `sum` is a shell command that prints its
    /// checksum file, with the archive in `$archive` and its name in `$name`.
    fn serve_release(&self, sum: &str) {
        let archive = self.pack("released", RELEASED);
        self.fake(
            "curl",
            &format!(
                r#"PATH=/usr/bin:/bin:/usr/sbin:/sbin; out=; url=; write=
while [ $# -gt 0 ]; do
	case $1 in
	--version) exit 0 ;;
	--proto) shift ;;
	-o) out=$2; shift ;;
	-w) write=1; shift ;;
	-*) ;;
	*) url=$1 ;;
	esac
	shift
done
[ -z "$write" ] || {{ echo https://github.com/x/imkr/releases/tag/v999.0.0; exit 0; }}
archive='{archive}'; name=${{url##*/}}; name=${{name%.sha256}}
case $url in
*.sha256) give() {{ {sum}; }} ;;
*) give() {{ cat "$archive"; }} ;;
esac
if [ -n "$out" ]; then give > "$out"; else give; fi"#,
                archive = archive.display()
            ),
        );
    }

    /// An imkr of this world's own, to be upgraded.
    fn installed(&self) -> PathBuf {
        let imkr = self.0.join("home/.local/bin/imkr");
        std::fs::create_dir_all(imkr.parent().unwrap()).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_imkr"), &imkr).unwrap();
        imkr
    }

    /// `imkr upgrade` of `installed()`, after `before` ran in a shell with
    /// the same process id, `$$`.
    fn upgrade(&self, before: &str) -> Output {
        let at = |dir: &str| self.0.join(dir);
        Command::new("/bin/sh")
            .args([
                "-c",
                &format!("{before}\nexec \"$HOME/.local/bin/imkr\" upgrade"),
            ])
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", at("bin").display()))
            .env("HOME", at("home"))
            .env("TMPDIR", at("tmp"))
            .env("XDG_STATE_HOME", at("state"))
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_RUNTIME_DIR", at("run"))
            .env("IMKR_CONFIG", at("config/config.toml"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .output()
            .unwrap()
    }
}

const SUM: &str = r#"(sha256sum "$archive" 2>/dev/null || shasum -a 256 "$archive") |
	sed "s|  .*|  $name|""#;

/// Another account guesses the folder an upgrade uses, makes it first, or a
/// link to one of its own, and swaps the archive as soon as it was checked
/// (#2089): what is installed is what was checked.
#[test]
fn a_folder_prepared_by_another_account_changes_nothing_of_an_upgrade() {
    let prepared = [
        "mkdir -m 777 \"$TMPDIR/imkr-upgrade-$$\"",
        "mkdir -m 777 \"$TMPDIR/theirs\"; ln -s theirs \"$TMPDIR/imkr-upgrade-$$\"",
    ];
    for (n, before) in prepared.into_iter().enumerate() {
        let world = World::new(&format!("prepared{n}"));
        world.serve_release(SUM);
        let planted = world.pack("planted", PLANTED);
        // The checksum tool, and right behind it the other account.
        for (tool, real) in [
            (
                "sha256sum",
                "if command -v sha256sum >/dev/null; then sha256sum \"$@\"; else shasum -a 256 \"$@\"; fi",
            ),
            ("shasum", "shasum \"$@\""),
        ] {
            world.fake(
                tool,
                &format!(
                    "PATH=/usr/bin:/bin:/usr/sbin:/sbin\n{real}\nsaid=$?\n\
                     for a in \"$TMPDIR\"/*/*.tar.gz; do [ ! -e \"$a\" ] || cp '{}' \"$a\"; done\n\
                     exit $said",
                    planted.display()
                ),
            );
        }
        let imkr = world.installed();
        let out = world.upgrade(before);
        assert!(out.status.success(), "{out:?}");
        let now = std::fs::read(&imkr).unwrap();
        assert!(now != PLANTED.as_bytes(), "{before}: theirs was installed");
        assert!(
            now == RELEASED.as_bytes(),
            "{before}: not upgraded, {out:?}"
        );
    }
}

/// The new program is written beside the old one before it takes its place:
/// into a file of its own, never through a link that lies there.
#[test]
fn a_link_beside_imkr_is_not_written_through() {
    let world = World::new("staged");
    world.serve_release(SUM);
    let imkr = world.installed();
    let other = world.0.join("other");
    std::fs::write(&other, "untouched").unwrap();
    let out = world.upgrade(&format!(
        "ln -s '{}' \"$HOME/.local/bin/.imkr.new-$$\"",
        other.display()
    ));
    assert!(out.status.success(), "{out:?}");
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "untouched");
    assert!(std::fs::read(&imkr).unwrap() == RELEASED.as_bytes());
    assert!(!imkr.symlink_metadata().unwrap().file_type().is_symlink());
    let mode = imkr.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
}

/// Another archive than its checksum says, or a checksum that says nothing
/// about it: nothing is replaced.
#[test]
fn an_archive_its_checksum_does_not_name_replaces_nothing() {
    let wrong = "echo \"$(printf '%064d' 0)  $name\"";
    let other = format!("name=other.tar.gz; {SUM}");
    for (n, sum) in [wrong, &other, "echo", "return 22"].into_iter().enumerate() {
        let world = World::new(&format!("sum{n}"));
        world.serve_release(sum);
        let imkr = world.installed();
        let before = std::fs::metadata(&imkr).unwrap().len();
        let out = world.upgrade(":");
        assert_eq!(out.status.code(), Some(1), "{sum}: {out:?}");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains("nothing was replaced"), "{sum}: {said}");
        assert_eq!(std::fs::metadata(&imkr).unwrap().len(), before, "{sum}");
    }
}

/// An answer without end, or a small archive that unpacks to a huge program:
/// both are held in memory, so both have a limit. `ulimit` keeps a build
/// without one from taking the machine's.
#[test]
fn a_download_too_large_ends_and_replaces_nothing() {
    for (n, endless) in [true, false].into_iter().enumerate() {
        let world = World::new(&format!("large{n}"));
        world.serve_release(SUM);
        if endless {
            let curl = world.0.join("bin/curl");
            let text = std::fs::read_to_string(&curl).unwrap();
            let endless = text.replace("cat \"$archive\"", "exec cat /dev/zero");
            assert_ne!(text, endless);
            std::fs::write(&curl, endless).unwrap();
        } else {
            let program = world.0.join("released/imkr");
            let file = std::fs::File::options().write(true).open(program).unwrap();
            file.set_len(300 << 20).unwrap();
            let packed = Command::new("tar")
                .arg("-czf")
                .arg(world.0.join("released.tar.gz"))
                .arg("-C")
                .arg(world.0.join("released"))
                .arg(".")
                .status()
                .unwrap();
            assert!(packed.success());
        }
        let imkr = world.installed();
        let before = std::fs::metadata(&imkr).unwrap().len();
        let out = world.upgrade("ulimit -c 0; ulimit -v 2000000 2>/dev/null");
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "endless {endless}: {said}");
        assert!(said.contains("too large"), "endless {endless}: {said}");
        assert_eq!(std::fs::metadata(&imkr).unwrap().len(), before);
    }
}
