//! Whose word a message counts as, in a session that runs: a server in a
//! world of its own, with a stand-in `ssh` for the other machine. Nothing
//! reaches the desktop, and the server is stopped by its process.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BOB: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NOBODY: &str = "dddddddddddddddddddddddddddddddd";

struct World {
    dir: PathBuf,
    server: Child,
}

impl World {
    /// A session that runs, its server started with `env`. The machine
    /// `far` answers with no session, and once with the outbox in the file
    /// `outbox`.
    fn new(name: &str, env: &[(&str, &str)]) -> World {
        World::with(name, env, |_| {})
    }

    /// The same, with machines called `names` in the register besides. If one
    /// is called `far`, the host of that name is reached where the register
    /// says.
    fn beside(name: &str, env: &[(&str, &str)], names: &[&str]) -> World {
        World::with(name, env, |dir| {
            let state = dir.join("state/imkr");
            let file = state.join("machines/register.json");
            let text = std::fs::read_to_string(&file).unwrap();
            let mut register: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
            for (n, name) in names.iter().enumerate() {
                let id = format!("{n:032}");
                register.push(serde_json::json!({ "name": name, "id": id, "at": 1 }));
            }
            std::fs::write(file, serde_json::to_string(&register).unwrap()).unwrap();
            if names.contains(&"far") {
                let routes = serde_json::json!({ "far": { "address": "100.64.0.9" } });
                std::fs::write(state.join("host-routes.json"), routes.to_string()).unwrap();
            }
        })
    }

