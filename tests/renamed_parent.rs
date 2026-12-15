//! Bug #1872: a keeper's session renamed twice (rusty-claw →
//! rusty-nanoclaw → nanobee) kept `IMKR_SESSION=rusty-claw` in its panes,
//! as a running shell's environment cannot change. A bee started from
//! there said "by codingmachine:rusty-claw/0", a session that no longer
//! exists, and did not hang under nanobee. Here real servers run in a
//! world of their own: no D-Bus, no notifications, an own HOME, state and
//! runtime directory.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct World {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

/// The sessions a world may start, ended with it.
const SESSIONS: [&str; 7] = [
    "rusty-claw",
    "rusty-nanoclaw",
    "nanobee",
    "kid",
    "bee",
    "old",
    "sleeper",
];

impl World {
    fn new(name: &str) -> World {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-renamed-{name}-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-ren-{name}-{id}"));
        for dir in [&root, &run] {
            let _ = std::fs::remove_dir_all(dir);
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let world = World { root, run, bin };
        // No machine of this world answers: a message for one waits.
        let ssh = world.bin.join("ssh");
        std::fs::write(&ssh, "#!/bin/sh\necho 'ssh: no such host' >&2\nexit 255\n").unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let notify = world.bin.join("notify-send");
        std::fs::write(&notify, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&notify, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(world.root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        let fake = Command::new("/bin/sh")
            .args(["-c", "command -v notify-send"])
            .env("PATH", world.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&fake.stdout).trim(),
            notify.display().to_string(),
            "the fake notify-send does not come first"
        );
        world
    }

    fn path(&self) -> String {
        format!("{}:/usr/bin:/bin", self.bin.display())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_imkr"));
        cmd.args(args)
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", self.root.join("home"))
            .env("SHELL", "/bin/sh")
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("IMKR_CONFIG", self.root.join("config.toml"))
            .env("IMKR_HOSTNAME", "testhost")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .stdin(std::process::Stdio::null());
        cmd
    }

    /// `imkr ARGS` outside any session.
    fn imkr(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// `imkr ARGS` typed in pane 0 of `session`, with the environment that
    /// pane got when it started, whatever the session is called now.
    fn in_pane(&self, session: &str, args: &[&str]) -> Output {
        self.command(args)
            .env("IMKR", "1")
            .env("IMKR_PANE", "0")
            .env("IMKR_SESSION", session)
            .env("IMKR_SOCKET", self.run.join(format!("imkr/{session}.sock")))
            .output()
            .unwrap()
    }

    /// `output` of a call that succeeded; a failure is reported at the
    /// caller's line, with how the call ended and all it said.
    #[track_caller]
    fn ok(output: Output) -> Output {
        assert!(
            output.status.success(),
            "{} {}",
            output.status,
            said(&output)
        );
        output
    }

    /// Who session `name` says it was started for, as `imkr ls` lists it;
    /// `None` for nobody.
    fn by(&self, name: &str) -> Option<String> {
        let listed = World::ok(self.imkr(&["ls", "--json"]));
        let sessions: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
        sessions.as_array()?.iter().find(|s| s["name"] == name)?["by"]
            .as_str()
            .filter(|by| !by.is_empty())
            .map(str::to_owned)
    }

    /// Waits up to five seconds for session `name` to say `by`, and says
    /// what it said last.
    fn wait_by(&self, name: &str, by: &str) -> Option<String> {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let now = self.by(name);
            if now.as_deref() == Some(by) || Instant::now() > until {
                return now;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // By socket, never a bare kill-server: only this world's servers.
        for session in SESSIONS {
            let socket = self.run.join(format!("imkr/{session}.sock"));
            if socket.exists() {
                let _ = self
                    .command(&["kill-server"])
                    .env("IMKR_SOCKET", &socket)
                    .output();
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// rusty-claw starts kid, is renamed twice, then starts bee from the
/// environment its pane still has. Both hang under nanobee: bee from the
/// start, kid because the rename told it. A client too old to know of
/// renames (here: `--by` with the old name, as such a client sends it) is
/// taken under the new name as well.
#[test]
fn a_bee_started_after_two_renames_hangs_under_the_new_name() {
    let world = World::new("chain");
    World::ok(world.imkr(&["-s", "rusty-claw", "new", "--start"]));
    World::ok(world.in_pane("rusty-claw", &["-s", "kid", "new", "--start"]));
    assert_eq!(world.by("kid").as_deref(), Some("testhost:rusty-claw/0"));
    World::ok(world.imkr(&["-s", "rusty-claw", "rename-session", "rusty-nanoclaw"]));
    World::ok(world.imkr(&["-s", "rusty-nanoclaw", "rename-session", "nanobee"]));
    World::ok(world.in_pane("rusty-claw", &["-s", "bee", "new", "--start"]));
    World::ok(world.imkr(&[
        "-s",
        "old",
        "new",
        "--start",
        "--by",
        "testhost:rusty-claw/0",
    ]));
    assert_eq!(world.by("bee").as_deref(), Some("testhost:nanobee/0"));
    assert_eq!(world.by("old").as_deref(), Some("testhost:nanobee/0"));
    assert_eq!(
        world.wait_by("kid", "testhost:nanobee/0").as_deref(),
        Some("testhost:nanobee/0")
    );
}

/// A message written in the renamed session's pane is signed with the new
/// name, so the answer finds it. Told by the message kept for a machine
/// out of reach: no server of this world reads or changes it on its way.
#[test]
fn a_message_from_a_renamed_session_is_signed_with_the_new_name() {
    let world = World::new("signed");
    World::ok(world.imkr(&["-s", "rusty-claw", "new", "--start"]));
    World::ok(world.imkr(&["-s", "rusty-claw", "rename-session", "rusty-nanoclaw"]));
    World::ok(world.imkr(&["-s", "rusty-nanoclaw", "rename-session", "nanobee"]));
    let sent = World::ok(world.in_pane("rusty-claw", &["msg", "away:kid/0", "hello"]));
    assert!(said(&sent).contains("queued"), "{}", said(&sent));
    let kept = said(&World::ok(world.imkr(&["outbox"])));
    assert!(kept.contains("testhost:nanobee/0"), "{kept}");
    assert!(!kept.contains("rusty-claw"), "{kept}");
    // Answered as the message said before: the old name reaches it too.
    let read = world.imkr(&["read", "testhost:rusty-claw/0"]);
    assert!(read.status.success(), "{}", said(&read));
}

/// A session hanging under the wrong one is put under another while it
/// runs, and under none.
#[test]
fn set_parent_puts_a_running_session_under_another() {
    let world = World::new("parent");
    World::ok(world.imkr(&["-s", "kid", "new", "--start"]));
    assert_eq!(world.by("kid"), None);
    let set = World::ok(world.imkr(&["-s", "kid", "set-parent", "laptop:nanobee/0"]));
    assert!(said(&set).contains("laptop:nanobee/0"), "{}", said(&set));
    assert_eq!(world.by("kid").as_deref(), Some("laptop:nanobee/0"));
    let wrong = world.imkr(&["-s", "kid", "set-parent", "nanobee"]);
    assert!(!wrong.status.success(), "{}", said(&wrong));
    assert_eq!(world.by("kid").as_deref(), Some("laptop:nanobee/0"));
    World::ok(world.imkr(&["-s", "kid", "set-parent", "--none"]));
    assert_eq!(world.by("kid"), None);
}

/// What is kept of a session that no longer runs follows the rename too,
/// so brought back it does not hang under a dead name; and a keeper takes
/// its folder of bees along.
#[test]
fn a_rename_takes_kept_layouts_and_the_keeper_folder_along() {
    let world = World::new("kept");
    World::ok(world.imkr(&["-s", "rusty-claw", "new", "--start"]));
    World::ok(world.in_pane("rusty-claw", &["-s", "sleeper", "new", "--start"]));
    let socket = world.run.join("imkr/sleeper.sock");
    World::ok(
        world
            .command(&["kill-server"])
            .env("IMKR_SOCKET", &socket)
            .output()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(5);
    while socket.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        world.by("sleeper").as_deref(),
        Some("testhost:rusty-claw/0")
    );
    let keeper = world.root.join("state/imkr/keeper");
    std::fs::create_dir_all(keeper.join("rusty-claw")).unwrap();
    std::fs::write(keeper.join("rusty-claw/bees.json"), "[]").unwrap();
    World::ok(world.imkr(&["-s", "rusty-claw", "rename-session", "rusty-nanoclaw"]));
    World::ok(world.imkr(&["-s", "rusty-nanoclaw", "rename-session", "nanobee"]));
    assert_eq!(
        world.wait_by("sleeper", "testhost:nanobee/0").as_deref(),
        Some("testhost:nanobee/0")
    );
    assert!(keeper.join("nanobee/bees.json").is_file());
    assert!(!keeper.join("rusty-claw").exists());
}
