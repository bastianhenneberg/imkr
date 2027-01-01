//! Whose word a message counts as, in a session that runs: a server in a
//! world of its own, with a stand-in `ssh` for the other machine. Nothing
//! reaches the desktop, and the server is stopped by its process.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BOB: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct World {
    dir: PathBuf,
    server: Child,
}

impl World {
    /// A session that runs, its server started with `env`. The machine
    /// `far` answers with no session, and once with the outbox in the file
    /// `outbox`.
    fn new(name: &str, env: &[(&str, &str)]) -> World {
        // Short, as it holds the socket.
        let dir = PathBuf::from(format!("/tmp/imkr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["bin", "home", "run", "state/imkr/machines"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let mode = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(dir.join("run"), mode(0o700)).unwrap();
        let outbox = dir.join("outbox").display().to_string();
        let ssh = format!(
            "[ \"$1\" = -G ] && {{ echo \"hostname far\"; exit 0; }}\nfor asked; do :; done\n\
             case \"$asked\" in\n\
             *outbox*) mv {outbox} {outbox}.taken 2>/dev/null && cat {outbox}.taken;;\n\
             *ls*) echo '[]';;\n*) exit 1;;\nesac"
        );
        for (tool, script) in [("notify-send", "exit 0"), ("ssh", &ssh)] {
            let path = dir.join("bin").join(tool);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, mode(0o755)).unwrap();
        }
        std::fs::write(
            dir.join("config.toml"),
            "name = \"here\"\nnotifications = \"off\"\nhosts = [\"far\"]\nbrain_inbox = false\n",
        )
        .unwrap();
        let register = serde_json::json!([
            { "name": "bob", "id": BOB, "at": 1 },
            { "name": "laptop", "id": "c".repeat(32), "at": 1 },
        ]);
        let register_file = dir.join("state/imkr/machines/register.json");
        std::fs::write(register_file, register.to_string()).unwrap();
        for tool in ["notify-send", "ssh"] {
            let found = command(&dir, "sh")
                .args(["-c", "command -v $0", tool])
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&found.stdout).trim(),
                dir.join("bin").join(tool).display().to_string(),
                "the stand-in must come first"
            );
        }
        let server = command(&dir, env!("CARGO_BIN_EXE_imkr"))
            .arg("server")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let world = World { dir, server };
        until("the session answers", || {
            let asked = command(&world.dir, env!("CARGO_BIN_EXE_imkr"))
                .arg("mail")
                .output();
            asked.unwrap().status.success()
        });
        world
    }

    fn imkr(&self, args: &[&str]) -> String {
        let out = command(&self.dir, env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn command(dir: &std::path::Path, program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", dir.join("bin").display()),
        )
        .env("HOME", dir.join("home"))
        .env("SHELL", "/bin/sh")
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("IMKR_CONFIG", dir.join("config.toml"))
        .env("IMKR_SOCKET", dir.join("s.sock"))
        .env("IMKR_AUTHORIZED_KEYS", dir.join("authorized_keys"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .stdin(Stdio::null());
    command
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(40);
    while !done() {
        assert!(Instant::now() < end, "not within 40 s: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// #2065: a session a machine started through the gate kept the gate's
/// variable, and an agent in it could write as that machine's user.
#[test]
fn a_pane_of_a_session_started_through_the_gate_is_no_user() {
    let world = World::new("gated", &[("IMKR_GATED", BOB)]);
    let said = world.dir.join("said");
    let line = format!(
        "echo \"[$IMKR_GATED]\" > {0}.part; {1} msg --from 'the user at bob' 0 hi 2>> {0}.part; \
         mv {0}.part {0}",
        said.display(),
        env!("CARGO_BIN_EXE_imkr")
    );
    world.imkr(&["send", "--append", "--pane", "0", &line]);
    until("the pane has run it", || said.exists());
    let said = std::fs::read_to_string(said).unwrap();
    assert!(said.starts_with("[]\n"), "{said}");
    assert!(said.contains("this is a pane, not the user"), "{said}");
}
