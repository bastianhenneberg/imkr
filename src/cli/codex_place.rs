//! Which pane a Codex is in, where the environment does not say.
//!
//! Every Codex of one `CODEX_HOME` shares an app-server, started by the
//! first of them (measured at 0.175). Its hooks, and the commands a Codex
//! runs, are children of that server and have its environment: `IMKR_PANE`
//! is the first Codex's pane, whichever pane the turn is in, and stays so
//! when that one is long gone. Neither do the directory and the session tell:
//! a Codex changes both without imkr being told. So nothing of that is gone
//! by: the panes are asked which of them sent the prompt the turn began with,
//! and then whose turn it is (`codex_turn`).

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde_json::Value;

use crate::layout::PaneId;
use crate::platform;
use crate::protocol::{CodexTerminal, Request};

/// How many processes up from the hook the shared server is looked for.
const ANCESTORS: usize = 32;

/// What of the environment says which pane a command is for. One that changed
/// any of it means another: a session it starts, a test's own world.
const PLACED: [&str; 2] = ["IMKR_PANE", "IMKR_SOCKET"];

/// Commands that live on and serve others, each of which is asked for
/// itself; `mcp` runs this program again for every tool.
const SERVING: [&str; 5] = ["server", "proxy", "gate", "remote", "mcp"];

/// Commands that act, but print their usage and do nothing else for a
/// `--help` anywhere before `--`. To others it may be a text or the value of
/// an option (`note --help TEXT`), and they act.
const HELPS: [&str; 9] = [
    "msg", "send", "keeper", "spawn", "start", "question", "frage", "answer", "antwort",
];

/// A pane, and the imkr server it is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub pane: PaneId,
    pub socket: PathBuf,
    session: Option<String>,
}

/// Whom a hook or a command speaks for.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Speaks {
    /// The pane its environment names: it runs under the agent itself.
    AsItsEnvironmentSays,
    For(Place),
    /// It cannot be told. Saying nothing leaves imkr with what it sees on
    /// the screen; a guess would hand one agent's mail to another. With the
    /// session that kept it open by not answering, if one did.
    Unknown(Option<String>),
}

/// A process, as far as it matters here.
#[derive(Clone, Debug, Default)]
struct Process {
    user: u32,
    group: u32,
    argv: Vec<String>,
    env: Vec<(String, String)>,
    cwd: PathBuf,
}

/// What of Codex this process runs under.
enum Above {
    Nothing,
    /// One on a terminal: the environment is that one's.
    Own,
    /// The server all of them share.
    Shared(Process),
    /// One that another Codex started (`codex exec`): no pane is its own.
    Nested,
}

/// Whom the Codex hook that got `hook` on its stdin speaks for. `None`: it
/// could not be read.
pub(super) fn speaks_for(hook: Option<&Value>) -> Speaks {
    let server = match codex_above() {
        Above::Nothing | Above::Own => return Speaks::AsItsEnvironmentSays,
        Above::Nested => return Speaks::Unknown(None),
        Above::Shared(server) => server,
    };
    let word = |name: &str| hook.and_then(|hook| hook[name].as_str());
    let (Some(session), Some(turn)) = (word("session_id"), word("turn_id")) else {
        return Speaks::Unknown(None);
    };
    // A subagent's prompt is the agent's own.
    let prompt = word("prompt").filter(|_| {
        word("hook_event_name") == Some("UserPromptSubmit") && word("agent_id").is_none()
    });
    let terminals = terminals_of(&server);
    let mut asked_of = prompt.map_or_default(|prompt| {
        let dir = word("cwd").map(|dir| resolved(Path::new(dir)));
        let given = |terminal: &Process| {
            terminal.was_given(prompt) && dir == Some(resolved(&terminal.dir()))
        };
        shown(&terminals, given)
    });
    // One of them may be in no pane of imkr's.
    if asked_of.iter().filter(|terminal| terminal.given).count() > 1 {
        for terminal in &mut asked_of {
            terminal.given = false;
        }
    }
    let asked = || Request::CodexTurn {
        sessions: vec![session.to_owned()],
        turn: Some(turn.to_owned()),
        prompt: prompt.map(str::to_owned),
        terminals: asked_of.clone(),
    };
    let answers = ask(&sockets(Some(&server), &terminals), asked);
    // The turn itself is known to one pane only, whoever else is silent.
    answers
        .one("own")
        .or_else(|| answers.only("sent"))
        .map_or(Speaks::Unknown(None), Speaks::For)
}

