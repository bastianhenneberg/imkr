//! `imkr remote` and its forms. Its old name `imkr web` was accepted for
//! one release (0.21.152) and is gone: it fails like any unknown command,
//! and the usage it prints names `remote`. Run in a world of its own:
//! nothing here starts a server or reaches the desktop.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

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
            "notifications = \"off\"\nremote_listen = \"127.0.0.1:1\"\n",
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
fn the_old_name_is_gone() {
    let world = World::new("gone");
    for args in [
        &["web", "devices"][..],
        &["web", "page"],
        &["web", "state"],
        &["web", "pair"],
        &["web", "--background"],
    ] {
        let output = world.imkr(args);
        assert!(
            !output.status.success(),
            "`imkr {}` still works",
            args.join(" ")
        );
        assert!(
            err(&output).contains("unknown arguments: web"),
            "`imkr {}`: {}",
            args.join(" "),
            err(&output)
        );
        assert!(
            err(&output).contains("remote pair | devices | forget"),
            "the usage should name the new command: {}",
            err(&output)
        );
        assert!(out(&output).is_empty(), "{}", out(&output));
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

/// A config and state from before the rename (`web`, `web-devices.json`):
/// the first imkr renames them, and the paired device is still there.
#[test]
fn old_web_settings_and_devices_are_renamed_once() {
    let world = World::new("migrate");
    let config = world.dir.join("config.toml");
    std::fs::write(
        &config,
        "notifications = \"off\"\n# phones\nweb = true\nweb_listen = \"127.0.0.1:1\"\n",
    )
    .unwrap();
    let state = world.dir.join("state/imkr");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("web-devices.json"),
        r#"[{"name":"Pixel","token":"t0k3n","paired":1}]"#,
    )
    .unwrap();

    let devices = world.imkr(&["remote", "devices"]);
    assert!(devices.status.success(), "{}", err(&devices));
    assert!(
        out(&devices).starts_with("Pixel  (paired"),
        "{}",
        out(&devices)
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "notifications = \"off\"\n# phones\nremote = true\nremote_listen = \"127.0.0.1:1\"\n"
    );
    assert!(state.join("remote-devices.json").exists());
    assert!(!state.join("web-devices.json").exists());
}

/// Two free ports on loopback, for the page and the apps' TLS port.
fn free_ports() -> (u16, u16) {
    let page = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let tls = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    (
        page.local_addr().unwrap().port(),
        tls.local_addr().unwrap().port(),
    )
}

/// Runs `imkr args` in `world`, failing the test if it has not ended
/// within `secs`: a start that never returns must not hang the suite.
fn within(world: &World, args: &[&str], secs: u64) -> Output {
    let dir = &world.dir;
    let mut child = Command::new(env!("CARGO_BIN_EXE_imkr"))
        .args(args)
        .env_clear()
        .env("PATH", world.path())
        .env("HOME", dir.join("home"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("IMKR_CONFIG", dir.join("config.toml"))
        .env("IMKR_HOSTNAME", "remote-test")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > std::time::Duration::from_secs(secs) {
            let _ = child.kill();
            panic!("`imkr {}` did not return within {secs}s", args.join(" "));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

/// A process the test started, killed when the test ends, pass or fail.
struct Killed(i32);

impl Drop for Killed {
    fn drop(&mut self) {
        // SAFETY: kill only sends a signal to the process the test started.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

/// `imkr remote --background` returns once its remote serves, in a session
/// of its own, logging to `remote.log` after what is there already; a second
/// start finds it and says so.
#[test]
fn background_detaches_logs_and_starts_once() {
    let world = World::new("background");
    let (port, tls) = free_ports();
    std::fs::write(
        world.dir.join("config.toml"),
        format!(
            "notifications = \"off\"\nremote_listen = \"127.0.0.1:{port}\"\n\
             remote_tls_listen = \"127.0.0.1:{tls}\"\n"
        ),
    )
    .unwrap();
    let log = world.dir.join("state/imkr/remote.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "an earlier line\n").unwrap();

    let started = within(&world, &["remote", "--background"], 15);
    assert!(started.status.success(), "{}", err(&started));
    let said = out(&started);
    let pid: i32 = said
        .split("(process ")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(|| panic!("no process named: {said}"));
    let _remote = Killed(pid);
    assert!(
        said.contains(&format!("serves on http://127.0.0.1:{port}/")),
        "{said}"
    );
    std::net::TcpStream::connect(("127.0.0.1", port)).expect("the remote listens");
    // SAFETY: getsid only asks about a process.
    let session = unsafe { libc::getsid(pid) };
    assert_eq!(session, pid, "the remote leads a session of its own");

    let written = std::fs::read_to_string(&log).unwrap();
    assert!(written.starts_with("an earlier line\n"), "{written}");
    assert!(
        written.contains(&format!(
            "serving on http://127.0.0.1:{port}/ (imkr {}, process {pid})",
            env!("CARGO_PKG_VERSION")
        )),
        "{written}"
    );

    let again = within(&world, &["remote", "--background"], 15);
    assert!(again.status.success(), "{}", err(&again));
    assert!(
        out(&again).contains(&format!(
            "imkr remote already serves on http://127.0.0.1:{port}/ (imkr {}, process {pid})",
            env!("CARGO_PKG_VERSION")
        )),
        "{}",
        out(&again)
    );
}

/// A remote whose address is served already ends with its own status and
/// says why, instead of quietly ending as if it had served.
#[test]
fn a_remote_on_a_served_address_ends_and_says_so() {
    let world = World::new("taken");
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    std::fs::write(
        world.dir.join("config.toml"),
        format!("notifications = \"off\"\nremote_listen = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    let ended = within(&world, &["remote", "--background", "--detached"], 15);
    assert_eq!(ended.status.code(), Some(3), "{}", err(&ended));
    assert!(
        err(&ended).contains(&format!(
            "127.0.0.1:{port} is served already, by another imkr remote: this one ends"
        )),
        "{}",
        err(&ended)
    );
}
