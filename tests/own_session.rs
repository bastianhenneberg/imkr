//! A client started in a pane does not show the session that pane belongs
//! to. On 18.12.2026 a bare `imkr` typed into a pane attached to its own
//! session: the session shrank to the pane inside it and the server drew
//! it again without end, dozens of windows one behind the other. Here
//! `imkr`, `imkr attach`, `imkr -s OWN` and `imkr -s OWN --host HERE` are
//! typed into a pane and refused, and other sessions, here and through
//! ssh, are still shown from a pane.
//!
//! Nothing of the desktop is reached: notifications off, a fake
//! `notify-send` and `ssh` first on PATH (that ssh goes through `imkr
//! gate`, as to a paired machine), the buses pointed at nothing,
//! an own HOME, state and runtime directory.

#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const SESSIONS: [&str; 2] = ["alpha", "beta"];

struct World {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-own-{name}-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-own-{name}-{id}-run"));
        for dir in [&root, &run] {
            let _ = std::fs::remove_dir_all(dir);
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let world = World { root, run, bin };
        world.script("notify-send", "exit 0");
        // ssh to this very machine, paired: the command goes through
        // `imkr gate` as `authorized_keys` has it, with what ssh would give
        // it, none of the caller's imkr variables.
        world.script(
            "ssh",
            "for a; do last=$a; done\n\
             SSH_ORIGINAL_COMMAND=$last exec env -u IMKR -u IMKR_PANE -u IMKR_SOCKET \
             -u IMKR_SESSION imkr gate testmachine",
        );
        // The shells in the panes type `imkr`: this test's build.
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_imkr"), world.bin.join("imkr")).unwrap();
        std::fs::write(world.root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        for (program, want) in [
            ("notify-send", world.bin.join("notify-send")),
            ("ssh", world.bin.join("ssh")),
            ("imkr", world.bin.join("imkr")),
        ] {
            let found = Command::new("/bin/sh")
                .args(["-c", &format!("command -v {program}")])
                .env("PATH", world.path())
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&found.stdout).trim(),
                want.display().to_string(),
                "the fake {program} does not come first"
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

    fn imkr(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", self.root.join("home"))
            .env("SHELL", "/bin/sh")
            .env("TERM", "xterm-256color")
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("IMKR_CONFIG", self.root.join("config.toml"))
            .env("IMKR_HOSTNAME", "testhost")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .output()
            .unwrap()
    }

    fn start(&self, session: &str) {
        let started = self.imkr(&["-s", session, "new", "--start"]);
        assert!(started.status.success(), "{}", said(&started));
    }

    /// The panes of `session`: id, program and width.
    fn panes(&self, session: &str) -> Vec<(u64, String, u64)> {
        let listed = self.imkr(&["ls", "--json"]);
        let sessions: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
        sessions
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["name"] == session)
            .flat_map(|s| s["all_panes"].as_array().cloned().unwrap_or_default())
            .map(|p| {
                (
                    p["pane"].as_u64().unwrap(),
                    p["program"].as_str().unwrap_or_default().to_owned(),
                    p["rect"]["w"].as_u64().unwrap_or_default(),
                )
            })
            .collect()
    }

    /// Types `line` into pane `pane` of `session`, with Enter.
    fn type_in(&self, session: &str, pane: u64, line: &str) {
        let pane = pane.to_string();
        let sent = self.imkr(&[
            "-s", session, "send", "--pane", &pane, "--append", "--", line,
        ]);
        assert!(sent.status.success(), "{}", said(&sent));
    }

    fn screen(&self, session: &str, pane: u64) -> String {
        said(&self.imkr(&[
            "-s",
            session,
            "read",
            "--pane",
            &pane.to_string(),
            "--lines",
            "60",
        ]))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for session in SESSIONS {
            let _ = self.imkr(&["-s", session, "kill-server"]);
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// Waits up to 20 s for `done`, true when it came.
fn until(mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    done()
}

/// A pane of `session` running a shell, ready for a line.
fn shell_pane(world: &World, session: &str) -> u64 {
    let mut pane = None;
    assert!(
        until(|| {
            pane = world
                .panes(session)
                .into_iter()
                .find(|(_, program, _)| program == "sh")
                .map(|(id, ..)| id);
            pane.is_some_and(|id| world.screen(session, id).contains('$'))
        }),
        "no shell in {session}: {:?}",
        world.panes(session)
    );
    pane.unwrap()
}

#[test]
fn a_pane_does_not_show_its_own_session() {
    let world = World::new("refused");
    world.start("alpha");
    let pane = shell_pane(&world, "alpha");
    let tries = [
        "imkr",
        "imkr attach",
        "imkr -s alpha",
        "imkr -s alpha --host testhost",
    ];
    let refusal = "showing alpha here would show it inside itself";
    for (n, line) in tries.iter().enumerate() {
        world.type_in("alpha", pane, line);
        assert!(
            until(|| world.screen("alpha", pane).matches(refusal).count() > n),
            "`{line}` was not refused; the pane shows:\n{}\npanes: {:?}",
            world.screen("alpha", pane),
            world.panes("alpha")
        );
    }
    let screen = world.screen("alpha", pane);
    assert!(
        screen.contains("imkr -s NAME") && screen.contains("env -u IMKR_PANE"),
        "the refusal does not say what to do instead:\n{screen}"
    );
    // Through ssh it says where it stopped.
    assert!(
        screen.contains("could not reach imkr on testhost: this pane belongs to session alpha"),
        "{screen}"
    );
    // Nothing nested took the pane over meanwhile.
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        world
            .panes("alpha")
            .iter()
            .all(|(_, program, _)| program == "sh"),
        "a client runs in a pane of alpha: {:?}",
        world.panes("alpha")
    );
}

#[test]
fn a_pane_still_shows_other_sessions() {
    let world = World::new("other");
    world.start("alpha");
    world.start("beta");
    let first = shell_pane(&world, "alpha");
    world.type_in("alpha", first, "imkr -s beta");
    assert!(
        until(|| world
            .panes("alpha")
            .iter()
            .any(|(id, program, _)| *id == first && program == "imkr")),
        "imkr -s beta does not run in alpha's pane: {:?}\n{}",
        world.panes("alpha"),
        world.screen("alpha", first)
    );
    // Shown: a client gave beta's panes a size.
    assert!(
        until(|| world.panes("beta").iter().any(|(_, _, width)| *width > 1)),
        "beta has no client: {:?}",
        world.panes("beta")
    );

    // And through ssh, from the other pane.
    let second = shell_pane(&world, "alpha");
    assert_ne!(first, second);
    world.type_in("alpha", second, "imkr -s beta --host testhost");
    assert!(
        until(|| world
            .panes("alpha")
            .iter()
            .any(|(id, program, _)| *id == second && program == "imkr")),
        "imkr -s beta --host testhost does not run in alpha's pane: {:?}\n{}",
        world.panes("alpha"),
        world.screen("alpha", second)
    );
    let screen = world.screen("alpha", second);
    assert!(
        !screen.contains("inside itself") && !screen.contains("could not reach"),
        "{screen}"
    );
}

/// Shown from a pane, another session's list goes on to any session but
/// the pane's own: picked there, the client stays where it is.
#[test]
fn a_client_in_a_pane_does_not_switch_to_its_own_session() {
    let world = World::new("switch");
    world.start("alpha");
    world.start("beta");
    let pane = shell_pane(&world, "alpha");
    world.type_in("alpha", pane, "imkr -s beta");
    let shows = |session: &str| {
        world
            .screen("alpha", pane)
            .contains(&format!("⬢ {session}"))
    };
    assert!(
        until(|| shows("beta")),
        "beta is not shown in alpha's pane:\n{}",
        world.screen("alpha", pane)
    );
    // Ctrl+B S: the session list, sorted, alpha first.
    let pane_id = pane.to_string();
    let list = world.imkr(&[
        "-s",
        "alpha",
        "send",
        "--pane",
        &pane_id,
        "--append",
        "--no-enter",
        "--",
        "\u{2}S",
    ]);
    assert!(list.status.success(), "{}", said(&list));
    assert!(
        until(|| world.screen("alpha", pane).contains("Sessions")),
        "no session list:\n{}",
        world.screen("alpha", pane)
    );
    let picked = world.imkr(&["-s", "alpha", "send", "--pane", &pane_id, "--key", "1"]);
    assert!(picked.status.success(), "{}", said(&picked));
    assert!(
        until(|| !world.screen("alpha", pane).contains("Sessions")),
        "the list stays open:\n{}",
        world.screen("alpha", pane)
    );
    std::thread::sleep(Duration::from_millis(1500));
    let screen = world.screen("alpha", pane);
    assert!(
        shows("beta") && !shows("alpha"),
        "the client in alpha's pane left beta:\n{screen}"
    );
}