/// Puts a command that a Codex runs, `imkr ARGS`, into that Codex's own
/// pane: all that names the caller reads it from the environment. Where the
/// pane cannot be told, a command that acts or speaks for it is refused, as
/// it would do so in another agent's name, and one that only reads goes on
/// without a pane of its own.
///
/// # Safety
///
/// Changes the environment: no other thread may run yet.
pub unsafe fn follow_codex(args: &[String]) -> Result<()> {
    let command = args.first().map_or("", String::as_str);
    // A hook has its session on stdin, see `speaks_for`.
    let hook = command == "status" && args.iter().any(|arg| arg == "--agent");
    if hook || SERVING.contains(&command) {
        return Ok(());
    }
    match runs_for() {
        Speaks::AsItsEnvironmentSays => {}
        // SAFETY: the caller promises that no other thread runs.
        Speaks::For(place) => unsafe {
            std::env::set_var("IMKR_PANE", place.pane.to_string());
            std::env::set_var("IMKR_SOCKET", place.socket);
            match place.session {
                Some(session) => std::env::set_var("IMKR_SESSION", session),
                None => std::env::remove_var("IMKR_SESSION"),
            }
            // The same pane as the tmux shim names it.
            if std::env::var_os("TMUX_PANE").is_some() {
                std::env::set_var("TMUX_PANE", format!("%{}", place.pane));
            }
        },
        // SAFETY: as above.
        Speaks::Unknown(_) if needs_no_pane(args) => unsafe { std::env::remove_var("IMKR_PANE") },
        Speaks::Unknown(silent) => bail!(refusal(silent.as_deref())),
    }
    Ok(())
}

/// Why a command of an unknown pane is refused, and the way out.
fn refusal(silent: Option<&str>) -> String {
    let (why, way_out) = match silent {
        Some(session) => (
            format!(
                "the imkr session {session} does not answer, or runs imkr 0.21.228 or older, and \
                 may be the one that sent its prompt"
            ),
            "Try again once it answers, or is updated with `imkr update`, with a new prompt",
        ),
        None => (
            "no pane is known to have sent the prompt this turn began with".to_owned(),
            "Let imkr's hooks run in it (`imkr hooks --install`) and send a new prompt",
        ),
    };
    format!(
        "imkr cannot tell which pane this Codex turn is of, and does not act in another agent's \
         name: all Codex share one background server, and {why}. {way_out}. Or start it with \
         `codex --no-daemon`; in Codex's sandbox that needs imkr's hooks too"
    )
}

/// Whether `imkr ARGS` only reads or looks after imkr itself: it does
/// nothing in the name of a pane.
fn needs_no_pane(args: &[String]) -> bool {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let helps = words.first().is_some_and(|word| HELPS.contains(word));
    (helps && super::wants_help(args))
        || matches!(
            words.as_slice(),
            [
                "ls" | "dirs"
                    | "keys"
                    | "list"
                    | "mail"
                    | "conversation"
                    | "agents"
                    | "read"
                    | "explain"
                    | "operator"
                    | "builds"
                    | "roles"
                    | "skill"
                    | "--skill"
                    | "completions"
                    | "complete"
                    | "hooks"
                    | "settings"
                    | "update"
                    | "upgrade"
                    | "version"
                    | "-V"
                    | "--version"
                    | "help"
                    // By hand: quiet without a pane, as outside imkr.
                    | "status",
                ..
            ] | [
                "question" | "frage" | "answer" | "antwort" | "worktree" | "hive",
                "ls",
                ..
            ] | ["checkpoints", "ls" | "diff", ..]
                | ["plugin" | "template", "ls"]
                | ["boot" | "screen", "status"]
                | ["hosts", "vpn" | "tailnet"]
                | ["share", "--json"]
                | ["account" | "accounts", "ls" | "usage", ..]
                | ["tmux", "-V"]
                // Bare these only show.
                | [
                    "account"
                        | "accounts"
                        | "hosts"
                        | "archive"
                        | "checkpoints"
                        | "wabe"
                        | "plugins"
                        | "plugin"
                        | "outbox"
                        | "share"
                        | "boot"
                ]
        )
}

