//! `imkr web` is now `imkr remote`. The new name parses every form, the
//! old one still works for one release (ai-brain-harness runs
//! `imkr web page|state|send`) and says once on stderr that it moved;
//! the new name says nothing of the kind. Run in a world of its own:
//! nothing here starts a server or reaches the desktop.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

const MOVED: &str = "imkr web is now imkr remote";

struct World {
    dir: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        static WORLDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = WORLDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = PathBuf::from(format!(
            "/tmp/imkr-remote-{}-{n}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["bin", "home", "run", "state"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let notify = dir.join("bin/notify-send");
        std::fs::write(&notify, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&notify, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "notifications = \"off\"\nweb_listen = \"127.0.0.1:1\"\n",
        )
        .unwrap();
        let world = World { dir };
        let resolved = Command::new("sh")
            .args(["-c", "command -v notify-send"])
            .env_clear()
            .env("PATH", world.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&resolved.stdout).trim(),
            notify.display().to_string(),
            "the fake notify-send must come first"
        );
        world
    }

    fn path(&self) -> String {
        format!("{}:/usr/bin:/bin", self.dir.join("bin").display())
    }

    fn imkr(&self, args: &[&str]) -> Output {
        let dir = &self.dir;
        Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", dir.join("home"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("IMKR_CONFIG", dir.join("config.toml"))
            .env("IMKR_SOCKET", dir.join("none.sock"))
            .env("IMKR_HOSTNAME", "remote-test")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn remote_parses_its_forms() {
    let world = World::new("forms");
    let devices = world.imkr(&["remote", "devices"]);
    assert!(devices.status.success(), "{}", err(&devices));
    assert!(
        out(&devices).contains("`imkr remote pair` pairs one"),
        "{}",
        out(&devices)
    );
    assert!(!err(&devices).contains(MOVED), "{}", err(&devices));

    let pair = world.imkr(&["remote", "pair"]);
    assert!(pair.status.success(), "{}", err(&pair));
    assert!(out(&pair).contains("Pairing code: "), "{}", out(&pair));
    assert!(
        out(&pair).contains("http://127.0.0.1:1/pair?code="),
        "{}",
        out(&pair)
    );

    let forget = world.imkr(&["remote", "forget", "nobody"]);
    assert!(!forget.status.success());
    assert!(
        err(&forget).contains("see `imkr remote devices`"),
        "{}",
        err(&forget)
    );

    let page = world.imkr(&["remote", "page"]);
    assert!(page.status.success(), "{}", err(&page));
    assert!(out(&page).contains("<html"), "no page");

    let state = world.imkr(&["remote", "state"]);
    assert!(state.status.success(), "{}", err(&state));
    let state: serde_json::Value = serde_json::from_slice(&state.stdout).unwrap();
    assert!(state.get("sessions").is_some(), "{state}");

    let wrong = world.imkr(&["remote", "nonsense"]);
    assert!(!wrong.status.success());
    assert!(
        err(&wrong).contains("usage: imkr remote [--listen ADDR[:PORT]]"),
        "{}",
        err(&wrong)
    );
}

#[test]
fn the_old_name_still_works_and_says_it_moved() {
    let world = World::new("alias");
    for args in [
        &["web", "devices"][..],
        &["web", "page"],
        &["web", "state"],
        &["web", "pair"],
    ] {
        let output = world.imkr(args);
        assert!(
            output.status.success(),
            "`imkr {}` failed: {}",
            args.join(" "),
            err(&output)
        );
        assert_eq!(
            err(&output).matches(MOVED).count(),
            1,
            "`imkr {}` should say once that it moved: {}",
            args.join(" "),
            err(&output)
        );
        assert!(!out(&output).contains(MOVED), "the hint is for stderr only");
    }
}

#[test]
fn the_old_name_is_not_in_the_help() {
    let world = World::new("help");
    let help = world.imkr(&["--help"]);
    let text = out(&help) + &err(&help);
    assert!(text.contains("remote pair | devices | forget"), "{text}");
    assert!(!text.contains("  web "), "{text}");
}
