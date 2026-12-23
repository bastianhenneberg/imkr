//! The server tells the Wabe when an agent starts and ends in a pane: a
//! fake `claude` runs as a pane's program, reports its session through
//! `imkr status` as its hook would, and ends; a fake Wabe listens on the
//! socket where the real one would, `$XDG_RUNTIME_DIR/wabe/wabe.sock` of
//! this test's own world, and records what reaches it.
//!
//! Nothing of the desktop is reached: no D-Bus, no notifications, an own
//! HOME, state and runtime directory, and the real Wabe's socket is not in
//! that runtime directory.

#![cfg(target_os = "linux")]

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const SESSION: &str = "wabe-test";

/// `new --start` without a window: the shell a session starts with, and
/// one beside it; here both are the fake agent.
const AGENTS: usize = 2;

struct World {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-wabe-{id}-{name}"));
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

    fn imkr(&self, args: &[&str], shell: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", self.root.join("home"))
            .env("SHELL", shell)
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

    /// A Wabe on this world's socket: shakes hands, answers every request,
    /// and sends each request to the receiver.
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
                        // Read is received, whether or not imkr still waits
                        // for the answer.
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
        let _ = self.imkr(&["-s", SESSION, "kill-server"], "/bin/sh");
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The next request that `wanted` accepts, within `limit`; the others on
/// the way are returned too, for the message when none comes.
fn wait_for(
    rx: &Receiver<serde_json::Value>,
    limit: Duration,
    wanted: impl Fn(&serde_json::Value) -> bool,
) -> Result<serde_json::Value, Vec<serde_json::Value>> {
    let until = Instant::now() + limit;
    let mut others = Vec::new();
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(value) if wanted(&value) => return Ok(value),
            Ok(value) => others.push(value),
            Err(_) => break,
        }
    }
    Err(others)
}

/// The session id the fake agent with process `pid` reports.
fn session_of(pid: &str) -> String {
    format!("fake-{pid}")
}

#[test]
fn an_agent_in_a_pane_is_reported_with_its_pane_and_its_end() {
    let world = World::new("ends");
    let reports = world.wabe();
    let stop = world.root.join("stop");
    let pids = world.root.join("agents");
    // The panes' program, named like the agent; it reports its session as
    // the hooks imkr installs do, and once `stop` exists says its session
    // ended (SessionEnd) and ends.
    let claude = world.script(
        "claude",
        &format!(
            "echo $$ >> {pids}\n\
             printf '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"fake-%s\"}}' $$ \
             | imkr status idle --pane \"$IMKR_PANE\"\n\
             while [ ! -e {stop} ]; do sleep 0.1; done\n\
             printf '{{\"hook_event_name\":\"SessionEnd\",\"session_id\":\"fake-%s\"}}' $$ \
             | imkr status clear --pane \"$IMKR_PANE\"",
            pids = pids.display(),
            stop = stop.display(),
        ),
    );
    let started = world.imkr(
        &["-s", SESSION, "new", "--start"],
        &claude.display().to_string(),
    );
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    let limit = Duration::from_secs(30);
    let until = Instant::now() + limit;
    // Every agent started is reported with its session, its own process
    // and its pane; the session gives the process away (`fake-<pid>`).
    let mut starts: HashMap<String, serde_json::Value> = HashMap::new();
    loop {
        let agents = std::fs::read_to_string(&pids).unwrap_or_default();
        if agents.lines().count() == AGENTS
            && agents.lines().all(|p| starts.contains_key(&session_of(p)))
        {
            break;
        }
        let left = until
            .checked_duration_since(Instant::now())
            .unwrap_or_else(|| panic!("not every agent started: {agents:?}, {starts:?}"));
        let start = wait_for(&reports, left, |r| {
            r["event"] == "start" && r["provider_session"].is_string()
        })
        .unwrap_or_else(|seen| panic!("no start with a session; seen: {seen:?}"));
        starts.insert(
            start["provider_session"].as_str().unwrap().to_owned(),
            start,
        );
    }
    let mut addresses = HashSet::new();
    for (session, start) in &starts {
        let pid = session.strip_prefix("fake-").unwrap();
        assert_eq!(start["op"], "session.report");
        assert_eq!(start["tool"], "claude");
        assert_eq!(start["pid"].to_string(), pid, "the agent's own process");
        assert!(start["proc_start"].as_u64().is_some(), "{start}");
        let address = start["imkr_address"].as_str().unwrap().to_owned();
        assert!(
            address.starts_with(&format!("claude@testhost:{SESSION}/")),
            "{address}"
        );
        assert!(addresses.insert(address), "one pane each: {starts:?}");
        // The standard account has no folder of its own: nothing to name.
        assert!(start.get("account_name").is_none(), "{start}");
    }
    // One is killed: it says nothing of its end, and imkr does not say it
    // either. An end from imkr would count as a clean one; the Wabe sees
    // the process gone itself.
    let mut sessions: Vec<String> = starts.keys().cloned().collect();
    sessions.sort();
    let (killed, clean) = (&sessions[0], &sessions[1]);
    let pid = killed.strip_prefix("fake-").unwrap();
    assert!(
        Command::new("kill")
            .args(["-9", pid])
            .status()
            .unwrap()
            .success()
    );
    let after_kill = wait_for(&reports, Duration::from_secs(3), |r| r["event"] == "end");
    assert!(
        after_kill.is_err(),
        "no end of a killed agent: {after_kill:?}"
    );
    // The other ends as an agent does, its pane the last: the server ends
    // with it, and its end must still go out.
    std::fs::write(&stop, "").unwrap();
    let end = wait_for(&reports, limit, |r| r["event"] == "end")
        .unwrap_or_else(|seen| panic!("no end of {clean}; seen: {seen:?}"));
    assert_eq!(end["provider_session"], clean.as_str(), "{end}");
    assert_eq!(end["imkr_address"], starts[clean]["imkr_address"]);
    assert!(end.get("pid").is_none(), "{end}");
    let late = wait_for(&reports, Duration::from_secs(2), |_| true);
    assert!(
        late.is_err_and(|seen| seen.is_empty()),
        "nothing after the ends"
    );
}