/// Whom this command speaks for, if a Codex runs it.
fn runs_for() -> Speaks {
    let mine = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    // A subagent's thread has an id of its own.
    let sessions: Vec<String> = ["CODEX_SESSION_ID", "CODEX_THREAD_ID"]
        .into_iter()
        .filter_map(mine)
        .collect();
    let (server, terminals) = match codex_above() {
        Above::Nested => return Speaks::Unknown(None),
        Above::Own => return Speaks::AsItsEnvironmentSays,
        Above::Nothing => {
            // In Codex's sandbox on Linux, which has processes of its own, or
            // left running by a command that ended: the server is not
            // above it, and the environment is its all the same. In a
            // pane imkr's server is above: the session may be that of a
            // Codex this server was once started by.
            if sessions.is_empty() || runs_in_a_pane() || crate::protocol::test_socket().is_some() {
                return Speaks::AsItsEnvironmentSays;
            }
            // Without a pane it would count as the user.
            if mine("IMKR_PANE").is_none() {
                return Speaks::Unknown(None);
            }
            (None, Vec::new())
        }
        Above::Shared(server) => {
            if PLACED
                .iter()
                .any(|name| mine(name).as_deref() != server.var(name))
            {
                return Speaks::AsItsEnvironmentSays;
            }
            let terminals = terminals_of(&server);
            // A tool server Codex started is for all of them.
            if sessions.is_empty() && terminals.len() != 1 {
                return Speaks::Unknown(None);
            }
            (Some(server), terminals)
        }
    };
    let asked = || Request::CodexTurn {
        sessions: sessions.clone(),
        turn: None,
        prompt: None,
        terminals: shown(&terminals, |_| false),
    };
    let answers = ask(&sockets(server.as_ref(), &terminals), asked);
    match answers.only("own") {
        Some(place) => Speaks::For(place),
        None => Speaks::Unknown(answers.silent),
    }
}

/// `terminals`, as the servers are asked about them.
fn shown(terminals: &[Process], given: impl Fn(&Process) -> bool) -> Vec<CodexTerminal> {
    terminals
        .iter()
        .map(|terminal| CodexTerminal {
            group: terminal.group,
            given: given(terminal),
        })
        .collect()
}

/// Whether an imkr, the server of a pane, is among this process's ancestors.
fn runs_in_a_pane() -> bool {
    ancestors().any(|pid| {
        let argv = platform::cmdline(pid).unwrap_or_default();
        platform::parts(&argv)
            .next()
            .and_then(|program| Path::new(std::str::from_utf8(program).ok()?).file_name())
            .is_some_and(|name| name.to_string_lossy().starts_with("imkr"))
    })
}

/// The imkr servers a Codex's pane may be in: every session's here, and those
/// the Codex were started in.
fn sockets(server: Option<&Process>, terminals: &[Process]) -> Vec<PathBuf> {
    let started_in = server.into_iter().chain(terminals);
    let mut sockets: Vec<PathBuf> = crate::protocol::sessions()
        .iter()
        .filter_map(|name| crate::protocol::session_socket(name).ok())
        .chain(started_in.filter_map(|codex| codex.var("IMKR_SOCKET").map(PathBuf::from)))
        // A session's old name is a link.
        .map(|socket| resolved(&socket))
        .collect();
    sockets.sort();
    sockets.dedup();
    sockets
}

/// What the servers said to a `Request::CodexTurn`.
struct Answers {
    given: Vec<(PathBuf, Value)>,
    /// A session that did not answer: a pane there may be the one, or
    /// another that sent the same.
    silent: Option<String>,
}

/// What each of `sockets` answers to `asked`, all at once: a session that
/// hangs holds the others up no longer than one does.
fn ask(sockets: &[PathBuf], asked: impl Fn() -> Request + Sync) -> Answers {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};
    let asked = &asked;
    let answers: Vec<_> = std::thread::scope(|scope| {
        let asking: Vec<_> = sockets
            .iter()
            .map(|socket| scope.spawn(move || crate::client::codex_turn_at(socket, asked())))
            .collect();
        asking.into_iter().map(|one| one.join().ok()).collect()
    });
    let mut all = Answers {
        given: Vec::new(),
        silent: None,
    };
    for (socket, answer) in sockets.iter().zip(answers) {
        match answer {
            Some(Ok(answer)) => all.given.push((socket.clone(), answer)),
            // No session there any more.
            Some(Err(e))
                if e.chain()
                    .filter_map(|e| e.downcast_ref::<std::io::Error>())
                    .any(|e| matches!(e.kind(), ConnectionRefused | NotFound)) => {}
            // Also one of before 0.21.229, which hangs up.
            _ => {
                let name = socket.file_stem().unwrap_or(socket.as_os_str());
                all.silent = Some(name.to_string_lossy().into_owned());
            }
        }
    }
    all
}

