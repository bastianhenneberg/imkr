//! One unusable line in `config.toml` cost every setting in it, and the
//! CLI ran on defaults without a word: `name = "measured"` with an old
//! `sidebar = false` beside it made `imkr msg measured:x/0` take its own
//! machine for another one and reach for ssh. These tests run the real
//! binary in a world of its own, with a stand-in `ssh` that only leaves a
//! mark.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

struct World {
    dir: PathBuf,
}

impl World {
    fn new(name: &str, config: &str) -> World {
        let dir = PathBuf::from(format!(
            "{}/imkr-config-{}-{name}",
            std::env::temp_dir().display(),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["bin", "home", "run"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        for (tool, script) in [
            ("notify-send", "#!/bin/sh\nexit 0\n".to_owned()),
            (
                "ssh",
                format!(
                    "#!/bin/sh\ntouch {}\nexit 255\n",
                    dir.join("ssh-ran").display()
                ),
            ),
        ] {
            let path = dir.join("bin").join(tool);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let world = World { dir };
        world.write(config);
        world
    }

    fn config(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    fn write(&self, config: &str) {
        assert!(config.contains("notifications = \"off\""));
        std::fs::write(self.config(), config).unwrap();
    }

    /// `imkr ARGS` outside any session, its stderr not a terminal.
    fn imkr(&self, args: &[&str]) -> Output {
        self.imkr_with(&[], args)
    }

    fn imkr_with(&self, env: &[(&str, &str)], args: &[&str]) -> Output {
        let dir = &self.dir;
        let path = format!("{}:/usr/bin:/bin", dir.join("bin").display());
        let ssh = Command::new("sh")
            .args(["-c", "command -v ssh"])
            .env("PATH", &path)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&ssh.stdout).trim(),
            dir.join("bin/ssh").display().to_string(),
            "the stand-in ssh must come first"
        );
        Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", dir.join("home"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("IMKR_CONFIG", self.config())
            .env("IMKR_SOCKET", dir.join("s.sock"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .envs(env.iter().copied())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    fn ssh_ran(&self) -> bool {
        self.dir.join("ssh-ran").exists()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const BROKEN: &str =
    "notifications = \"off\"\nname = \"measured\"\nhosts = \"not-a-list\"\nsidebar = false\n";

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The name from a file with a bad line and an old one still counts:
/// `measured` is this machine, no ssh.
#[test]
fn one_bad_line_does_not_cost_the_machine_its_name() {
    let world = World::new("name", BROKEN);
    let output = world.imkr(&["msg", "measured:x/0", "hi"]);
    let err = stderr(&output);
    assert!(err.contains("session x is not running"), "{err}");
    assert!(
        !world.ssh_ran(),
        "took its own name for another machine: {err}"
    );
}

/// A command that used to run on defaults unsaid names each line, once
/// per state of the file.
#[test]
fn a_cli_command_names_the_lines_once_per_state_of_the_file() {
    let world = World::new("once", BROKEN);
    let file = world.config().display().to_string();
    let first = stderr(&world.imkr(&["msg", "measured:x/0", "hi"]));
    assert!(
        first.contains(&format!(
            "imkr: config: {file}:3: hosts: invalid type: string \"not-a-list\""
        )),
        "{first}"
    );
    assert!(
        first.contains(&format!("imkr: config: {file}:4: sidebar: old form")),
        "{first}"
    );
    assert_eq!(
        first.matches("imkr: config:").count(),
        3,
        "said once: {first}"
    );
    let again = stderr(&world.imkr(&["msg", "measured:x/0", "hi"]));
    assert!(!again.contains("imkr: config:"), "said again: {again}");
    world.write(&format!("{BROKEN}# edited\n"));
    let edited = stderr(&world.imkr(&["msg", "measured:x/0", "hi"]));
    assert!(edited.contains(&format!("{file}:3: hosts:")), "{edited}");
}

/// `imkr settings check` lists them every time and fails; a clean file
/// passes.
#[test]
fn settings_check_lists_every_line_each_time() {
    let world = World::new("check", BROKEN);
    let file = world.config().display().to_string();
    for _ in 0..2 {
        let output = world.imkr(&["settings", "check"]);
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(!output.status.success());
        assert!(out.contains(&format!("{file}:3: hosts:")), "{out}");
        assert!(out.contains(&format!("{file}:4: sidebar:")), "{out}");
        assert!(stderr(&output).contains("2 lines need a look"));
    }
    world.write("notifications = \"off\"\nname = \"measured\"\n");
    let output = world.imkr(&["settings", "check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(String::from_utf8_lossy(&output.stdout).contains("every setting applies"));
    assert!(!stderr(&output).contains("imkr: config:"));
}

/// #2077: a config that is not UTF-8 passed for none, unsaid, and a broken
/// list of accounts was written anew with the one account added.
#[test]
fn files_that_cannot_be_read_are_said_and_left() {
    let world = World::new("unread", "notifications = \"off\"\n");
    let bytes = b"notifications = \"off\"\nname = \"B\xfcro\"\n";
    std::fs::write(world.config(), bytes).unwrap();
    let said = stderr(&world.imkr(&["msg", "x/0", "hi"]));
    assert!(said.contains("could not read"), "{said}");
    assert!(said.contains("the whole file is ignored"), "{said}");
    assert!(!said.contains("every other setting applies"), "{said}");
    let check = world.imkr(&["settings", "check"]);
    assert!(!check.status.success());
    assert!(stderr(&check).contains("could not read"), "{check:?}");
    assert_eq!(std::fs::read(world.config()).unwrap(), bytes);

    world.write("notifications = \"off\"\n");
    let accounts = world.dir.join("state/imkr/accounts/accounts.toml");
    std::fs::create_dir_all(accounts.parent().unwrap()).unwrap();
    let list = "[[accounts]]\nname = \"work\"\ntool = \"claude\"\ntoken = \"sk-secret\nbroken\n";
    std::fs::write(&accounts, list).unwrap();
    for args in [
        &["account", "default", "work"][..],
        &["account", "rename", "work", "other"],
        &["account", "rm", "work"],
        &[
            "account",
            "add",
            "claude",
            "new",
            "--url",
            "https://x",
            "--token",
            "k",
        ],
        &["settings", "check"],
    ] {
        let output = world.imkr(args);
        let said = stderr(&output);
        assert!(!output.status.success(), "{args:?}");
        assert!(said.contains("accounts.toml"), "{args:?}: {said}");
        assert!(!said.contains("sk-secret"), "{args:?}: {said}");
    }
    let listed = world.imkr(&["account", "ls"]);
    assert!(listed.status.success());
    assert!(stderr(&listed).contains("accounts.toml"), "{listed:?}");
    assert_eq!(std::fs::read_to_string(&accounts).unwrap(), list);
}

/// Task #12228: plain http into the VPN went through the proxy of the
/// environment, readable to it.
#[test]
fn a_push_within_reach_goes_past_the_proxy() {
    let listen = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (hook, proxy) = (listen(), listen());
    let port = |l: &std::net::TcpListener| l.local_addr().unwrap().port();
    let config = format!(
        "notifications = \"off\"\n[push]\nwebhook = \" http://127.0.0.1:{}/hook\"\n",
        port(&hook)
    );
    let world = World::new("proxy", &config);
    let through = format!("http://127.0.0.1:{}", port(&proxy));
    for listener in [&hook, &proxy] {
        listener.set_nonblocking(true).unwrap();
    }
    let came = std::thread::scope(|scope| {
        let pushing =
            scope.spawn(|| world.imkr_with(&[("http_proxy", &through)], &["push", "test"]));
        let mut came = [0, 0];
        while !pushing.is_finished() {
            for (listener, came) in [&hook, &proxy].iter().zip(&mut came) {
                // Hung up on: curl need not wait for an answer.
                *came += usize::from(listener.accept().is_ok());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        came
    });
    assert_eq!(came, [1, 0], "the hook, the proxy");
}
