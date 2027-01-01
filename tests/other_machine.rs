//! What imkr does when another machine answers in a way it should not. The
//! real binary in a world of its own, with a stand-in `ssh` for the other
//! machine: nothing here starts a server or reaches the desktop.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

struct World {
    dir: PathBuf,
}

impl World {
    /// A world whose `ssh` runs the shell lines `far`, with what it was
    /// asked to run in `$asked`.
    fn new(name: &str, far: &str) -> World {
        let dir = std::env::temp_dir().join(format!("imkr-far-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["bin", "home", "run", "state"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let asked = dir.join("asked").display().to_string();
        for (tool, script) in [
            ("notify-send", "exit 0".to_owned()),
            (
                "ssh",
                format!(
                    "[ \"$1\" = -G ] && {{ echo \"hostname far\"; exit 0; }}\n\
                     for asked; do :; done\necho \"$asked\" >> {asked}\n{far}"
                ),
            ),
        ] {
            let path = dir.join("bin").join(tool);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let world = World { dir };
        world.write_config("");
        for tool in ["notify-send", "ssh"] {
            let found = world
                .command("sh")
                .args(["-c", "command -v $0", tool])
                .output();
            assert_eq!(
                String::from_utf8_lossy(&found.unwrap().stdout).trim(),
                world.dir.join("bin").join(tool).display().to_string(),
                "the stand-in must come first"
            );
        }
        world
    }

    fn write_config(&self, more: &str) -> String {
        let text = format!("name = \"here\"\nnotifications = \"off\"\n{more}");
        std::fs::write(self.dir.join("config.toml"), &text).unwrap();
        text
    }

    fn command(&self, program: &str) -> Command {
        let dir = &self.dir;
        let mut command = Command::new(program);
        command
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", dir.join("bin").display()),
            )
            .env("HOME", dir.join("home"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("IMKR_CONFIG", dir.join("config.toml"))
            .env("IMKR_SOCKET", dir.join("s.sock"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .stdin(std::process::Stdio::null());
        command
    }

    fn imkr(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .output()
            .unwrap()
    }

    /// What the other machine was asked to run.
    fn asked(&self) -> String {
        std::fs::read_to_string(self.dir.join("asked")).unwrap_or_default()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// #2069: the message may have arrived, the bee may have started. It was
/// said of neither, and of the bee that imkr there is too old.
#[test]
fn an_answer_cut_off_leaves_open_what_happened_there() {
    let world = World::new("endless", "exec cat /dev/zero");
    for args in [
        &["msg", "far:work/0", "hello"][..],
        &["msg", "--wait", "far:work/0", "hello"],
    ] {
        let sent = world.imkr(args);
        assert!(!sent.status.success());
        let said = err(&sent);
        assert!(
            said.contains("not known whether the message arrived"),
            "{said}"
        );
    }
    // Sent again from the outbox it could come twice.
    assert!(!world.dir.join("state/imkr/outbox").exists());

    let brief = world.dir.join("brief.md");
    std::fs::write(&brief, "Look at it.\n").unwrap();
    let brief = brief.display().to_string();
    let spawned = world.imkr(&[
        "spawn",
        "bee",
        "--host",
        "far",
        "--role",
        "reviewer",
        "--commits",
        "HEAD",
        "--brief",
        &brief,
    ]);
    assert!(!spawned.status.success());
    let said = err(&spawned);
    assert!(
        said.contains("not known whether bee started there"),
        "{said}"
    );
    assert!(!said.contains("too old"), "{said}");
}

/// #2067: a config on either side that is not TOML passed for one without
/// any setting, and the sync took them all out on the other.
#[test]
fn a_broken_config_on_either_side_changes_neither() {
    let world = World::new(
        "sync",
        "case \"$asked\" in *export*) cat \"${0%/bin/ssh}/theirs\";; esac",
    );
    let theirs = |config: &str| {
        let items = serde_json::json!([{ "path": "config.toml", "modified": 9, "text": config }]);
        std::fs::write(world.dir.join("theirs"), items.to_string()).unwrap();
    };
    let sync = || world.imkr(&["settings", "sync", "far", "--yes"]);

    let good = world.write_config("session_banner = false\n");
    theirs(&good);
    let synced = sync();
    assert!(synced.status.success(), "{}", err(&synced));

    theirs(&format!("{good}broken = = 1\n"));
    assert!(!sync().status.success());
    let kept = std::fs::read_to_string(world.dir.join("config.toml")).unwrap();
    assert_eq!(kept, good);

    theirs(&good);
    world.write_config("session_banner = false\nbroken = = 1\n");
    assert!(!sync().status.success());
    assert!(!world.asked().contains("import"), "{}", world.asked());
}