impl Answers {
    /// The one pane named as `which`. Two are none: the same text may have
    /// gone off in both.
    fn one(&self, which: &str) -> Option<Place> {
        let mut found = self.given.iter().flat_map(|(socket, answer)| {
            let panes = answer[which].as_array().map_or(&[][..], Vec::as_slice);
            panes.iter().filter_map(|pane| {
                Some(Place {
                    pane: pane.as_u64()?.try_into().ok()?,
                    socket: socket.clone(),
                    session: answer["name"].as_str().map(str::to_owned),
                })
            })
        });
        let place = found.next()?;
        found.next().is_none().then_some(place)
    }

    /// The same, if every server answered and no pane's own turn speaks
    /// against it.
    fn only(&self, which: &str) -> Option<Place> {
        let owned = |(_, answer): &(PathBuf, Value)| {
            answer["own"].as_array().is_some_and(|own| !own.is_empty())
        };
        if self.silent.is_some() || (which != "own" && self.given.iter().any(owned)) {
            return None;
        }
        self.one(which)
    }
}

/// What of Codex this process runs under: the nearest one counts.
fn codex_above() -> Above {
    let Some(own) = platform::user(std::process::id()) else {
        return Above::Nothing;
    };
    let mut above = ancestors().filter_map(|pid| Process::of(pid, own));
    match above.next() {
        None => Above::Nothing,
        Some(server) if server.is_shared_server() => Above::Shared(server),
        // A launcher is in the group of the Codex it became; what a Codex
        // runs is in a group of its own.
        Some(nearest)
            if above.any(|codex| codex.group != nearest.group || codex.is_shared_server()) =>
        {
            Above::Nested
        }
        _ => Above::Own,
    }
}

/// The Codex terminals `server` may work for.
fn terminals_of(server: &Process) -> Vec<Process> {
    platform::pids()
        .into_iter()
        .filter_map(|pid| Process::of(pid, server.user))
        .filter(|process| process.is_terminal_of(server))
        .collect()
}

/// This process's parent, its parent, and so on.
fn ancestors() -> impl Iterator<Item = u32> {
    let parent = |pid: &u32| {
        platform::parent_and_name(*pid)
            .map(|(parent, _)| parent)
            .filter(|parent| *parent > 1)
    };
    std::iter::successors(parent(&std::process::id()), parent).take(ANCESTORS)
}