    /// The same, with the files `prepare` changes before the server starts.
    /// The machine `bob` is never reached.
    fn with(name: &str, env: &[(&str, &str)], prepare: impl FnOnce(&Path)) -> World {
        // Short, as it holds the socket.
        let dir = PathBuf::from(format!("/tmp/imkr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["bin", "home", "run/imkr", "state/imkr/machines"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let mode = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(dir.join("run"), mode(0o700)).unwrap();
        let outbox = dir.join("outbox").display().to_string();
        let ssh = format!(
            "if [ \"$1\" = -G ]; then for host; do :; done\n\
             [ \"$host\" = carol ] || host=far; echo \"hostname $host\"; exit 0; fi\n\
             case \" $* \" in *\" bob \"*) exit 255;; esac\nfor asked; do :; done\n\
             case \"$asked\" in\n\
             *outbox*returned*) cat >> {outbox}.returned;;\n\
             *outbox*) mv {outbox} {outbox}.taken 2>/dev/null && cat {outbox}.taken;;\n\
             *ls*) case \" $* \" in *\" 100.64.0.9 \"*) cat {ls} 2>/dev/null || echo '[]';;\n\
             *) echo '[]';; esac;;\n*) exit 1;;\nesac",
            ls = dir.join("ls").display()
        );
        for (tool, script) in [("notify-send", "exit 0"), ("ssh", &ssh)] {
            let path = dir.join("bin").join(tool);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, mode(0o755)).unwrap();
        }
        std::fs::write(
            dir.join("config.toml"),
            "name = \"here\"\nnotifications = \"off\"\nhosts = [\"far\"]\nbrain_inbox = false\nextra_agents = [\"cat\"]\n",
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
        prepare(&dir);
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

    /// The same, asked by the machine `login` through the gate.
    fn gated(&self, login: &str, args: &[&str]) -> Output {
        command(&self.dir, env!("CARGO_BIN_EXE_imkr"))
            .env("IMKR_GATED", login)
            .args(args)
            .output()
            .unwrap()
    }
}

impl World {
    /// Puts messages for pane 0 (session, text, sender) into the outbox the
    /// other machine answers with.
    fn hold(&self, messages: &[(Option<&str>, &str, &str)]) {
        let at = now();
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

fn command(dir: &Path, program: &str) -> Command {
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
        .env("IMKR_SOCKET", dir.join("run/imkr/default.sock"))
        .env("IMKR_AUTHORIZED_KEYS", dir.join("authorized_keys"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .stdin(Stdio::null());
    command
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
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
         {1} msg --from 'From the user at here' 0 hello; \
         mv {0}.part {0}",
        said.display(),
        env!("CARGO_BIN_EXE_imkr")
    );
    world.imkr(&["send", "--append", "--pane", "0", &line]);
    until("the pane has run it", || said.exists());
    let said = std::fs::read_to_string(said).unwrap();
    assert!(said.starts_with("[]\n"), "{said}");
    assert!(said.contains("this is a pane, not the user"), "{said}");
    // Other words come with the address of the pane (#2082).
    let log = world.imkr(&["mail"]);
    assert!(log.contains("From the user at here ("), "{log}");
    assert!(log.contains("here:default/0) (for pane 0)"), "{log}");
}

/// #2076: what another machine held for this one was delivered in the name
/// of whoever it said, the user here too. It is its own user's, under the name
/// it is reached by, and was lost when it or another machine had other names.
#[test]
fn an_outbox_elsewhere_speaks_for_its_own_user_only() {
    // The machine was installed anew: an old one of its name is known.
    let world = World::beside("outbox", &[], &["Far"]);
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
    for delivered in [
        "the user at far (for pane 0)  one",
        "the user at far (for pane 0)  two",
        "the user at far (for pane 0)  three",
        "claude@far:x/0 (for pane 0)  four",
    ] {
        assert!(log.contains(delivered), "{log}");
    }
    assert!(!world.dir.join("outbox.returned").exists());
}

/// The sender had read "queued, nothing more to do". What is not delivered
/// goes back: a user's word from one of two machines of a name that only the
/// register brought, and anything for a pane that is not there.
#[test]
fn what_an_outbox_held_and_is_not_delivered_goes_back() {
    let world = World::beside("back", &[], &["far"]);
    let other = world.dir.join("other");
    let listener = UnixListener::bind(other.with_extension("sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    world.hold(&[
        (None, "one", "the user at far"),
        (Some("gone"), "two", "claude@far:x/0"),
        // The socket of another program.
        (Some(other.to_str().unwrap()), "four", "claude@far:x/0"),
        // No sender, but words that pass for someone's (#2082).
        (None, "five", "From the user at here"),
        (None, "three", "claude@far:x/0"),
    ]);
    let back = world.dir.join("outbox.returned");
    let mut returned = Vec::new();
    until("all four are back", || {
        let text = std::fs::read_to_string(&back).unwrap_or_default();
        returned = serde_json::Deserializer::from_str(&text)
            .into_iter::<serde_json::Value>()
            .flatten()
            .collect();
        returned.len() == 4
    });
    assert_eq!(
        (&returned[0]["text"], &returned[1]["text"]),
        (&"one".into(), &"two".into())
    );
    assert!(listener.accept().is_err(), "imkr went to another program");
    let why = returned[0]["returned"].as_str().unwrap();
    assert!(why.contains("two machines are or were called far"), "{why}");
    // Why, but not where things are here.
    let why = returned[1]["returned"].as_str().unwrap();
    assert!(why.contains("session gone does not answer"), "{why}");
    assert!(!why.contains("sock"), "{why}");
    let why = returned[3]["returned"].as_str().unwrap();
    assert!(why.contains("From the user at here"), "{why}");
    let mut log = String::new();
    until("the last message is here", || {
        log = world.imkr(&["mail"]);
        log.contains("claude@far:x/0 (for pane 0)  three")
    });
    assert!(
        log.contains("the user at far was refused at pane 0"),
        "{log}"
    );
}

/// And there it is kept, shown, and told where the sender sees it.
#[test]
fn a_message_that_came_back_is_told() {
    let world = World::new("told", &[]);
    for (text, from) in [
        ("one", "the user at here"),
        ("two", "claude@here:default/0"),
        ("three", "claude@here:ended/0"),
    ] {
        let message = serde_json::json!({
            "machine": "far", "session": "work", "who": "3",
            "text": text, "from": from, "at": 1, "returned": "not delivered: no\u{1b} pane 3",
        });
        let mut taking = command(&world.dir, env!("CARGO_BIN_EXE_imkr"))
            .args(["outbox", "returned"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = taking.stdin.take().unwrap();
        stdin.write_all(message.to_string().as_bytes()).unwrap();
        drop(stdin);
        assert!(taking.wait().unwrap().success());
    }
    let shown = world.imkr(&["outbox"]);
    for text in ["one", "two", "three"] {
        let lines: Vec<_> = shown.lines().filter(|l| l.ends_with(text)).collect();
        assert!(
            matches!(lines[..], [l] if l.contains("came back, for far:work/3")),
            "{shown}"
        );
    }
    assert!(shown.contains("not delivered: no pane 3"), "{shown}");
    // Not handed out again, and in the log of the pane that wrote it.
    assert_eq!(world.imkr(&["outbox", "take", "far"]).trim(), "[]");
    let log = world.imkr(&["mail"]);
    let told = "your message from pane 0 to far:work/3 has NOT arrived: not delivered: no pane 3";
    assert_eq!(log.matches(told).count(), 1, "{log}");
}

/// After an install sessions run on with the older imkr until they are
/// updated. One hangs up on the note it does not know: the message is
/// refused all the same, and what comes after it still arrives.
#[test]
fn a_session_too_old_for_the_note_still_does_not_get_the_message() {
    let world = World::beside("old", &[], &["far"]);
    let dir = world.dir.join("run/imkr");
    // Reads what it is asked and hangs up, as an older server does with a
    // request it cannot read.
    let old = UnixListener::bind(dir.join("old.sock")).unwrap();
    old.set_nonblocking(true).unwrap();
    world.hold(&[
        (Some("old"), "one", "the user at far"),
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
        matches!(notes[..], [one] if one.contains("the user at far")),
        "{asked:?}"
    );
    assert!(
        matches!(messages[..], [two] if two.contains("claude@far:x/0")),
        "{asked:?}"
    );
    assert!(!world.imkr(&["mail"]).contains("the user at far"));
    let log = std::fs::read_to_string(world.dir.join("log")).unwrap();
    assert!(log.contains("its session could not note it"), "{log}");
}

/// A machine installed anew, its old self taken out and paired again, was
/// dropped within a minute, and with it that it had proved its address.
#[test]
fn a_machine_taken_out_leaves_the_host_to_the_one_that_has_its_name() {
    let anew = "e".repeat(32);
    let world = World::with("taken", &[], |dir| {
        let state = dir.join("state/imkr");
        let register = serde_json::json!([
            { "name": "bob", "id": BOB, "at": 1, "removed": true },
            { "name": "bob", "id": anew, "at": 2 },
            { "name": "gone", "id": "a".repeat(32), "at": 1, "removed": true },
        ]);
        std::fs::write(state.join("machines/register.json"), register.to_string()).unwrap();
        let ids = serde_json::json!({ "bob": { "id": anew, "paired": "100.64.0.2" } });
        std::fs::write(state.join("machines/ids.json"), ids.to_string()).unwrap();
        std::fs::write(state.join("hosts"), "bob\ngone\n").unwrap();
    });
    let state = world.dir.join("state/imkr");
    let hosts = || std::fs::read_to_string(state.join("hosts")).unwrap();
    until("the server has looked at the register", || {
        !hosts().contains("gone")
    });
    assert!(hosts().contains("bob"), "{}", hosts());
    let ids = std::fs::read_to_string(state.join("machines/ids.json")).unwrap();
    assert!(ids.contains("100.64.0.2"), "{ids}");
}

/// #2082: a paired machine that wrote to the keeper about an answer, or
/// answered a question, did so as the user at this one.
#[test]
fn answers_through_the_gate_are_from_the_user_there() {
    let world = World::new("answers", &[]);
    // `cat` counts as an agent here: the keeper.
    world.imkr(&["send", "--append", "--pane", "0", "cat"]);
    until("the keeper runs", || {
        world
            .imkr(&["list", "--json"])
            .contains("\"program\": \"cat\"")
    });
    world.imkr(&["answer", "add", "--q", "how far?", "done"]);
    for n in ["one", "two", "three"] {
        world.imkr(&["question", "add", n]);
    }
    for args in [
        &["answer", "reply", "A1", "reply by bob"][..],
        &["answer", "reply", "A1", "--by", "here", "reply by phone"],
        &["question", "answer", "F1", "answer by bob"],
        &[
            "question",
            "answer",
            "F2",
            "--open",
            "--by",
            "here",
            "answer by phone",
        ],
    ] {
        let out = world.gated(BOB, args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        // Who is not known has no user here.
        let out = world.gated(NOBODY, args);
        assert!(!out.status.success(), "{args:?}");
    }
    let log = world.imkr(&["mail", "--json"]);
    let log: serde_json::Value = serde_json::from_str(&log).unwrap();
    let told: Vec<(&str, &str)> = log["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["what"] == "message")
        .map(|n| (n["peer"].as_str().unwrap(), n["text"].as_str().unwrap()))
        .collect();
    let wanted = [
        ("the user on bob", "reply by bob"),
        ("the user on here, through bob", "reply by phone"),
        (
            "here:default/questions",
            "(paired device bob): answer by bob",
        ),
        (
            "here:default/questions",
            "(paired device here, through bob): answer by phone",
        ),
    ];
    assert_eq!(told.len(), wanted.len(), "{told:?}");
    for ((peer, text), (from, said)) in told.iter().zip(wanted) {
        assert!(*peer == from && text.contains(said), "{told:?}");
    }
    // The user here is still the user here.
    world.imkr(&["answer", "reply", "A1", "by hand"]);
    assert!(world.imkr(&["mail"]).contains("the user on here (for"));
}

/// #2082: a machine named another one and got what was held for that.
#[test]
fn a_machine_takes_its_own_messages_out_of_the_outbox_only() {
    let world = World::new("take", &[]);
    let dir = world.dir.join("state/imkr/outbox");
    std::fs::create_dir_all(&dir).unwrap();
    let at = now();
    for to in ["laptop", "bob"] {
        let message = serde_json::json!({
            "machine": to, "session": null, "who": "0",
            "text": format!("for {to}"), "from": "claude@here:x/0", "at": at,
        });
        std::fs::write(dir.join(format!("{to}.json")), message.to_string()).unwrap();
    }
    let take = |login, name| {
        let out = world.gated(login, &["outbox", "take", name]);
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert_eq!(take(NOBODY, "laptop"), "");
    // Also asked under a name that is news here.
    let got = take(BOB, "laptop");
    assert!(
        got.contains("for bob") && !got.contains("for laptop"),
        "{got}"
    );
    let got = take(&"c".repeat(32), "laptop");
    assert!(got.contains("for laptop"), "{got}");
}

/// #2082: a machine installed anew has a new id and its old name. It speaks
/// for its user once the old one is taken out, and stays a host here.
#[test]
fn a_machine_installed_anew_speaks_once_the_old_one_is_out() {
    let anew = "e".repeat(32);
    let world = World::with("anew", &[], |dir| {
        let state = dir.join("state/imkr");
        let register = serde_json::json!([
            { "name": "bob", "id": BOB, "at": 1 },
            { "name": "bob", "id": anew, "at": 2 },
        ]);
        std::fs::write(state.join("machines/register.json"), register.to_string()).unwrap();
        let ids = serde_json::json!({ "bob": { "id": BOB } });
        std::fs::write(state.join("machines/ids.json"), ids.to_string()).unwrap();
        std::fs::write(state.join("hosts"), "bob\n").unwrap();
    });
    for login in [BOB, &anew] {
        let out = world.gated(login, &["msg", "0", "too early"]);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains(BOB) && said.contains(&anew), "{said}");
        assert!(said.contains("imkr hosts rm ID"), "{said}");
    }
    assert!(!world.imkr(&["mail"]).contains("the user at bob"));
    let listed = world.imkr(&["hosts"]);
    assert!(listed.contains("two machines are called bob"), "{listed}");

    world.imkr(&["hosts", "rm", BOB]);
    let listed = world.imkr(&["hosts"]);
    assert!(!listed.contains("two machines"), "{listed}");
    assert!(world.gated(&anew, &["msg", "0", "now"]).status.success());
    let gone = world.gated(BOB, &["msg", "0", "then"]);
    let said = String::from_utf8_lossy(&gone.stderr).into_owned();
    assert!(said.contains("taken out here"), "{said}");
    let mail = world.imkr(&["mail"]);
    let from: Vec<_> = mail
        .lines()
        .filter(|l| l.contains("the user at bob"))
        .collect();
    assert!(
        matches!(from[..], [line] if line.ends_with("now")),
        "{mail}"
    );

    let hosts = std::fs::read_to_string(world.dir.join("state/imkr/hosts")).unwrap();
    assert_eq!(hosts, "bob\n");
}

/// #2082: a paired machine could say where another one is, or make up one of
/// its name. What was meant for that one then went to it, and it was heard as
/// the user there.
#[test]
fn a_host_stays_where_its_own_machine_is() {
    let carol = "e".repeat(32);
    let world = World::with("moved", &[], |dir| {
        let state = dir.join("state/imkr");
        let register = serde_json::json!([
            { "name": "bob", "id": BOB, "at": 1 },
            { "name": "carol", "id": carol, "at": 1, "address": "100.64.0.2" },
            { "name": "gone", "id": "a".repeat(32), "at": 1, "removed": true },
        ]);
        std::fs::write(state.join("machines/register.json"), register.to_string()).unwrap();
        let ids = serde_json::json!({ "carol": { "id": carol } });
        std::fs::write(state.join("machines/ids.json"), ids.to_string()).unwrap();
        let routes = serde_json::json!({ "carol": { "address": "100.64.0.2" } });
        std::fs::write(state.join("host-routes.json"), routes.to_string()).unwrap();
        std::fs::write(state.join("hosts"), "carol\ngone\n").unwrap();
        // bob logs in and tells its register.
        let said = serde_json::json!([
            { "name": "carol", "id": carol, "at": now(), "address": "100.64.0.9" },
            { "name": "carol", "id": "f".repeat(32), "at": now(), "address": "100.64.0.9" },
        ]);
        let out = command(dir, env!("CARGO_BIN_EXE_imkr"))
            .env("IMKR_GATED", BOB)
            .env("IMKR_HOSTS_TOO", said.to_string())
            .args(["ls", "--json"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    });
    let state = world.dir.join("state/imkr");
    let register = std::fs::read_to_string(state.join("machines/register.json")).unwrap();
    assert!(register.contains(&"f".repeat(32)), "{register}");
    until("the server has looked at the register", || {
        !std::fs::read_to_string(state.join("hosts"))
            .unwrap()
            .contains("gone")
    });
    let routes = std::fs::read_to_string(state.join("host-routes.json")).unwrap();
    assert!(
        routes.contains("100.64.0.2") && !routes.contains("100.64.0.9"),
        "{routes}"
    );
}

/// #2082: nor by answering with the id of another machine.
#[test]
fn a_machine_that_answers_as_another_one_does_not_take_its_place() {
    // A host here whose address is not known, and no host, but at an address.
    for (session, address) in [("as-host", ""), ("as-known", "100.64.0.2")] {
        let carol = "e".repeat(32);
        let world = World::with(session, &[], |dir| {
            let state = dir.join("state/imkr");
            let register = serde_json::json!([
                { "name": "carol", "id": carol, "at": 1, "address": address },
            ]);
            std::fs::write(state.join("machines/register.json"), register.to_string()).unwrap();
            let routes = serde_json::json!({ "far": { "address": "100.64.0.9" } });
            std::fs::write(state.join("host-routes.json"), routes.to_string()).unwrap();
            if address.is_empty() {
                let ids = serde_json::json!({ "carol": { "id": carol } });
                std::fs::write(state.join("machines/ids.json"), ids.to_string()).unwrap();
            }
            // What an imkr answers, with carol's id for its own.
            let out = command(dir, env!("CARGO_BIN_EXE_imkr"))
                .env("IMKR_HOSTS_TOO", "[]")
                .args(["ls", "--json"])
                .output()
                .unwrap();
            let mut said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            said[0]["machine_id"] = carol.clone().into();
            said[0]["machines"] = serde_json::json!([
                { "name": "zoe", "id": "f".repeat(32), "at": now() },
            ]);
            std::fs::write(dir.join("ls"), said.to_string()).unwrap();
        });
        let file = world.dir.join("state/imkr/machines/register.json");
        let mut register = String::new();
        until("far has answered", || {
            register = std::fs::read_to_string(&file).unwrap();
            register.contains("zoe")
        });
        assert!(!register.contains("100.64.0.9"), "{session}: {register}");
    }
}
