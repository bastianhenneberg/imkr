//! An agent started by the agent of a pane inherits `IMKR_PANE`, and its
//! hooks report to that pane: a `codex exec` run by Claude Code (#1972).
//! Measured before the fix: the pane took Codex's session, looked done while
//! Claude worked on, handed Claude's mail to Codex, and the Wabe was told
//! that Claude's session ended and a "Claude" with Codex's session began.
//!
//! Here a fake agent is the pane's program and reports by hook as the real
//! one does (Claude Code without `--agent`, Codex with `--agent codex`); it
//! starts a fake agent of the other kind as its child, which reports with a
//! session of its own. A fake Wabe listens on this world's socket.
//!
//! Nothing of the desktop is reached: no D-Bus, no notifications, an own
//! HOME, state and runtime directory, and the real Wabe's socket is not in
//! that runtime directory.

#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const SESSION: &str = "foreign-hook";

struct World {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-foreign-hook-{id}-{name}"));
        let run = root.join("run");
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        for dir in [&run, &bin, &root.join("home")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let world = World { root, run, bin };
        world.script("notify-send", "exit 0");
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_imkr"), world.bin.join("imkr")).unwrap();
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

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let file = self.bin.join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        file
    }

    fn path(&self) -> String {
        format!("{}:/usr/bin:/bin", self.bin.display())
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn imkr(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(["-s", SESSION])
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

    fn ok(&self, args: &[&str]) -> String {
        let out = self.imkr(args);
        assert!(
            out.status.success(),
            "imkr {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Pane 0 as `imkr list` shows it.
    fn pane(&self) -> serde_json::Value {
        self.pane_at(0)
    }

    fn pane_at(&self, pane: u32) -> serde_json::Value {
        let panes: serde_json::Value = serde_json::from_str(&self.ok(&["list", "--json"])).unwrap();
        panes
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["pane"] == pane)
            .cloned()
            .unwrap_or_else(|| panic!("no pane {pane}: {panes}"))
    }

    /// A Wabe on this world's socket: answers every request and sends each
    /// to the receiver.
    fn wabe(&self) -> Receiver<serde_json::Value> {
        let dir = self.run.join("wabe");
        std::fs::create_dir_all(&dir).unwrap();
        let listener = UnixListener::bind(dir.join("wabe.sock")).unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let reader = BufReader::new(stream.try_clone().unwrap());
                    for line in reader.lines() {
                        let Ok(line) = line else { return };
                        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                        let answer = match value.get("id") {
                            Some(id) => format!("{{\"id\":{id},\"ok\":{{\"session\":null}}}}\n"),
                            // Protocol 2 only, as imkr speaks it.
                            None if value["wabe"] == 2 && value["program"] == "imkr" => {
                                "{\"wabe\":2,\"daemon\":\"0.8.0\",\"features\":[]}\n".to_owned()
                            }
                            None => panic!("not a hello of protocol 2: {value}"),
                        };
                        if value.get("id").is_some() && tx.send(value).is_err() {
                            return;
                        }
                        if stream.write_all(answer.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        rx
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // This world's own socket: its XDG_RUNTIME_DIR, no inherited IMKR_*.
        let _ = self.imkr(&["kill-server"]);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until(what: &str, test: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(30);
    while !test() {
        assert!(Instant::now() < until, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The shell lines of a hook of `agent` reporting `state` for `event` with
/// `session`, its output into `out`: Claude Code's hooks pass no
/// `--agent`, Codex's pass `--agent codex` (`imkr hooks --install`).
fn hook(agent: &str, state: &str, event: &str, session: &str, out: &Path) -> String {
    let flag = if agent == "codex" {
        " --agent codex"
    } else {
        ""
    };
    let json = serde_json::json!({
        "hook_event_name": event,
        "session_id": session,
        "transcript_path": format!("/fake/{session}.jsonl"),
        "prompt": "go on",
    });
    format!(
        "printf '%s' '{json}' | imkr status {state}{flag} > '{}'\n",
        out.display()
    )
}

/// The pane runs `outer`, which starts `inner` as its child: the inner
/// one's hooks change nothing of the pane and get none of its mail; the
/// outer one's own `Stop` still gets the message waiting for it.
fn a_child_agents_hooks_leave_the_pane_alone(outer: &str, inner: &str) {
    let world = World::new(outer);
    let reports = world.wabe();
    let wait = |name: &str| {
        format!(
            "while [ ! -e '{}' ]; do sleep 0.05; done\n",
            world.file(name).display()
        )
    };
    let (own, child) = (format!("{outer}-PANE"), format!("{inner}-CHILD"));
    let inner_script = world.script(
        &format!("inner-{inner}"),
        &[
            hook(
                inner,
                "working",
                "UserPromptSubmit",
                &child,
                &world.file("inner-prompt.out"),
            ),
            hook(inner, "idle", "Stop", &child, &world.file("inner-stop.out")),
        ]
        .concat(),
    );
    let outer_script = world.script(
        outer,
        &[
            hook(
                outer,
                "idle",
                "SessionStart",
                &own,
                &world.file("outer-start.out"),
            ),
            // Its prompt: it fetches mail by hook from now on, and is
            // working, so nothing is typed into it.
            hook(
                outer,
                "working",
                "UserPromptSubmit",
                &own,
                &world.file("outer-prompt.out"),
            ),
            format!("touch '{}'\n", world.file("ready").display()),
            wait("go"),
            format!(
                "'{}'\ntouch '{}'\n",
                inner_script.display(),
                world.file("inner-done").display()
            ),
            wait("own-stop"),
            hook(outer, "idle", "Stop", &own, &world.file("outer-stop.out")),
            "while :; do sleep 0.1; done\n".to_owned(),
        ]
        .concat(),
    );
    let script = outer_script.display().to_string();
    world.ok(&["new", "--start", "--window", "0", "--", &script]);
    wait_until("the pane's agent reported", || world.file("ready").exists());
    // The Wabe may hear of the agent before its first hook did, without a
    // session, and with it once it came.
    loop {
        let start = reports
            .recv_timeout(Duration::from_secs(30))
            .expect("the pane's agent reported to the Wabe with its session");
        assert_eq!(start["event"], "start", "{start}");
        assert_eq!(start["tool"], outer, "{start}");
        if start["provider_session"] == own.as_str() {
            break;
        }
        assert!(start["provider_session"].is_null(), "{start}");
    }

    world.ok(&["msg", &format!("{SESSION}/0"), "MARKER_FOR_THE_PANE"]);
    std::fs::write(world.file("go"), "").unwrap();
    wait_until("the child agent's hooks ran", || {
        world.file("inner-done").exists()
    });
    // Ticks of the server (100 ms) and of its Wabe reports.
    std::thread::sleep(Duration::from_millis(1500));

    for out in ["inner-prompt.out", "inner-stop.out"] {
        let got = std::fs::read_to_string(world.file(out)).unwrap();
        assert!(got.is_empty(), "{inner} got the pane's mail ({out}): {got}");
    }
    let pane = world.pane();
    assert_eq!(pane["program"], outer, "{pane}");
    assert_eq!(pane["session"], own.as_str(), "{pane}");
    assert_eq!(pane["state"], "working", "{inner}'s Stop: {pane}");
    // Where the terminals are goes for the pane's own session; nothing
    // names the child agent.
    let late: Vec<_> = reports
        .try_iter()
        .filter(|r| {
            !(r["event"] == "active"
                && r["tool"] == outer
                && r["provider_session"] == own.as_str()
                && r["imkr_clients"].is_array())
        })
        .collect();
    assert!(late.is_empty(), "the Wabe heard of {inner}: {late:?}");

    // The pane's own agent fetches its mail as before.
    std::fs::write(world.file("own-stop"), "").unwrap();
    wait_until("the pane's agent stopped", || {
        std::fs::read_to_string(world.file("outer-stop.out"))
            .is_ok_and(|got| got.contains("MARKER_FOR_THE_PANE"))
    });
    let stop: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(world.file("outer-stop.out")).unwrap())
            .unwrap();
    assert_eq!(stop["decision"], "block", "{stop}");
}

#[test]
fn a_codex_started_by_claude_leaves_claudes_pane_alone() {
    a_child_agents_hooks_leave_the_pane_alone("claude", "codex");
}

#[test]
fn a_claude_started_by_codex_leaves_codexs_pane_alone() {
    a_child_agents_hooks_leave_the_pane_alone("codex", "claude");
}

/// Every Codex of one `CODEX_HOME` shares an app-server, started by the
/// first of them, and the hooks are children of that server: `IMKR_PANE`
/// names the first one's pane for all, also for the commands a Codex runs
/// (#2079, #2084, measured at Codex 0.175; with the real one:
/// `tests/codex_daemon.py`). A turn is a pane's when that pane sent its prompt, and
/// else nobody's.
///
/// Here each Codex is a shell named `codex` that waits, and the server is
/// one started from pane 0, which reports for the others.
struct Shared {
    world: World,
    codex: PathBuf,
}

impl Shared {
    /// Codex in panes 0 to 3, in the directories `a`, `b`, `both` and `both`;
    /// the server runs `script`.
    fn new(name: &str, script: impl Fn(&Self) -> String) -> Self {
        let world = World::new(name);
        let codex = world.bin.join("codex");
        std::os::unix::fs::symlink("/bin/sh", &codex).unwrap();
        for dir in ["a", "b", "both"] {
            std::fs::create_dir(world.file(dir)).unwrap();
        }
        let shared = Self { world, codex };
        let world = &shared.world;
        std::fs::write(world.file("a").join("app-server"), script(&shared)).unwrap();
        let idle = world.script("idle", "while :; do sleep 0.1; done");
        let first = world.script(
            "first",
            &format!(
                "'{}' app-server &\nwhile :; do sleep 0.1; done",
                shared.codex.display()
            ),
        );
        let start = |new: &[&str], dir: &str, script: &Path| {
            let (dir, script) = (world.file(dir), script.display().to_string());
            let codex = shared.codex.display().to_string();
            let to = ["--dir", dir.to_str().unwrap(), "--", &codex, &script];
            world.ok(&[&["new"], new, &to].concat());
        };
        start(&["--start", "--window", "0"], "a", &first);
        for dir in ["b", "both", "both"] {
            start(&["--window", "0"], dir, &idle);
        }
        for pane in 0..4 {
            wait_until("four Codex are there", || {
                world.pane_at(pane)["program"] == "codex"
            });
        }
        shared
    }

    /// The hook of `event` in the turn `prompt` of `session` in `dir`.
    fn hook(&self, event: &str, session: &str, prompt: &str, dir: &str) -> String {
        let json = serde_json::json!({
            "hook_event_name": event,
            "session_id": session,
            "turn_id": format!("turn-{prompt}"),
            "cwd": self.world.file(dir),
            "prompt": prompt,
        });
        let state = if event == "Stop" { "idle" } else { "working" };
        let out = self.world.file(&format!("{prompt}-{event}.out"));
        format!(
            "printf '%s' '{json}' | imkr status {state} --agent codex > '{0}.part'\n\
             mv '{0}.part' '{0}'\n",
            out.display()
        )
    }

    fn turn(&self, session: &str, prompt: &str, dir: &str) -> String {
        self.hook("UserPromptSubmit", session, prompt, dir)
            + &self.hook("Stop", session, prompt, dir)
    }

    /// A shell line that waits until the test lets `name` go.
    fn wait(&self, name: &str) -> String {
        let file = self.world.file(name);
        format!("while [ ! -e '{}' ]; do sleep 0.05; done\n", file.display())
    }

    fn go(&self, name: &str) {
        std::fs::write(self.world.file(name), "").unwrap();
    }

    /// What the hook of `event` in the turn `prompt` printed, once it ran.
    fn done(&self, prompt: &str, event: &str) -> String {
        let file = self.world.file(&format!("{prompt}-{event}.out"));
        wait_until(&format!("{event} of {prompt} ran"), || file.exists());
        std::fs::read_to_string(file).unwrap()
    }

    /// Types `text` into `pane`'s Codex, with Enter.
    fn send(&self, pane: u32, text: &str) {
        let pane = pane.to_string();
        self.world.ok(&["send", "--pane", &pane, "--append", text]);
    }

    fn msg(&self, pane: u32, text: &str) {
        self.world.ok(&["msg", &format!("{SESSION}/{pane}"), text]);
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.world.file(name)).unwrap()
    }

    fn notes(&self) -> Vec<u64> {
        let notes = |pane| self.world.pane_at(pane)["notes"].as_u64().unwrap();
        (0..4).map(notes).collect()
    }
}

#[test]
fn what_runs_in_a_shared_codex_server_is_of_its_own_pane() {
    let shared = Shared::new("shared", |s| {
        let root = s.world.root.display();
        [
            s.wait("go-a"),
            s.hook("UserPromptSubmit", "A", "ask-a", "a"),
            s.wait("go-others"),
            // In the directory of pane 0: where a Codex works says nothing.
            s.turn("B", "ask-b", "a"),
            // What B's Codex runs is done and said as B, whatever else of its
            // environment differs from the server's.
            "CODEX_THREAD_ID=B imkr note 'of B'\n".to_owned(),
            format!("CODEX_THREAD_ID=B IMKR_CONFIG='{root}/other.toml' imkr note 'of B'\n"),
            format!("CODEX_THREAD_ID=B imkr msg {SESSION}/0 MARKER_BY_B\n"),
            // Left running by a command that ended: nothing of Codex is
            // above it any more.
            "(CODEX_THREAD_ID=B sh -c 'sleep 0.3; imkr note \"of B\"' &)\n".to_owned(),
            // As `tmux`, with the shim on.
            format!(
                "CODEX_THREAD_ID=B TMUX_PANE=%0 '{root}/tmux' display-message -p '#{{pane_id}}' \
                 > '{root}/tmux.out' 2>&1\n"
            ),
            // Another pane or socket means another imkr, here none.
            format!(
                "CODEX_THREAD_ID=B XDG_RUNTIME_DIR='{root}' IMKR_SOCKET='{root}/none' imkr list \
                 > '{root}/own-world.out' 2>&1\n"
            ),
            // The same text went off in two panes: nobody knows which it
            // is. It reads, and does not speak.
            s.turn("C", "ask-c", "both"),
            format!(
                "CODEX_THREAD_ID=C imkr msg {SESSION}/0 MARKER_BY_C 2> '{root}/refused.out'\n\
                 CODEX_THREAD_ID=C imkr note --help 'of C'\n\
                 CODEX_THREAD_ID=C imkr ls > '{root}/read.out'\n"
            ),
            s.wait("go-end"),
            s.hook("Stop", "A", "ask-a", "a"),
        ]
        .concat()
    });
    let world = &shared.world;
    std::fs::write(world.file("other.toml"), "notifications = \"off\"\n").unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_imkr"), world.file("tmux")).unwrap();
    shared.send(0, "ask-a");
    shared.go("go-a");
    assert_eq!(shared.done("ask-a", "UserPromptSubmit"), "");
    shared.msg(0, "MARKER_FOR_A");
    shared.send(1, "ask-b");
    shared.send(2, "ask-c");
    shared.send(3, "ask-c");
    shared.go("go-others");
    for (prompt, event) in [
        ("ask-b", "UserPromptSubmit"),
        ("ask-b", "Stop"),
        ("ask-c", "UserPromptSubmit"),
        ("ask-c", "Stop"),
    ] {
        assert_eq!(shared.done(prompt, event), "", "{prompt} got the mail of A");
    }
    wait_until("the commands ran", || world.file("read.out").exists());

    let first = world.pane_at(0);
    assert_eq!(first["session"], "A", "{first}");
    assert_eq!(first["state"], "working", "{first}");
    assert_eq!(world.pane_at(1)["session"], "B");
    for pane in [2, 3] {
        let pane = world.pane_at(pane);
        assert!(pane["session"].is_null(), "{pane}");
    }
    wait_until("the one left running is done", || {
        shared.notes().iter().sum::<u64>() >= 3
    });
    assert_eq!(shared.notes(), [0, 3, 0, 0]);
    assert_eq!(shared.read("tmux.out").trim(), "%1");
    assert!(shared.read("refused.out").contains("codex --no-daemon"));
    wait_until("it reads", || shared.read("read.out").contains(SESSION));
    assert!(!shared.read("own-world.out").contains("codex"));
    shared.go("go-end");
    let mail = shared.done("ask-a", "Stop");
    assert!(mail.contains("MARKER_FOR_A"), "{mail}");
    let by_b = format!("codex@testhost:{SESSION}/1");
    assert!(
        mail.contains("MARKER_BY_B") && mail.contains(&by_b),
        "{mail}"
    );
    assert!(!mail.contains("MARKER_BY_C"), "{mail}");
}

/// What a Codex runs beside the turns of its panes — `codex exec`, a message
/// queued for a session no terminal shows, the turn of a closed one — and a
/// session that goes on in another pane (`/new` here, `/resume` there).
#[test]
fn a_turn_no_pane_sent_is_nobodys() {
    let shared = Shared::new("unsent", |s| {
        let exec = s.world.script("exec", &s.turn("E", "ask-e", "b"));
        let big = format!("{}/big.json", s.world.root.display());
        [
            s.wait("go-b"),
            s.turn("B", "ask-b", "b"),
            s.wait("go-unsent"),
            s.turn("Q", "queued", "b"),
            format!("'{}' '{}' exec\n", s.codex.display(), exec.display()),
            // More than is read of a hook's input.
            format!(
                "{{ printf '{{\"session_id\":\"'; head -c 1100000 /dev/zero | tr '\\0' x; }} > '{big}'\n\
                 imkr status working --agent codex < '{big}'\n"
            ),
            s.wait("go-swap"),
            s.hook("UserPromptSubmit", "B", "ask-more", "b"),
            "CODEX_THREAD_ID=B imkr note 'of pane 2'\n".to_owned(),
            s.hook("Stop", "B", "ask-more", "b"),
            s.wait("go-b-again"),
            s.turn("N", "ask-new", "b"),
        ]
        .concat()
    });
    let world = &shared.world;
    shared.send(1, "ask-b");
    shared.go("go-b");
    shared.done("ask-b", "Stop");
    assert_eq!(world.pane_at(1)["session"], "B");
    // Pane 1 sent what `codex exec` is asked: that one is still not it.
    shared.send(1, "ask-e");
    shared.msg(1, "MARKER_FOR_1");
    shared.go("go-unsent");
    for prompt in ["queued", "ask-e"] {
        for event in ["UserPromptSubmit", "Stop"] {
            assert_eq!(shared.done(prompt, event), "", "{prompt} got pane 1's mail");
        }
    }
    shared.send(2, "ask-more");
    shared.go("go-swap");
    for event in ["UserPromptSubmit", "Stop"] {
        assert_eq!(shared.done("ask-more", event), "", "pane 2 got pane 1's");
    }
    assert!(world.pane_at(0)["session"].is_null());
    assert!(world.pane_at(0)["reported"].is_null());
    assert_eq!(world.pane_at(2)["session"], "B");
    assert_eq!(shared.notes(), [0, 0, 1, 0]);
    shared.send(1, "ask-new");
    shared.go("go-b-again");
    let mail = shared.done("ask-new", "UserPromptSubmit");
    assert!(mail.contains("MARKER_FOR_1"), "{mail}");
    assert_eq!(world.pane_at(1)["session"], "N");
}
