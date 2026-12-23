//! A pane's saved history belongs to its session's id, not its name
//! (#1984). Up to 0.21.221 it was kept under the name
//! (`<state>/NAME.scrollback`): a new session of a closed one's name wiped
//! it, and `imkr revive ID` under another name (`NAME-2`) came back with
//! an empty screen.
//!
//! The world is the test's own: HOME, state, config, runtime directory and
//! socket; no D-Bus, a fake `notify-send` and a fake `claude`.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct World {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-sbid-{name}-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-sbid-{name}-{id}-run"));
        for dir in [&root, &run] {
            let _ = std::fs::remove_dir_all(dir);
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bin = root.join("bin");
        for dir in [root.join("home"), root.join("work"), bin.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let world = World { root, run, bin };
        world.script("notify-send", "exit 0");
        world.script("claude", "exec sleep 600");
        std::fs::write(world.root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        for fake in ["notify-send", "claude"] {
            let found = Command::new("/bin/sh")
                .args(["-c", &format!("command -v {fake}")])
                .env("PATH", world.path())
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&found.stdout).trim(),
                world.bin.join(fake).display().to_string(),
                "the fake {fake} does not come first"
            );
        }
        world
    }

    fn script(&self, name: &str, body: &str) {
        let file = self.bin.join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn path(&self) -> String {
        format!("{}:/usr/bin:/bin", self.bin.display())
    }

    fn state(&self) -> PathBuf {
        self.root.join("state/imkr")
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn imkr(&self, args: &[&str]) -> Output {
        let at = |p: PathBuf| p.display().to_string();
        Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .env_clear()
            .envs([
                ("PATH", self.path()),
                ("HOME", at(self.root.join("home"))),
                ("SHELL", "/bin/sh".to_owned()),
                ("XDG_STATE_HOME", at(self.root.join("state"))),
                // Its own: a server without IMKR_SOCKET would write the
                // real systemd unit of `revive_at_boot` otherwise.
                ("XDG_CONFIG_HOME", at(self.root.join("xdg-config"))),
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
            ])
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.imkr(args);
        assert!(
            out.status.success(),
            "imkr {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Starts session `name`, a shell in `work`.
    fn start(&self, name: &str) {
        let work = self.work();
        self.ok(&[
            "start",
            name,
            "--dir",
            &work.display().to_string(),
            "--shell",
        ]);
    }

    /// Session `name`'s pane 0 as `imkr read` shows it.
    fn screen(&self, name: &str) -> String {
        String::from_utf8_lossy(&self.imkr(&["-s", name, "read", "--pane", "0"]).stdout)
            .into_owned()
    }

    /// Has session `name`'s shell print `mark`, and waits until it shows.
    fn print(&self, name: &str, mark: &str) {
        // Put together by the shell, so only its output shows the whole.
        let (a, b) = mark.split_at(mark.len() / 2);
        let deadline = Instant::now() + Duration::from_secs(20);
        // The shell may not read its line yet just after the start.
        while !self.screen(name).contains(mark) {
            assert!(
                Instant::now() < deadline,
                "{mark} did not show in {name}: {}",
                self.screen(name)
            );
            let _ = self.imkr(&[
                "-s",
                name,
                "send",
                "--append",
                "--pane",
                "0",
                &format!("echo {a}''{b}"),
            ]);
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Ends session `name` on purpose and waits until its server is gone.
    fn end(&self, name: &str) {
        let _ = self.imkr(&["-s", name, "kill-server"]);
        let state = self.state().join(format!("{name}.json"));
        wait_for(&format!("{name} ending"), Duration::from_secs(20), || {
            (!state.exists()).then_some(())
        });
    }

    /// The id session `name` runs or stopped with, from its state file.
    fn id_of(&self, name: &str) -> String {
        let file = self.state().join(format!("{name}.json"));
        // A layout from before ids has one once its server saved it.
        wait_for(&format!("{name}'s id"), Duration::from_secs(20), || {
            let text = std::fs::read_to_string(&file).ok()?;
            let saved: serde_json::Value = serde_json::from_str(&text).ok()?;
            saved["id"].as_str().map(str::to_owned)
        })
    }

    /// Waits until session `name` was restored and its pane shows `mark`.
    fn shows(&self, name: &str, mark: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if self.screen(name).contains(mark) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // Through this world's own sockets, never a bare kill-server.
        for name in ["foo", "foo-2"] {
            let _ = self.imkr(&["-s", name, "kill-server"]);
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

fn wait_for<T>(what: &str, within: Duration, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(start.elapsed() < within, "{what}: not within {within:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Every file below `dir` and the folders on the way are the user's alone.
fn private(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
        if path.is_dir() {
            assert_eq!(mode, 0o700, "{} is {mode:o}", path.display());
            private(&path);
        } else {
            assert_eq!(mode, 0o600, "{} is {mode:o}", path.display());
        }
    }
}

#[test]
fn history_goes_with_the_id_not_the_name() {
    let world = World::new("id");
    world.start("foo");
    let old_id = world.id_of("foo");
    world.print("foo", "MARK-OLD-HISTORY");
    world.end("foo");
    // A new session takes the name; the closed one goes into the archive.
    world.start("foo");
    let new_id = world.id_of("foo");
    assert_ne!(old_id, new_id);
    world.print("foo", "MARK-NEW-HISTORY");
    world.end("foo");
    // The old one by its id: the name is taken, it comes back as foo-2.
    let said = world.ok(&["revive", &old_id]);
    assert!(said.contains("foo-2"), "imkr revive said: {said}");
    assert!(
        world.shows("foo-2", "MARK-OLD-HISTORY"),
        "foo-2 came back without its history: {}",
        world.screen("foo-2")
    );
    assert!(!world.screen("foo-2").contains("MARK-NEW-HISTORY"));
    // And the namesake has its own, not the other's.
    world.ok(&["revive", "foo"]);
    assert!(
        world.shows("foo", "MARK-NEW-HISTORY"),
        "foo came back without its history: {}",
        world.screen("foo")
    );
    assert!(
        !world.screen("foo").contains("MARK-OLD-HISTORY"),
        "foo shows the other foo's history: {}",
        world.screen("foo")
    );
    private(&world.state().join("scrollback"));
}

/// A stopped session's state file and its history kept the old way,
/// under its name, as 0.21.221 left them.
fn stopped_the_old_way(world: &World, id: Option<&str>) {
    let mut layout = serde_json::json!({
        "version": 1,
        "active": 1,
        "workspaces": {"1": {
            "layout": {"root": {"Leaf": 0}},
            "floats": [],
            "focus": 0,
            "last_tiled": 0,
            "name": null,
            "zoomed": null
        }},
        "panes": {"0": {"cwd": world.work(), "name": null}}
    });
    if let Some(id) = id {
        layout["id"] = id.into();
    }
    let state = world.state();
    std::fs::create_dir_all(state.join("foo.scrollback")).unwrap();
    std::fs::write(state.join("foo.json"), layout.to_string()).unwrap();
    std::fs::write(
        state.join("foo.scrollback/0.txt"),
        "$ echo MARK-LEGACY-HISTORY\nMARK-LEGACY-HISTORY\n",
    )
    .unwrap();
}

/// Two sessions named foo in the archive: `xxxx`, older and of the hive
/// `h`, and `yyyy`, newer; the history under the name is the newer one's,
/// which ran under the name last.
fn two_archived_the_old_way(world: &World) {
    stopped_the_old_way(world, None);
    let state = world.state();
    let layout: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(state.join("foo.json")).unwrap()).unwrap();
    std::fs::remove_file(state.join("foo.json")).unwrap();
    let entry = |id: &str, saved_at: u64, hive: Option<&str>| {
        let mut layout = layout.clone();
        layout["id"] = id.into();
        let mut entry = serde_json::json!({"name": "foo", "saved_at": saved_at, "layout": layout});
        if let Some(hive) = hive {
            entry["hive"] = hive.into();
        }
        entry
    };
    let archive = serde_json::json!([
        entry("yyyy", 1_797_960_200, None),
        entry("xxxx", 1_797_960_100, Some("h")),
    ]);
    std::fs::create_dir_all(state.join("saves")).unwrap();
    std::fs::write(state.join("saves/.archive.json"), archive.to_string()).unwrap();
}

/// The one picked comes back without the other's history, which comes back
/// with the other by its id.
fn only_its_own_history(world: &World, first: &str) {
    assert!(
        world.shows(first, "$"),
        "{first} did not come back: {}",
        world.screen(first)
    );
    assert!(
        !world.shows(first, "MARK-LEGACY-HISTORY"),
        "{first} came back with the other foo's history"
    );
    let said = world.ok(&["revive", "yyyy"]);
    assert!(said.contains("foo-2"), "imkr revive said: {said}");
    assert!(
        world.shows("foo-2", "MARK-LEGACY-HISTORY"),
        "yyyy came back without its history: {}",
        world.screen("foo-2")
    );
}

#[test]
fn history_kept_under_the_name_stays_with_the_archived_session_it_is_of() {
    let world = World::new("archived");
    two_archived_the_old_way(&world);
    world.ok(&["revive", "xxxx"]);
    only_its_own_history(&world, "foo");
}

#[test]
fn history_kept_under_the_name_stays_with_its_session_when_another_is_picked_by_name() {
    let world = World::new("byname");
    two_archived_the_old_way(&world);
    // The active hive's foo comes back by name: the older one.
    std::fs::write(world.state().join("saves/.active"), "h").unwrap();
    world.ok(&["revive", "foo"]);
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(world.state().join("foo.json")).unwrap())
            .unwrap();
    assert_eq!(state["id"], "xxxx");
    only_its_own_history(&world, "foo");
}

#[test]
fn history_kept_under_the_name_by_an_older_imkr_comes_back() {
    let world = World::new("legacy");
    stopped_the_old_way(&world, Some("0123456789ab"));
    world.ok(&["revive", "foo"]);
    assert!(
        world.shows("foo", "MARK-LEGACY-HISTORY"),
        "foo came back without its history: {}",
        world.screen("foo")
    );
    // Moved to its id, where the next start finds it.
    let moved = world.state().join("scrollback/0123456789ab/0.txt");
    assert!(
        std::fs::read_to_string(&moved).is_ok_and(|t| t.contains("MARK-LEGACY-HISTORY")),
        "not moved to {}",
        moved.display()
    );
    assert!(!world.state().join("foo.scrollback").exists());
    private(&world.state().join("scrollback"));
}

#[test]
fn history_of_a_save_from_before_ids_comes_back() {
    let world = World::new("noid");
    stopped_the_old_way(&world, None);
    world.ok(&["revive", "foo"]);
    assert!(
        world.shows("foo", "MARK-LEGACY-HISTORY"),
        "foo came back without its history: {}",
        world.screen("foo")
    );
    // It has an id now, and its history went with it.
    let id = world.id_of("foo");
    let moved = world.state().join(format!("scrollback/{id}/0.txt"));
    assert!(
        std::fs::read_to_string(&moved).is_ok_and(|t| t.contains("MARK-LEGACY-HISTORY")),
        "not moved to {}",
        moved.display()
    );
}

/// Closed with 0.21.221: in `last`, its history under the name.
fn closed_the_old_way(world: &World) {
    stopped_the_old_way(world, Some("0123456789ab"));
    let state = world.state();
    let layout: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(state.join("foo.json")).unwrap()).unwrap();
    std::fs::remove_file(state.join("foo.json")).unwrap();
    std::fs::create_dir_all(state.join("saves")).unwrap();
    let last = serde_json::json!({
        "sessions": {"foo": {"saved_at": 1_797_960_000u64, "layout": layout}},
        "machine": "testhost"
    });
    std::fs::write(state.join("saves/last.json"), last.to_string()).unwrap();
}

#[test]
fn history_kept_under_the_name_of_a_closed_session_comes_back() {
    let world = World::new("closed");
    closed_the_old_way(&world);
    let state = world.state();
    world.ok(&["revive", "foo"]);
    assert!(
        world.shows("foo", "MARK-LEGACY-HISTORY"),
        "foo came back without its history: {}",
        world.screen("foo")
    );
    assert!(state.join("scrollback/0123456789ab/0.txt").exists());
    assert!(!state.join("foo.scrollback").exists());
}

#[test]
fn forgetting_a_session_takes_its_history_only() {
    let world = World::new("forget");
    world.start("foo");
    let old_id = world.id_of("foo");
    world.print("foo", "MARK-OLD-HISTORY");
    world.end("foo");
    world.start("foo");
    let new_id = world.id_of("foo");
    world.print("foo", "MARK-NEW-HISTORY");
    world.end("foo");
    let kept = |id: &str| world.state().join("scrollback").join(id).join("0.txt");
    assert!(kept(&old_id).exists() && kept(&new_id).exists());
    // The archived one by its id: the namesake in `last` keeps its own.
    world.ok(&["forget", &old_id]);
    assert!(
        !kept(&old_id).exists(),
        "the forgotten history is still there"
    );
    assert!(kept(&new_id).exists(), "the namesake lost its history");
    world.ok(&["forget", "foo"]);
    assert!(
        !kept(&new_id).exists(),
        "the forgotten history is still there"
    );
}

/// A session updated in place from 0.21.221 takes the history it kept under
/// its name along to its id, and keeps what it has.
#[test]
fn a_live_update_takes_the_history_kept_under_the_name_along() {
    let world = World::new("update");
    world.start("foo");
    let id = world.id_of("foo");
    world.print("foo", "MARK-LIVE-HISTORY");
    // What the older server wrote, as it would have.
    let legacy = world.state().join("foo.scrollback");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("7.txt"), "MARK-LEGACY-HISTORY\n").unwrap();
    let said = world.imkr(&["-s", "foo", "update"]);
    assert!(
        said.status.success(),
        "imkr update: {}",
        String::from_utf8_lossy(&said.stderr)
    );
    let moved = world.state().join(format!("scrollback/{id}/7.txt"));
    wait_for("the history moved", Duration::from_secs(20), || {
        moved.exists().then_some(())
    });
    assert!(!legacy.exists());
    assert!(world.shows("foo", "MARK-LIVE-HISTORY"));
    // Its own history goes to the id when it ends.
    world.end("foo");
    let own = world.state().join(format!("scrollback/{id}/0.txt"));
    assert!(
        std::fs::read_to_string(&own).is_ok_and(|t| t.contains("MARK-LIVE-HISTORY")),
        "not kept in {}",
        own.display()
    );
}

/// A session closed with 0.21.221 set aside for a new one of its name: its
/// history goes with it into the archive and comes back with it.
#[test]
fn history_kept_under_the_name_goes_into_the_archive_with_its_session() {
    let world = World::new("aside");
    closed_the_old_way(&world);
    world.start("foo");
    assert!(!world.screen("foo").contains("MARK-LEGACY-HISTORY"));
    let said = world.ok(&["revive", "0123456789ab"]);
    assert!(said.contains("foo-2"), "imkr revive said: {said}");
    assert!(
        world.shows("foo-2", "MARK-LEGACY-HISTORY"),
        "foo-2 came back without its history: {}",
        world.screen("foo-2")
    );
}

/// An archived session from before ids, its history under the name, comes
/// back by its name with it.
#[test]
fn history_of_an_archived_session_from_before_ids_comes_back_by_name() {
    let world = World::new("oldarch");
    stopped_the_old_way(&world, None);
    let state = world.state();
    let layout: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(state.join("foo.json")).unwrap()).unwrap();
    std::fs::remove_file(state.join("foo.json")).unwrap();
    let archive =
        serde_json::json!([{"name": "foo", "saved_at": 1_797_960_000u64, "layout": layout}]);
    std::fs::create_dir_all(state.join("saves")).unwrap();
    std::fs::write(state.join("saves/.archive.json"), archive.to_string()).unwrap();
    world.ok(&["revive", "foo"]);
    assert!(
        world.shows("foo", "MARK-LEGACY-HISTORY"),
        "foo came back without its history: {}",
        world.screen("foo")
    );
    // Under the id it is picked by in the archive.
    assert!(state.join("scrollback/foo-1797960000/0.txt").exists());
}
