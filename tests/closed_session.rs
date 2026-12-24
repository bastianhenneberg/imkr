//! A session closed on purpose and started again under its name comes back
//! with its agent (#1983). On 23.12.2026 a bare `imkr` on another machine
//! went back to its last place, a session closed the evening before: the
//! ssh ran `imkr -s NAME proxy --start` here, and the server started an
//! empty session of that name, a shell in `~` without Claude. When it
//! ended, it took the closed one's place, which went into the archive under
//! another id; opening the session by its name brought the shell back.
//!
//! The world is the test's own: HOME, state, config, runtime directory and
//! socket; no D-Bus, a fake `notify-send` and a fake `claude`.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const SESSION: &str = "closed-work";
const ID: &str = "0123456789ab";
const CLAUDE_SESSION: &str = "11111111-2222-3333-4444-555555555555";

struct World {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-closed-{name}-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-closed-{name}-{id}-run"));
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
        // The `imkr` an ssh from elsewhere finds on the PATH.
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_imkr"), world.bin.join("imkr")).unwrap();
        // Says where it ran and with what, then stays like an agent.
        let said = world.root.join("claude-ran");
        world.script(
            "claude",
            &format!("echo \"$(pwd) $*\" >> '{}'\nexec sleep 600", said.display()),
        );
        std::fs::write(world.root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        for fake in ["notify-send", "claude", "imkr"] {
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

    /// The whole environment of this world's processes, named `host`.
    fn env(&self, host: &str) -> Vec<(&'static str, String)> {
        let at = |p: PathBuf| p.display().to_string();
        vec![
            ("PATH", self.path()),
            ("HOME", at(self.root.join("home"))),
            ("SHELL", "/bin/sh".to_owned()),
            ("XDG_STATE_HOME", at(self.root.join("state"))),
            // Its own: a server without IMKR_SOCKET would write the real
            // systemd unit of `revive_at_boot` otherwise.
            ("XDG_CONFIG_HOME", at(self.root.join("xdg-config"))),
            ("XDG_RUNTIME_DIR", at(self.run.clone())),
            ("IMKR_CONFIG", at(self.root.join("config.toml"))),
            ("IMKR_HOSTNAME", host.to_owned()),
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

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imkr"));
        command.args(args).env_clear().envs(self.env("testhost"));
        command
    }

    /// An `ssh` here that reaches `there` instead: it runs the remote
    /// command (its last word) in `there`'s world, as an ssh login would.
    fn ssh_to(&self, there: &World) {
        let vars: Vec<String> = there
            .env("testhost")
            .into_iter()
            .map(|(key, value)| format!("'{key}={value}'"))
            .collect();
        self.script(
            "ssh",
            &format!(
                "for last; do :; done\necho \"$last\" >> '{}'\n\
                 exec /usr/bin/env -i {} /bin/sh -c \"$last\"",
                self.root.join("ssh-ran").display(),
                vars.join(" ")
            ),
        );
    }

    fn imkr(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// The hive `last` with `SESSION` closed in it: one pane in `work`
    /// with Claude and its session id, as a session ending writes it.
    fn close_session(&self) {
        let cwd = self.root.join("work");
        let last = serde_json::json!({
            "sessions": {
                SESSION: {
                    "saved_at": 1_797_960_000u64,
                    "layout": {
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
                        "panes": {"0": {
                            "cwd": cwd,
                            "agent": "claude",
                            "session": CLAUDE_SESSION,
                            "name": null
                        }},
                        "id": ID
                    }
                }
            },
            "machine": "testhost"
        });
        let saves = self.state().join("saves");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(saves.join("last.json"), last.to_string()).unwrap();
    }

    fn last(&self) -> serde_json::Value {
        let text = std::fs::read_to_string(self.state().join("saves/last.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // Through this world's own socket, never a bare kill-server.
        let _ = self.imkr(&["-s", SESSION, "kill-server"]);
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

/// Waits for the proxy started for `world`'s session to end, then checks
/// that the closed session itself came back: Claude resumed in its
/// directory, its id, and out of `last`.
fn came_back_with_claude(world: &World, mut proxy: std::process::Child) {
    wait_for("the client ending", Duration::from_secs(20), || {
        proxy.try_wait().unwrap()
    });
    let ran = world.root.join("claude-ran");
    let said = wait_for("claude resumed", Duration::from_secs(20), || {
        // Made before it is written: empty is not there yet.
        let text = std::fs::read_to_string(&ran).ok()?;
        (!text.is_empty()).then_some(text)
    });
    // Compared resolved: on macOS `/var` is a link to `/private/var`, and the
    // fake's `pwd` may name either (#1986).
    let work = world.root.join("work");
    let ran_in = said.split(" --").next().unwrap_or_default();
    assert!(
        said.contains(&format!("--resume {CLAUDE_SESSION}"))
            && std::fs::canonicalize(ran_in).ok() == std::fs::canonicalize(&work).ok()
            && std::fs::canonicalize(&work).is_ok(),
        "claude ran as {said:?}, not resumed in {}",
        work.display()
    );
    // The closed session itself runs again: its id, and out of `last`, so
    // that it goes back in as itself when it ends.
    let state = std::fs::read_to_string(world.state().join(format!("{SESSION}.json"))).unwrap();
    assert!(state.contains(ID), "the session has another id: {state}");
    assert!(
        world.last()["sessions"].get(SESSION).is_none(),
        "{SESSION} is still in last: {}",
        world.last()
    );
}

#[test]
fn a_closed_session_started_by_its_name_comes_back_with_its_agent() {
    let world = World::new("proxy");
    world.close_session();
    // Listed with its id and agent, unlike an archived one of its name.
    let listed = world.imkr(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains(&format!("◌ {SESSION}")) && listed.contains(&format!("{ID} · claude")),
        "imkr ls says: {listed}"
    );
    // What the ssh of a client elsewhere runs here: with its stdin at its
    // end, the proxy ends as soon as it has started the server.
    let proxy = world
        .command(&["-s", SESSION, "proxy", "--start"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    came_back_with_claude(&world, proxy);
}

/// The whole way of 23.12.: a plain `imkr` on another machine whose last
/// place is the closed session here, over ssh.
#[test]
fn a_plain_imkr_elsewhere_brings_back_the_closed_last_place_with_its_agent() {
    let here = World::new("here");
    here.close_session();
    let desk = World::new("desk");
    desk.ssh_to(&here);
    std::fs::create_dir_all(desk.state()).unwrap();
    std::fs::write(
        desk.state().join("last-session"),
        format!("testhost:{SESSION}"),
    )
    .unwrap();
    // No terminal: the client gives up once connected, after the ssh has
    // started the server there, which is all that matters here.
    let client = Command::new(env!("CARGO_BIN_EXE_imkr"))
        .env_clear()
        .envs(desk.env("desk"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    came_back_with_claude(&here, client);
    let ssh = std::fs::read_to_string(desk.root.join("ssh-ran")).unwrap_or_default();
    assert!(
        ssh.contains(&format!("-s {SESSION} proxy --start")),
        "the client did not go there over ssh: {ssh:?}"
    );
}