/// `path` without links and `..`, or as it is when it is not there.
fn resolved(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

impl Process {
    /// A Codex of `user`: of any other program nothing but its arguments is
    /// read, and root, who may read them all, goes by nobody else's.
    fn of(pid: u32, user: u32) -> Option<Self> {
        if platform::user(pid)? != user {
            return None;
        }
        let words = |raw: &[u8]| -> Vec<String> {
            platform::parts(raw)
                .map(|word| String::from_utf8_lossy(word).into_owned())
                .collect()
        };
        let argv = words(&platform::cmdline(pid)?);
        if Path::new(argv.first()?).file_name()? != "codex" {
            return None;
        }
        let env = words(&platform::environ(pid)?)
            .iter()
            .filter_map(|var| var.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let cwd = platform::cwd(pid)?;
        Some(Self {
            user,
            group: platform::group(pid)?,
            argv,
            env,
            cwd,
        })
    }

    fn var(&self, name: &str) -> Option<&str> {
        let (_, value) = self.env.iter().find(|(var, _)| var == name)?;
        (!value.is_empty()).then_some(value)
    }

    fn has(&self, word: &str) -> bool {
        self.argv.iter().skip(1).any(|arg| arg == word)
    }

    fn is_shared_server(&self) -> bool {
        self.has("app-server")
    }

    /// Whether this is a Codex on a terminal that `server` may work for.
    fn is_terminal_of(&self, server: &Self) -> bool {
        !["app-server", "exec", "--no-daemon"]
            .iter()
            .any(|word| self.has(word))
            && self.home().is_some()
            && self.home() == server.home()
    }

    fn home(&self) -> Option<PathBuf> {
        let home = match self.var("CODEX_HOME") {
            Some(home) => PathBuf::from(home),
            None => Path::new(self.var("HOME")?).join(".codex"),
        };
        Some(resolved(&home))
    }

    /// The directory its Codex works in: `-C DIR`, else where it runs.
    fn dir(&self) -> PathBuf {
        let mut args = self.argv.iter().skip(1);
        while let Some(arg) = args.next() {
            let dir = if arg == "-C" || arg == "--cd" {
                args.next().map(String::as_str)
            } else {
                arg.strip_prefix("--cd=")
                    .or_else(|| arg.strip_prefix("-C="))
                    .or_else(|| arg.strip_prefix("-C"))
            };
            if let Some(dir) = dir {
                return self.cwd.join(dir);
            }
        }
        self.cwd.clone()
    }

    /// Whether it was started with `prompt` (`codex PROMPT`).
    fn was_given(&self, prompt: &str) -> bool {
        self.argv
            .iter()
            .skip(1)
            .any(|arg| arg.trim() == prompt.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Codex that runs in `dir`.
    fn codex(dir: &str, args: &[&str]) -> Process {
        Process {
            user: 1000,
            group: 7,
            argv: std::iter::once("/usr/bin/codex")
                .chain(args.iter().copied())
                .map(str::to_owned)
                .collect(),
            env: vec![("CODEX_HOME".to_owned(), "/home/.codex".to_owned())],
            cwd: dir.into(),
        }
    }

    #[test]
    fn a_codex_works_where_it_was_told_to() {
        assert_eq!(codex("/work/a", &["--yolo"]).dir(), Path::new("/work/a"));
        for args in [
            &["-C", "/work/c"][..],
            &["--cd=../c"],
            &["-C/work/c"],
            &["-C=/work/c"],
        ] {
            let dir = resolved(&codex("/work/a", args).dir());
            assert!(
                dir == Path::new("/work/c") || dir == Path::new("/work/a/../c"),
                "{args:?}: {dir:?}"
            );
        }
    }

    /// `imkr worktree` and a fleet start `codex PROMPT`.
    #[test]
    fn a_prompt_on_the_command_line_is_seen() {
        let started = codex("/work", &["--yolo", "do it \n"]);
        assert!(started.was_given("do it"));
        assert!(!started.was_given("do") && !started.was_given("/usr/bin/codex"));
    }

    #[test]
    fn only_one_pane_speaks() {
        let answer = |session: &str, own: &[PaneId], sent: &[PaneId]| {
            let answer = serde_json::json!({ "own": own, "sent": sent, "name": session });
            (PathBuf::from(format!("/run/{session}.sock")), answer)
        };
        let found = |which: &str, given: &[(PathBuf, Value)], is_silent: bool| {
            let given = given.to_vec();
            let silent = is_silent.then(|| "two".to_owned());
            let place = Answers { given, silent }.only(which)?;
            Some((place.session.unwrap(), place.pane))
        };
        let here = Some(("one".to_owned(), 1));
        let (none, sent) = (answer("two", &[], &[]), answer("one", &[], &[1]));
        for which in ["own", "sent"] {
            assert_eq!(found(which, &[], false), None);
            assert_eq!(found(which, std::slice::from_ref(&none), false), None);
        }
        assert_eq!(found("sent", &[none.clone(), sent.clone()], false), here);
        // The same text went off in two panes, here or in another session, or
        // may have in one that does not answer.
        assert_eq!(found("sent", &[answer("one", &[], &[1, 2])], false), None);
        let two = [sent.clone(), answer("two", &[], &[4])];
        assert_eq!(found("sent", &two, false), None);
        assert_eq!(found("sent", &[none.clone(), sent], true), None);
        // The turn is one's already: who sent the same is not in it.
        let owned = [answer("one", &[1], &[]), answer("two", &[], &[4])];
        assert_eq!(found("sent", &owned, false), None);
        assert_eq!(found("own", &owned, false), here);
        assert_eq!(found("own", &owned, true), None);
        assert_eq!(found("own", &[answer("one", &[1, 2], &[])], false), None);
    }

    /// A session that is gone is none; one that hangs up, as servers before
    /// 0.21.229 do with this request, or never answers may know of the turn.
    #[test]
    fn a_silent_session_leaves_it_open() {
        let asked = || Request::CodexTurn {
            sessions: Vec::new(),
            turn: None,
            prompt: None,
            terminals: Vec::new(),
        };
        let dir = crate::testdir::root().join("silent");
        std::fs::create_dir(&dir).unwrap();
        let (gone, left) = (dir.join("gone.sock"), dir.join("left.sock"));
        drop(std::os::unix::net::UnixListener::bind(&left).unwrap());
        assert_eq!(ask(&[gone.clone(), left], asked).silent, None);
        let old = dir.join("old.sock");
        let server = std::os::unix::net::UnixListener::bind(&old).unwrap();
        let hangs_up = std::thread::spawn(move || drop(server.accept()));
        let silent = ask(&[gone, old], asked).silent;
        assert_eq!(silent.as_deref(), Some("old"));
        assert!(refusal(silent.as_deref()).contains("session old does not answer"));
        // Nobody is silent: only the hooks help in Codex's sandbox.
        let unknown = refusal(None);
        assert!(!unknown.contains("does not answer"), "{unknown}");
        assert!(unknown.ends_with("in Codex's sandbox that needs imkr's hooks too"));
        hangs_up.join().unwrap();
    }

    #[test]
    fn only_terminals_that_share_the_server_count() {
        let server = codex("/work", &["app-server", "--managed-daemon"]);
        assert!(server.is_shared_server());
        assert!(codex("/work", &["--yolo"]).is_terminal_of(&server));
        for args in [&["--no-daemon"][..], &["exec", "do it"], &["app-server"]] {
            assert!(!codex("/work", args).is_terminal_of(&server), "{args:?}");
        }
        let mut elsewhere = codex("/work", &[]);
        elsewhere.env[0].1 = "/home/other".to_owned();
        assert!(!elsewhere.is_terminal_of(&server));
        // Without CODEX_HOME it is the one in HOME.
        elsewhere.env[0] = ("HOME".to_owned(), "/home".to_owned());
        assert!(elsewhere.is_terminal_of(&server));
    }

    /// Root sees everybody's processes; anyone can call one `codex`.
    #[test]
    fn a_codex_of_another_user_does_not_count() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("/bin/sh")
            .arg0("codex")
            .args(["-c", "echo; read x"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Its first output: now it is the shell, no longer this process.
        let mut line = [0];
        let out = child.stdout.as_mut().unwrap();
        std::io::Read::read_exact(out, &mut line).unwrap();
        let own = platform::user(std::process::id()).unwrap();
        let (mine, others) = (
            Process::of(child.id(), own),
            Process::of(child.id(), own + 1),
        );
        drop(child.stdin.take());
        child.wait().unwrap();
        assert!(mine.is_some_and(|codex| codex.user == own));
        assert!(others.is_none());
    }

    #[test]
    fn without_a_pane_only_what_reads_goes_on() {
        let goes_on = |line: &str| {
            let args: Vec<String> = line.split(' ').map(str::to_owned).collect();
            needs_no_pane(&args)
        };
        for line in [
            "ls --json",
            "read api/0",
            "question ls",
            "account usage",
            "checkpoints",
            "checkpoints ls",
            "checkpoints diff 2 -- src",
            "wabe",
            "plugins",
            "plugin ls",
            "template ls",
            "boot status",
            "hosts vpn",
            "outbox",
            "share --json",
            "screen status",
        ] {
            assert!(goes_on(line), "{line}");
        }
        assert!(goes_on("msg --help") && goes_on("status working"));
        assert!(goes_on("tmux -V") && !goes_on("tmux split-window"));
        for line in [
            "msg api/0 hello",
            "msg api/0 -- --help",
            "note --help",
            "screen shot --out --help",
            "rename --window 1 --help",
            "send --pane 3 yes",
            "spawn bee --brief x",
            "new -- claude",
            "note buy milk",
            "question add which",
            "answer add --q a b",
            "account switch claude:b",
            "run make",
            "checkpoints restore 2 --yes",
            "wabe install",
            "plugin add owner/repo",
            "template start api",
            "boot run",
            "hosts add box",
            "outbox take box",
            "share unset",
        ] {
            assert!(!goes_on(line), "{line}");
        }
    }
}