#[test]
fn an_agent_that_ran_before_the_wabe_is_reported_once_it_is_there() {
    let world = World::new("later");
    let pids = world.root.join("agents");
    let claude = world.script(
        "claude",
        &format!(
            "printf '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"fake-%s\"}}' $$ \
             | imkr status idle --pane \"$IMKR_PANE\"\n\
             echo $$ >> {pids}\n\
             while :; do sleep 0.1; done",
            pids = pids.display(),
        ),
    );
    let started = world.imkr(
        &["-s", SESSION, "new", "--start", "--by", "testhost:keeper/0"],
        &claude.display().to_string(),
    );
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    let limit = Duration::from_secs(30);
    let until = Instant::now() + limit;
    let agents = loop {
        let agents = std::fs::read_to_string(&pids).unwrap_or_default();
        if agents.lines().count() == AGENTS {
            break agents;
        }
        assert!(
            Instant::now() < until,
            "not every agent started: {agents:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    // Long enough for every first report to have found no Wabe.
    std::thread::sleep(Duration::from_secs(2));
    let reports = world.wabe();
    let mut missing: HashSet<String> = agents.lines().map(session_of).collect();
    let mut opened = false;
    while !missing.is_empty() {
        let start = wait_for(&reports, limit, |r| r["event"] == "start")
            .unwrap_or_else(|seen| panic!("no start of {missing:?}; seen: {seen:?}"));
        // Pane 0 is the shell the server starts with, here an agent too: it
        // may be reported before the request that says who asked. The pane
        // that request opened always names them.
        if start["imkr_address"] == format!("claude@testhost:{SESSION}/1") {
            assert_eq!(start["imkr_principal"], "testhost:keeper/0", "{start}");
            opened = true;
        }
        missing.remove(start["provider_session"].as_str().unwrap_or_default());
    }
    assert!(opened, "the pane `new --by` opened is among them");
}

/// An agent started in another account than its pane (`imkr account run`
/// or `CLAUDE_CONFIG_DIR=… claude` typed by hand, plain `claude` after a
/// switch) is told in the account its own process runs in, not in the one
/// imkr noted for the pane (#1973): to the Wabe, and in `list`.
#[test]
fn an_agent_is_told_in_the_account_its_process_runs_in() {
    let world = World::new("account");
    let reports = world.wabe();
    let accounts = world.root.join("state/imkr/accounts");
    let beta = accounts.join("claude/beta");
    std::fs::create_dir_all(&beta).unwrap();
    std::fs::write(
        accounts.join("accounts.toml"),
        "[[account]]\nname = \"beta\"\ntool = \"claude\"\n",
    )
    .unwrap();
    let pids = world.root.join("agents");
    let claude = world.script(
        "claude",
        &format!(
            "echo $$ >> {pids}\n\
             printf '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"fake-%s\"}}' $$ \
             | imkr status idle --pane \"$IMKR_PANE\"\n\
             while :; do sleep 0.1; done",
            pids = pids.display(),
        ),
    );
    // The panes start in `standard`; the agent sets its own account, as
    // `imkr account run claude:beta -- claude` does.
    let by_hand = world.script(
        "by-hand",
        &format!(
            "CLAUDE_CONFIG_DIR={beta} exec {claude}",
            beta = beta.display(),
            claude = claude.display()
        ),
    );
    let started = world.imkr(
        &["-s", SESSION, "new", "--start"],
        &by_hand.display().to_string(),
    );
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    let limit = Duration::from_secs(30);
    let until = Instant::now() + limit;
    let mut starts: HashMap<String, serde_json::Value> = HashMap::new();
    loop {
        let agents = std::fs::read_to_string(&pids).unwrap_or_default();
        if agents.lines().count() == AGENTS
            && agents.lines().all(|p| starts.contains_key(&session_of(p)))
        {
            break;
        }
        let left = until
            .checked_duration_since(Instant::now())
            .unwrap_or_else(|| panic!("not every agent started: {agents:?}, {starts:?}"));
        let start = wait_for(&reports, left, |r| {
            r["event"] == "start" && r["provider_session"].is_string()
        })
        .unwrap_or_else(|seen| panic!("no start with a session; seen: {seen:?}"));
        starts.insert(
            start["provider_session"].as_str().unwrap().to_owned(),
            start,
        );
    }
    for start in starts.values() {
        assert_eq!(start["account_name"], "beta", "{start}");
    }
    // Lists name it too.
    let until = Instant::now() + limit;
    loop {
        let list = world.imkr(&["-s", SESSION, "list", "--json"], "/bin/sh");
        let panes: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap_or_default();
        let named: Vec<_> = panes.as_array().map_or_else(Vec::new, |panes| {
            panes.iter().map(|p| p["account"].clone()).collect()
        });
        if named.len() == AGENTS && named.iter().all(|a| *a == "beta") {
            break;
        }
        assert!(Instant::now() < until, "list: {panes}");
        std::thread::sleep(Duration::from_millis(200));
    }
}
