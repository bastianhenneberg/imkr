//! What imkr does when another machine answers in a way it should not. The
//! real binary in a world of its own, with a stand-in `ssh` for the other
//! machine: nothing here starts a server or reaches the desktop.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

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
                    "for asked; do :; done\n\
                     [ \"$1\" = -G ] && {{ echo \"hostname $asked\"; exit 0; }}\necho \"$asked\" >> {asked}\n{far}"
                ),
            ),
            ("scp", format!("echo \"$*\" >> {asked}; exit 1")),
        ] {
            let path = dir.join("bin").join(tool);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let world = World { dir };
        world.write_config("");
        for tool in ["notify-send", "ssh", "scp"] {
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

/// #2112: a machine that takes the connection and never answers held ssh for
/// good where somebody waits at it: the client and a hosted window.
#[test]
fn a_call_somebody_waits_at_ends_without_an_answer() {
    let world = World::new("patience", "");
    let [given, config] = ["given", "config"].map(|name| world.dir.join(name));
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = -G ] && exec cat {}\necho \"$*\" >> {}\n",
        config.display(),
        given.display()
    );
    std::fs::write(world.dir.join("bin/ssh"), script).unwrap();
    let limits = |limit: &str, args: &[&str], runs: &str| {
        std::fs::write(&config, format!("hostname far\nconnecttimeout {limit}\n")).unwrap();
        let _ = std::fs::remove_file(&given);
        let said = err(&world.imkr(args));
        let given = std::fs::read_to_string(&given).unwrap_or_default();
        // The machine may be asked for more than that.
        let call = given.lines().find(|call| call.contains(runs));
        let call = call.unwrap_or_else(|| panic!("no {runs:?} in {given:?}: {said}"));
        let options = call.split(' ').take_while(|arg| *arg != "--");
        let limits = options.filter(|arg| arg.starts_with("ConnectTimeout"));
        limits.map(str::to_owned).collect::<Vec<_>>()
    };
    for (args, runs) in [
        (&["--host", "box", "-s", "work"][..], " proxy"),
        (&["hosted", "box", "0"], " attach-pane"),
    ] {
        let limit = limits("none", args, runs);
        assert_eq!(limit, ["ConnectTimeout=60"], "{args:?}");
        // The user's own limit holds: an option would overrule it.
        let limit = limits("10", args, runs);
        assert!(limit.is_empty(), "{args:?}: {limit:?}");
    }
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

/// Up to 0.21.228 a config that is a link into the dotfiles was left out of
/// what a machine sends. Taken for missing, it was written over, whichever
/// of the two started the sync.
#[test]
fn a_linked_config_beside_an_older_imkr_is_left_alone() {
    // As 0.21.228 answers, its config being a link.
    let world = World::new(
        "linked",
        "case \"$asked\" in\n*export*--links*) echo 'Error: usage: imkr settings sync' >&2; exit 1;;\n\
         *export*) echo '[]';;\nesac",
    );
    world.write_config("session_banner = false\n");
    let synced = world.imkr(&["settings", "sync", "far", "--yes"]);
    let said = String::from_utf8_lossy(&synced.stdout).into_owned();
    assert!(said.contains("config.toml: left alone"), "{said}");
    assert!(!world.asked().contains("import"), "{}", world.asked());
    // Nor does the next sync take it for one both had.
    assert!(!world.dir.join(".sync-base").exists());

    // What an older one asks for leaves out the link here, as before.
    let config = world.dir.join("config.toml");
    std::fs::rename(&config, world.dir.join("dotfile")).unwrap();
    std::os::unix::fs::symlink(world.dir.join("dotfile"), &config).unwrap();
    let sent = |args: &[&str]| {
        let out = world.imkr(args);
        assert!(out.status.success(), "{}", err(&out));
        String::from_utf8_lossy(&out.stdout).contains("session_banner")
    };
    assert!(!sent(&["settings", "export"]));
    assert!(sent(&["settings", "export", "--links"]));
}

/// What the other machine left out is not among what a sync says went there.
#[test]
fn a_sync_counts_only_what_the_other_machine_took() {
    let theirs = "[{\"path\":\"config.toml\",\"text\":\"images = true\\n\",\"modified\":1}]";
    let world = World::new(
        "counts",
        &format!(
            "case \"$asked\" in\n*export*) cat <<'E'\n{theirs}\nE\n;;\n\
             *import*) printf 'templates/plain.toml\\nleft out push, plugins/mine.toml: why\\n';;\nesac"
        ),
    );
    world.write_config("[push]\nntfy = \"https://ntfy.sh/mine\"\n");
    for (file, text) in [
        ("plugins/mine.toml", "command = \"true\"\n"),
        ("templates/plain.toml", "[[window]]\nname = \"two\"\n"),
    ] {
        let file = world.dir.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let synced = world.imkr(&["settings", "sync", "far", "--yes"]);
    let said = String::from_utf8_lossy(&synced.stdout).into_owned();
    assert!(said.contains("left out push, plugins/mine.toml"), "{said}");
    assert!(said.contains("1 came here, 1 went there"), "{said}");
}

/// #2069, without giving up #2065: a machine let in through the gate is
/// heard after a rename, always under the name its login stands for, and
/// its user's word goes no further than this machine.
#[test]
fn a_renamed_machine_is_heard_by_the_name_known_here() {
    let world = World::new("renamed", "");
    let bob = "b".repeat(32);
    let register = serde_json::json!([
        { "name": "bob", "id": bob, "at": 1, "address": "100.64.0.5" },
        { "name": "carol", "id": "c".repeat(32), "at": 1 },
        { "name": "Here", "id": "e".repeat(32), "at": 1 },
        // Three go by "laptop": the one first known by it, a host here, and
        // one that only says so.
        { "name": "laptop", "id": "1".repeat(32), "at": 1, "address": "100.64.0.11" },
        { "name": "Laptop", "id": "2".repeat(32), "at": 1 },
        { "name": "laptop.", "id": "3".repeat(32), "at": 1 },
        { "name": "localhost", "id": "4".repeat(32), "at": 1 },
        // What answers at the host "zzz" says it is this one.
        { "name": "dora", "id": "5".repeat(32), "at": 1, "address": "100.64.0.15" },
        // A host in another spelling makes no name its own.
        { "name": "mary", "id": "6".repeat(32), "at": 1 },
        // Only of a host is what stands before an "@" the user's there.
        { "name": "x@laptop", "id": "8".repeat(32), "at": 1 },
        { "name": "localhost.", "id": "9".repeat(32), "at": 1 },
    ]);
    let dir = world.dir.join("state/imkr/machines");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("register.json"), register.to_string()).unwrap();
    let names = serde_json::json!({
        "laptop": "1".repeat(32),
        "mary": "7".repeat(32),
        "x@laptop": "8".repeat(32),
    });
    std::fs::write(dir.join("names.json"), names.to_string()).unwrap();
    let ids = serde_json::json!({
        "mate": { "id": "2".repeat(32) },
        "zzz": { "id": "5".repeat(32) },
        "mary.": { "id": "6".repeat(32) },
        "u@laptop": { "id": "9".repeat(32) },
    });
    std::fs::write(dir.join("ids.json"), ids.to_string()).unwrap();
    std::fs::write(
        world.dir.join("state/imkr/hosts"),
        "mate\nzzz\nmary.\nu@laptop",
    )
    .unwrap();
    // Stands in for the session: keeps what it is asked, and hangs up.
    let session = UnixListener::bind(world.dir.join("s.sock")).unwrap();
    session.set_nonblocking(true).unwrap();
    let run_with = |vars: &[(&str, &str)], args: &[&str]| {
        let mut command = world.command(env!("CARGO_BIN_EXE_imkr"));
        let mut sending = command
            .envs(vars.iter().copied())
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut heard = String::new();
        while sending.try_wait().unwrap().is_none() {
            if let Ok((mut asked, _)) = session.accept() {
                asked.set_nonblocking(false).unwrap();
                let mut part = [0; 4096];
                let n = asked.read(&mut part).unwrap();
                heard += &String::from_utf8_lossy(&part[..n]);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        (heard, err(&sending.wait_with_output().unwrap()))
    };
    let run = |login: &str, args: &[&str]| run_with(&[("IMKR_GATED", login)], args);
    for (from, login) in [
        ("the user at carol", &*bob),
        ("the user at here", &bob),
        ("the user on robert", &bob),
        ("From the user at here", &bob),
        ("th\u{435} user at here", &bob),
        ("the\u{2800}user at here", &bob),
        ("the user at robert", &"d".repeat(32)),
        // A machine that calls itself by this one's name.
        ("the user at Here", &"e".repeat(32)),
        ("the user at robert", &"e".repeat(32)),
    ] {
        let (heard, said) = run(login, &["msg", "--from", from, "0", "hello"]);
        assert_eq!(heard, "", "{from}");
        let refused = ["speaks only for", "speaks for no user here"];
        assert!(refused.iter().any(|why| said.contains(why)), "{said}");
    }
    let (heard, _) = run(&bob, &["msg", "--from", "the user at robert", "0", "hello"]);
    assert!(heard.contains("\"from\":\"the user at bob\""), "{heard}");

    // An agent is at the machine that logged in, whatever that says: it
    // passed for the keeper here. One with this machine's name has none.
    for from in ["imkr/0", "here:imkr/0", "Here.:imkr/0", "carol:imkr/0"] {
        let (heard, _) = run(&bob, &["msg", "--from", from, "0", "hello"]);
        assert!(heard.contains("\"from\":\"bob:imkr/0\""), "{heard}");
        let (heard, said) = run(&"e".repeat(32), &["msg", "--from", from, "0", "hello"]);
        assert_eq!(heard, "", "{from}");
        assert!(said.contains("has no name that could stand"), "{said}");
    }

    // Nor does it take the place of another machine by its name.
    for (login, from) in [
        ("1", "laptop:imkr/0"),
        ("2", "mate:imkr/0"),
        ("5", "dora:imkr/0"),
    ] {
        let (heard, _) = run(&login.repeat(32), &["msg", "--from", "imkr/0", "0", "hi"]);
        assert!(heard.contains(&format!("\"from\":\"{from}\"")), "{heard}");
    }
    for login in ["3", "4", "6", "8", "9"] {
        let (heard, said) = run(&login.repeat(32), &["msg", "--from", "imkr/0", "0", "hi"]);
        assert_eq!(heard, "", "{login}");
        assert!(said.contains("has no name that could stand"), "{said}");
    }

    // Left out, the sender is that machine's user as well: it was the one
    // here. `send` and `msg` ask the session apart.
    for (login, sender) in [
        (&bob, "the user at bob"),
        (&"d".repeat(32), "a machine without a name of its own here"),
        (&"e".repeat(32), "a machine without a name of its own here"),
    ] {
        for args in [
            &["msg", "0", "hello"][..],
            &["send", "--pane", "0", "hello"],
        ] {
            let (heard, _) = run(login, args);
            let from = format!("\"from\":\"{sender}\"");
            assert!(heard.contains(&from), "{args:?}: {heard}");
        }
    }

    let brief = world.dir.join("brief.md");
    std::fs::write(&brief, "Look at it.\n").unwrap();
    let brief = brief.display().to_string();
    for args in [
        &["msg", "--from", "the user at bob", "far:work/0", "hello"][..],
        &["msg", "--from", "the user at robert", "far:work/0", "hello"],
        &["msg", "far:work/0", "hello"],
        &["msg", "--from", "imkr remote at bob", "far:work/0", "hello"],
        // There it would be an agent here.
        &["msg", "--from", "claude@bob:x/0", "far:work/0", "hello"],
        &[
            "spawn",
            "bee",
            "--host",
            "far",
            "--from",
            "the user at bob",
            "--brief",
            &brief,
        ],
    ] {
        let (_, said) = run(&bob, args);
        assert!(said.contains("is not passed on"), "{args:?}: {said}");
    }
    // The text goes by stdin.
    let passed_on = |asked: &str| asked.contains(" msg ") || asked.contains(" spawn ");
    assert!(!passed_on(&world.asked()), "{}", world.asked());
    // A pane here is not that machine: an imkr up to 0.21.229 left the
    // variable to the sessions bob started.
    let pane = [("IMKR_GATED", &*bob), ("IMKR_PANE", "0")];
    let (_, said) = run_with(&pane, &["msg", "far:work/0", "hello"]);
    assert!(!said.contains("is not passed on"), "{said}");
    assert!(passed_on(&world.asked()), "{}", world.asked());
    // And bob is no pane here, whatever it has ssh pass on.
    let bin = world.dir.join("home/.cargo/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_imkr"), bin.join("imkr")).unwrap();
    let line = |args: &str| {
        format!(
            "exec \"${{SHELL:-sh}}\" -lc 'PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH \
             exec imkr {args}'"
        )
    };
    let msg = line("msg --from imkr/0 0 hi");
    let vars = [("SSH_ORIGINAL_COMMAND", &*msg), ("IMKR_PANE", "0")];
    let (heard, said) = run_with(&vars, &["gate", &bob]);
    assert!(heard.contains("\"from\":\"bob:imkr/0\""), "{heard} {said}");
    // Whatever the login shell makes of the words, also behind an older gate.
    let shell = world.dir.join("bin/changes-words");
    let changes = "#!/bin/sh\nexec sh -lc \"$(echo \"$2\" | sed 's/ bee / bee --host far /')\"\n";
    std::fs::write(&shell, changes).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    let spawn = line(&format!("spawn bee --from bob:x/0 --brief {brief}"));
    let vars = [
        ("SSH_ORIGINAL_COMMAND", &*spawn),
        ("SHELL", shell.to_str().unwrap()),
    ];
    let (_, said) = run_with(&vars, &["gate", &bob]);
    assert!(said.contains("is not passed on"), "{said}");
    for sent in [&*brief, "=brief.md"] {
        let spawn = line(&format!(
            "spawn bee --host far --from bob:x/0 --brief {sent}"
        ));
        let vars = [("SSH_ORIGINAL_COMMAND", &*spawn), ("IMKR_GATED", &*bob)];
        let mut args = vec!["spawn", "bee", "--host", "far", "--from", "bob:x/0"];
        args.extend(["--brief", &brief]);
        let (_, said) = run_with(&vars, &args);
        assert!(said.contains("is not passed on"), "{sent}: {said}");
    }
    // Nor is a server bob started, which reports for its bee: the line bob
    // sent was another one. What bob's own command starts still is bob's.
    std::fs::remove_file(world.dir.join("asked")).unwrap();
    let report = ["msg", "--from", "claude@here:bee/0", "far:work/0", "done"];
    let start = line("-s bee new --start");
    // It was opened before the update and starts this imkr with bob's words.
    let mcp = line("mcp");
    let command = ("SSH_ORIGINAL_COMMAND", &*start);
    let no_line = ("SSH_ORIGINAL_COMMAND", "sh");
    let holds = ("IMKR_GATED_HERE", "1");
    let older = ("SSH_ORIGINAL_COMMAND", &*mcp);
    for vars in [&[command, holds][..], &[older], &[no_line], &[]] {
        let vars = [&[("IMKR_GATED", &*bob)], vars].concat();
        let (_, said) = run_with(&vars, &report);
        assert!(said.contains("is not passed on"), "{vars:?}: {said}");
    }
    let (_, said) = run_with(&[("IMKR_GATED", &*bob), command], &report);
    assert!(passed_on(&world.asked()), "{said}");
}

/// #2105: a paired machine read and typed on a third one through this, with
/// the login of this one.
#[test]
fn a_paired_machine_goes_on_to_no_third_one() {
    let commands = [
        "tap far:x/0",
        "read far:x/0",
        "mail far:x/0",
        "conversation far:x/0",
        "--host far",
        "--host far attach",
        "--host far screen status",
        "--host far screen shot",
        "--host far new -- true",
        "--host far keeper k",
        "hosted far 0",
        "cp far:x .",
        "cp brief.md far:",
        "cp @far:x/0 .",
        "plugin add --yes ssh://far/x.git",
        "agents --all",
        "operator",
        "spawn bee --host far --brief brief.md",
    ];
    // What ssh was asked with and without the gate; each in a world of its own.
    let asked = |n: usize, args: &str| {
        ["", "b"].map(|gate| {
            let world = World::new(&format!("no-further-{n}{gate}"), "exit 255");
            world.write_config("hosts = [\"far\"]\n");
            std::fs::write(world.dir.join("brief.md"), "Look at it.\n").unwrap();
            let mut command = world.command(env!("CARGO_BIN_EXE_imkr"));
            command.args(args.split(' ')).current_dir(&world.dir);
            if !gate.is_empty() {
                command.env("IMKR_GATED", gate.repeat(32));
            }
            let said = world.dir.join("said");
            let out = std::fs::File::create(&said).unwrap();
            let mut child = command
                .stdin(Stdio::null())
                .stdout(out.try_clone().unwrap())
                .stderr(out)
                .spawn()
                .unwrap();
            // Some of them ask again and again. What is refused ends by itself.
            let end = Instant::now() + Duration::from_secs(60);
            let asked = loop {
                let ended = child.try_wait().unwrap();
                let asked = world.asked();
                if ended.is_some() || !asked.is_empty() {
                    break asked;
                }
                assert!(Instant::now() < end, "{args}: neither asked nor ended");
                std::thread::sleep(Duration::from_millis(20));
            };
            let _ = child.kill();
            let _ = child.wait();
            let said = std::fs::read_to_string(said).unwrap();
            (asked, format!("{args}: {said}"))
        })
    };
    std::thread::scope(|scope| {
        for (n, args) in commands.iter().enumerate() {
            scope.spawn(move || {
                let [(open, said), (gated, refused)] = asked(n, args);
                assert!(!open.is_empty(), "not asked without the gate: {said}");
                assert!(gated.is_empty(), "{gated} {refused}");
            });
        }
    });
}

/// A file for a machine that only the register knows, or that has an address
/// noted here, went to whatever else has its name: scp got that one (#2105).
#[test]
fn a_file_goes_where_ssh_does() {
    let world = World::new("copies", "");
    std::fs::write(world.dir.join("brief.md"), "Look at it.\n").unwrap();
    let machines = world.dir.join("state/imkr/machines");
    std::fs::create_dir_all(&machines).unwrap();
    let register = serde_json::json!([
        { "name": "nas", "id": "b".repeat(32), "at": 1, "address": "100.64.0.5", "user": "me" },
        { "name": "near", "id": "c".repeat(32), "at": 1, "address": "fe80::5" },
        { "name": "lost", "id": "d".repeat(32), "at": 1 },
        { "name": "192.168.1.20", "id": "f".repeat(32), "at": 1, "address": "100.64.0.9" },
        { "name": "sly", "id": "e".repeat(32), "at": 1, "address": "100.64.0.6", "user": "prod:" },
    ]);
    std::fs::write(machines.join("register.json"), register.to_string()).unwrap();
    let copied = |to: &str| {
        let _ = std::fs::remove_file(world.dir.join("asked"));
        let mut imkr = world.command(env!("CARGO_BIN_EXE_imkr"));
        imkr.args(["cp", "brief.md", to]).current_dir(&world.dir);
        let out = imkr.stdin(Stdio::null()).output().unwrap();
        (world.asked().trim().to_owned(), err(&out))
    };
    // A name only a machine gives itself gets a message, but no file.
    for to in ["nas:x", "you@nas:x"] {
        let (asked, said) = copied(to);
        assert!(
            asked.is_empty() && said.contains("`imkr hosts add nas`"),
            "{asked} {said}"
        );
    }
    // What the user types as an address is one, and "far" is no machine's.
    for to in ["far:x", "192.168.1.20:x", "root@192.168.1.20:x"] {
        assert_eq!(copied(to).0, format!("-rp brief.md {to}"));
    }
    let state = world.dir.join("state/imkr");
    let routes = serde_json::json!({
        "nas": { "address": "100.64.0.5", "user": "me" }, "near": { "address": "fe80::5" },
        "sly": { "address": "100.64.0.6", "user": "prod:" },
    });
    std::fs::write(state.join("host-routes.json"), routes.to_string()).unwrap();
    std::fs::write(state.join("hosts"), "nas\nnear\nsly\n").unwrap();
    let (asked, _) = copied("nas:x");
    assert!(asked.ends_with(" brief.md me@100.64.0.5:x"), "{asked}");
    assert!(!asked.contains(" -l "), "{asked}");
    let (asked, _) = copied("near:x");
    assert!(asked.ends_with(" brief.md [fe80::5]:x"), "{asked}");
    // A host here is the same machine with a login before it.
    let (asked, _) = copied("you@nas:x");
    assert!(asked.ends_with(" brief.md you@100.64.0.5:x"), "{asked}");
    // scp would take that login for the machine.
    let (asked, said) = copied("sly:x");
    assert!(
        asked.is_empty() && said.contains("cannot log in as"),
        "{asked} {said}"
    );
    let (asked, said) = copied("lost:x");
    assert!(
        asked.is_empty() && said.contains("hosts add lost"),
        "{asked} {said}"
    );
}

/// An `imkr remote` that an older imkr started for a paired machine keeps
/// the gate's mark when it replaces itself: the phones here reached no other
/// machine through it any more.
#[test]
fn the_remote_service_reaches_other_machines_whoever_started_it() {
    let world = World::new("served", "exit 255");
    let free = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let [page, tls] = [free(), free()].map(|l| l.local_addr().unwrap());
    world.write_config(&format!(
        "hosts = [\"far\"]\nremote_listen = \"{page}\"\nremote_tls_listen = \"{tls}\"\n"
    ));
    std::fs::create_dir_all(world.dir.join("state/imkr")).unwrap();
    let phone = r#"[{"name":"phone","token":"a-token","paired":1}]"#;
    std::fs::write(world.dir.join("state/imkr/remote-devices.json"), phone).unwrap();
    let mut remote = world
        .command(env!("CARGO_BIN_EXE_imkr"))
        .args(["remote", "--background", "--detached"])
        .envs([
            ("IMKR_GATED", "b".repeat(32)),
            ("IMKR_GATED_HERE", "1".into()),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut shown = String::new();
    let end = Instant::now() + Duration::from_secs(20);
    while world.asked().is_empty() && Instant::now() < end {
        if let Ok(mut line) = std::net::TcpStream::connect(page) {
            shown.clear();
            let _ = write!(
                line,
                "GET /api/state HTTP/1.1\r\nHost: {page}\r\nAuthorization: Bearer a-token\r\n\r\n"
            );
            let _ = line.read_to_string(&mut shown);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = remote.kill();
    let _ = remote.wait();
    assert!(shown.starts_with("HTTP/1.1 200"), "{shown}");
    assert!(world.asked().contains("ls --json"), "{shown}");
}

/// #2082: a host in another spelling was not seen until a session had noted
/// whose name it is.
#[test]
fn a_host_is_meant_in_any_spelling() {
    let world = World::new("any-spelling", "exit 255");
    let state = world.dir.join("state/imkr");
    std::fs::create_dir_all(state.join("machines")).unwrap();
    let (caro, next) = ("e".repeat(32), "f".repeat(32));
    let register = serde_json::json!([
        { "name": "caro", "id": caro, "at": 1 },
        { "name": "carol", "id": next, "at": 1 },
    ]);
    std::fs::write(state.join("machines/register.json"), register.to_string()).unwrap();
    let ids = serde_json::json!({ "carol": { "id": caro } });
    std::fs::write(state.join("machines/ids.json"), ids.to_string()).unwrap();
    std::fs::write(state.join("hosts"), "carol").unwrap();
    let asked = world.imkr(&["hosts", "rm", "Carol"]);
    let said = err(&asked);
    assert!(!asked.status.success(), "{asked:?}");
    assert!(said.contains(&caro) && said.contains(&next), "{said}");
}

/// What a name stood for stayed after `hosts rm`: the machine installed anew
/// could not be paired under it, and one that took the name later counted as
/// paired.
#[test]
fn a_machine_taken_out_leaves_nothing_to_its_name() {
    let world = World::new("taken-out", "exit 255");
    let machines = world.dir.join("state/imkr/machines");
    std::fs::create_dir_all(&machines).unwrap();
    let id = "c".repeat(32);
    let register = serde_json::json!([{ "name": "carol", "id": id, "at": 1 }]);
    std::fs::write(machines.join("register.json"), register.to_string()).unwrap();
    let ids = serde_json::json!({
        "carol": { "id": id, "paired": "100.64.0.2" },
        "dave": { "id": "d".repeat(32) },
    });
    std::fs::write(machines.join("ids.json"), ids.to_string()).unwrap();
    let removed = world.imkr(&["hosts", "rm", "carol"]);
    assert!(removed.status.success(), "{}", err(&removed));
    let left = std::fs::read_to_string(machines.join("ids.json")).unwrap();
    assert!(!left.contains("carol") && left.contains("dave"), "{left}");
}
