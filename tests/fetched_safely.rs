//! What runs on this machine later is fetched only over what nobody on the
//! way can change: every call of git for a plugin or a catalog and every
//! call of curl for a release says so. The programs are fakes that write
//! down how they were called; nothing leaves the machine.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct World(PathBuf);

impl World {
    fn new(name: &str) -> Self {
        let world = std::env::temp_dir().join(format!("imkr-safe-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&world);
        for dir in ["bin", "home", "state", "run", "config/plugins"] {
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
