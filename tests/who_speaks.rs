//! Whose word a message counts as, in a session that runs: a server in a
//! world of its own, with a stand-in `ssh` for the other machine. Nothing
//! reaches the desktop, and the server is stopped by its process.

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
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
        // What `far` answered last: the id of `laptop`, as its own.
        let ids = serde_json::json!({ "far": { "id": "c".repeat(32) } });
        std::fs::write(dir.join("state/imkr/machines/ids.json"), ids.to_string()).unwrap();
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
            .stderr(std::fs::File::create(dir.join("log")).unwrap())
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

impl World {
    /// Puts messages for pane 0 (session, text, sender) into the outbox the
    /// other machine answers with.
    fn hold(&self, messages: &[(Option<&str>, &str, &str)]) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let held: Vec<_> = messages
            .iter()
            .map(|(session, text, from)| {
                serde_json::json!({
                    "machine": "here", "session": session, "who": "0",
                    "text": text, "from": from, "at": at,
                })
            })
            .collect();
        let part = self.dir.join("outbox.part");
        std::fs::write(&part, serde_json::to_string(&held).unwrap()).unwrap();
        std::fs::rename(&part, self.dir.join("outbox")).unwrap();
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

/// #2076: what another machine held for this one was delivered in the name
/// of whoever it said, the user here too.
#[test]
fn an_outbox_elsewhere_speaks_for_its_own_user_only() {
    let world = World::new("outbox", &[]);
    world.hold(&[
        (None, "one", "the user at laptop"),
        (None, "two", "the user at here"),
        (None, "three", "the user at far"),
        (None, "four", "claude@far:x/0"),
    ]);
    let mut log = String::new();
    until("the last message is here", || {
        log = world.imkr(&["mail"]);
        log.contains("four")
    });
    for (text, from) in [("one", "the user at laptop"), ("two", "the user at here")] {
        let refused = format!("{from} was refused at pane 0, not delivered: far held it");
        let lines: Vec<_> = log.lines().filter(|l| l.ends_with(text)).collect();
        assert!(
            matches!(lines[..], [line] if line.contains(&refused)),
            "{log}"
        );
    }
    for delivered in [
        "the user at far (for pane 0)  three",
        "claude@far:x/0 (for pane 0)  four",
    ] {
        assert!(log.contains(delivered), "{log}");
    }
}

/// After an install sessions run on with the older imkr until they are
/// updated. One hangs up on the note it does not know: the message is
/// refused all the same, and what comes after it still arrives.
#[test]
fn a_session_too_old_for_the_note_still_does_not_get_the_message() {
    let world = World::new("old", &[]);
    let dir = world.dir.join("run/imkr");
    std::fs::create_dir_all(&dir).unwrap();
    // Reads what it is asked and hangs up, as an older server does with a
    // request it cannot read.
    let old = UnixListener::bind(dir.join("old.sock")).unwrap();
    old.set_nonblocking(true).unwrap();
    world.hold(&[
        (Some("old"), "one", "the user at laptop"),
        (Some("old"), "two", "claude@far:x/0"),
        (None, "three", "claude@far:x/0"),
    ]);
    let mut asked = Vec::new();
    until("the last message is here", || {
        while let Ok((mut stream, _)) = old.accept() {
            stream.set_nonblocking(false).unwrap();
            let mut part = [0; 4096];
            let n = stream.read(&mut part).unwrap();
            asked.push(String::from_utf8_lossy(&part[..n]).into_owned());
        }
        world.imkr(&["mail"]).contains("three")
    });
    let of = |cmd: &str| -> Vec<&String> {
        let cmd = format!("\"cmd\":\"{cmd}\"");
        asked.iter().filter(|a| a.contains(&cmd)).collect()
    };
    let (notes, messages) = (of("not-taken"), of("message"));
    assert!(
        matches!(notes[..], [one] if one.contains("the user at laptop")),
        "{asked:?}"
    );
    assert!(
        matches!(messages[..], [two] if two.contains("claude@far:x/0")),
        "{asked:?}"
    );
    assert!(!world.imkr(&["mail"]).contains("the user at laptop"));
    let log = std::fs::read_to_string(world.dir.join("log")).unwrap();
    assert!(log.contains("its session could not note it"), "{log}");
}
