//! Each session's server in a cgroup of its own. systemd-oomd ends a whole
//! cgroup: on 12.12.2026 every session `imkr boot run` had brought back
//! sat in `imkr-revive.service`, and one kill under memory pressure ended
//! all of them at once. Here two sessions start, one session's cgroup is
//! killed the way oomd kills, and the other has to live on.
//!
//! The first test needs the user's real systemd (it makes two transient
//! scopes there, collected when they end) and says so when there is none.
//! Nothing else of the desktop is reached: no D-Bus session bus, no
//! notifications, an own HOME, state and runtime directory.

#![cfg(target_os = "linux")]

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
        let root = std::env::temp_dir().join(format!("imkr-scope-{name}-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-scope-{name}-{id}-run"));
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
        std::fs::write(world.root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        let fake = Command::new("/bin/sh")
            .args(["-c", "command -v notify-send"])
            .env("PATH", world.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&fake.stdout).trim(),
            world.bin.join("notify-send").display().to_string(),
            "the fake notify-send does not come first"
        );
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

    /// The process id of `session`'s server: the one running this test's
    /// binary as `server` with `IMKR_SESSION=session`.
    fn server(&self, session: &str) -> Option<u32> {
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_imkr"));
        let want = format!("IMKR_SESSION={session}");
        std::fs::read_dir("/proc")
            .ok()?
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .find(|pid| {
                std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|e| e == exe)
                    && std::fs::read(format!("/proc/{pid}/cmdline"))
                        .is_ok_and(|c| c.split(|b| *b == 0).any(|a| a == b"server"))
                    && std::fs::read(format!("/proc/{pid}/environ"))
                        .is_ok_and(|env| env.split(|b| *b == 0).any(|var| var == want.as_bytes()))
                    && std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|env| {
                        let home = format!("HOME={}", self.root.join("home").display());
                        env.split(|b| *b == 0).any(|var| var == home.as_bytes())
                    })
            })
    }

    fn log(&self, session: &str) -> String {
        std::fs::read_to_string(self.run.join(format!("imkr/{session}.log"))).unwrap_or_default()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for session in ["alpha", "beta"] {
            let _ = self.imkr(&["-s", session, "kill-server"]);
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// The cgroup (v2) `pid` runs in.
fn cgroup(pid: u32) -> String {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
    text.lines()
        .find_map(|line| line.strip_prefix("0::"))
        .unwrap()
        .to_owned()
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
        && !std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit(')')
                .next()
                .is_some_and(|s| s.trim_start().starts_with('Z'))
        })
}

#[test]
fn a_session_killed_with_its_cgroup_leaves_the_others_running() {
    let real = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let Some(manager) = real
        .map(|dir| dir.join("systemd"))
        .filter(|dir| dir.join("private").exists() && Path::new("/usr/bin/systemd-run").exists())
    else {
        eprintln!("no systemd user manager here: nothing to make a scope with, not tested");
        return;
    };
    let world = World::new("kill");
    // The user's systemd, and nothing else of the real runtime directory.
    std::os::unix::fs::symlink(&manager, world.run.join("systemd")).unwrap();
    world.start("alpha");
    world.start("beta");
    let (alpha, beta) = (
        world.server("alpha").unwrap(),
        world.server("beta").unwrap(),
    );
    let (in_alpha, in_beta) = (cgroup(alpha), cgroup(beta));
    let own = cgroup(std::process::id());

    // Checked before anything is killed: in a shared cgroup the kill below
    // would end the test and everything that shares it with the test.
    assert_ne!(in_alpha, in_beta, "both sessions share one cgroup");
    assert_ne!(in_alpha, own, "alpha runs in its starter's cgroup");
    assert_ne!(in_beta, own, "beta runs in its starter's cgroup");
    for (cg, session) in [(&in_alpha, "alpha"), (&in_beta, "beta")] {
        let unit = cg.rsplit('/').next().unwrap();
        assert!(
            unit.starts_with(&format!("imkr-{session}-"))
                && Path::new(unit)
                    .extension()
                    .is_some_and(|ext| ext == "scope"),
            "{session} runs in {cg}"
        );
        assert!(
            cg.contains("/app.slice/"),
            "{session} runs outside app.slice, which oomd watches: {cg}"
        );
        // The kernel ending one compiler in a session must not stop the
        // whole scope with it.
        let policy = Command::new("systemctl")
            .args(["--user", "show", "--property=OOMPolicy", "--value", unit])
            .env_clear()
            .env("PATH", world.path())
            .env("XDG_RUNTIME_DIR", &world.run)
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .output()
            .unwrap();
        assert_eq!(said(&policy).trim(), "continue", "{session}'s OOMPolicy");
    }

    // What systemd-oomd does to the cgroup it picks.
    std::fs::write(format!("/sys/fs/cgroup{in_alpha}/cgroup.kill"), "1").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while alive(alpha) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(alpha), "alpha's server outlived its cgroup");
    assert!(alive(beta), "beta's server died with alpha's cgroup");
    let listed = said(&world.imkr(&["ls"]));
    assert!(listed.contains("beta"), "beta does not answer: {listed}");
}

/// Where `systemd-run` refuses, the session starts anyway, without a scope,
/// and its log says so.
#[test]
fn a_session_starts_without_a_scope_when_systemd_run_refuses() {
    let world = World::new("refused");
    std::fs::create_dir_all(world.run.join("systemd")).unwrap();
    std::fs::write(world.run.join("systemd/private"), "").unwrap();
    let asked = world.root.join("systemd-run-asked");
    world.script(
        "systemd-run",
        &format!(
            "echo \"$@\" > '{}'\necho 'Failed to start transient scope unit: refused' >&2\nexit 1",
            asked.display()
        ),
    );
    world.start("alpha");
    let args = std::fs::read_to_string(&asked).unwrap_or_default();
    assert!(
        args.contains("--user --scope") && args.contains("--unit=imkr-alpha-"),
        "systemd-run was not asked for a scope: {args:?}"
    );
    assert!(world.server("alpha").is_some(), "alpha does not run");
    let log = world.log("alpha");
    assert!(
        log.contains("refused") && log.contains("without one"),
        "the log does not say it: {log}"
    );
}
