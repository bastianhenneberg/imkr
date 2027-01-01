//! Which pane a Codex is in, where the environment does not say.
//!
//! Every Codex of one `CODEX_HOME` shares an app-server, started by the
//! first of them (measured at 0.175). Its hooks, and the commands a Codex
//! runs, are children of that server and have its environment: `IMKR_PANE`
//! is the first Codex's pane, whichever pane the turn is in, and stays so
//! when that one is long gone. What is true is the session (a hook's JSON,
//! a command's `CODEX_THREAD_ID`), a hook's directory, and the environment
//! of the Codex terminals, which are processes of their own.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde_json::Value;

use crate::layout::PaneId;
use crate::platform;

/// How many processes up from the hook the shared server is looked for.
const ANCESTORS: usize = 32;

/// The events that begin a turn: only these can bring a pane a session it
/// did not show before.
const BEGINS: [&str; 2] = ["SessionStart", "UserPromptSubmit"];

/// What of the environment says which imkr a command is for. One that
/// changed any of it means another: a session it starts, a test's own world.
const WORLD: [&str; 7] = [
    "IMKR_PANE",
    "IMKR_SOCKET",
    "IMKR_SESSION",
    "IMKR_CONFIG",
    "HOME",
    "XDG_RUNTIME_DIR",
    "XDG_STATE_HOME",
];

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
    /// the screen; a guess would hand one agent's mail to another.
    Unknown,
}

/// A process, as far as it matters here.
#[derive(Clone, Debug, Default)]
struct Process {
    user: u32,
    argv: Vec<String>,
    env: Vec<(String, String)>,
    cwd: PathBuf,
}

/// Whom the Codex hook that got `hook` on its stdin speaks for.
pub(super) fn speaks_for(hook: &Value) -> Speaks {
    let Some(server) = shared_server() else {
        return Speaks::AsItsEnvironmentSays;
    };
    choose(&terminals_of(&server), hook, session_at).map_or(Speaks::Unknown, Speaks::For)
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
        },
        // SAFETY: as above.
        Speaks::Unknown if needs_no_pane(args) => unsafe { std::env::remove_var("IMKR_PANE") },
        Speaks::Unknown => bail!(
            "imkr cannot tell which pane this Codex is in, as several share one background \
             server, and does not act in another agent's name. Let imkr's hooks run in it \
             (`imkr hooks --install`), or start it with `codex --no-daemon`"
        ),
    }
    Ok(())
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
                    | "checkpoints"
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
            ] | ["account" | "accounts", "ls" | "usage", ..]
                | ["account" | "accounts" | "hosts" | "archive"]
        )
}

/// Whom this command speaks for, if a Codex runs it.
fn runs_for() -> Speaks {
    let mine = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    // A subagent's thread has an id of its own.
    let ids = [mine("CODEX_SESSION_ID"), mine("CODEX_THREAD_ID")];
    let ids: Vec<&str> = ids.iter().flatten().map(String::as_str).collect();
    let Some(server) = shared_server() else {
        let sandboxed = in_codex_sandbox() && !ids.is_empty();
        if !sandboxed || crate::protocol::test_socket().is_some() {
            return Speaks::AsItsEnvironmentSays;
        }
        // Without a pane it would count as the user.
        if mine("IMKR_PANE").is_none() {
            return Speaks::Unknown;
        }
        return only(panes_here(), &ids).map_or(Speaks::Unknown, Speaks::For);
    };
    if WORLD
        .iter()
        .any(|name| mine(name).as_deref() != server.var(name))
    {
        return Speaks::AsItsEnvironmentSays;
    }
    choose_for_command(&terminals_of(&server), &ids, session_at)
        .map_or(Speaks::Unknown, Speaks::For)
}

/// Whether this runs in Codex's sandbox on Linux (`codex-linux-sandbox`),
/// which has processes of its own: neither the server nor the terminals can
/// be seen from in there. Without network access no imkr is reached either.
fn in_codex_sandbox() -> bool {
    let argv = platform::cmdline(1).unwrap_or_default();
    platform::parts(&argv)
        .next()
        .and_then(|program| Path::new(std::str::from_utf8(program).ok()?).file_name())
        .is_some_and(|name| name.to_string_lossy().starts_with("codex"))
}

/// The panes of every session here, each with the agent's session it shows.
fn panes_here() -> Vec<(Place, String)> {
    let mut found = Vec::new();
    for name in crate::protocol::sessions() {
        let Ok(socket) = crate::protocol::session_socket(&name) else {
            continue;
        };
        let panes = crate::client::panes_at(&socket).unwrap_or_default();
        for pane in panes.as_array().into_iter().flatten() {
            let id = pane["pane"].as_u64().and_then(|id| id.try_into().ok());
            if let (Some(id), Some(shows)) = (id, pane["session"].as_str()) {
                let place = Place {
                    pane: id,
                    socket: socket.clone(),
                    session: Some(name.clone()),
                };
                found.push((place, shows.to_owned()));
            }
        }
    }
    found
}

/// The only one of `panes` that shows one of `sessions`.
fn only(panes: Vec<(Place, String)>, sessions: &[&str]) -> Option<Place> {
    let mut with_it = panes
        .into_iter()
        .filter(|(_, shows)| sessions.contains(&shows.as_str()));
    let (place, _) = with_it.next()?;
    with_it.next().is_none().then_some(place)
}

/// The shared server this process runs under.
fn shared_server() -> Option<Process> {
    let own = platform::user(std::process::id())?;
    ancestors()
        .filter_map(|pid| Process::of(pid, own))
        .find(Process::is_shared_server)
}

/// The Codex terminals `server` may work for.
fn terminals_of(server: &Process) -> Vec<Process> {
    platform::pids()
        .into_iter()
        .filter_map(|pid| Process::of(pid, server.user))
        .filter(|process| process.is_terminal_of(server))
        .collect()
}

/// The session imkr knows each of `terminals` to show.
fn sessions_of(
    terminals: &[Process],
    session_at: impl Fn(&Place) -> Option<String>,
) -> Vec<Option<String>> {
    terminals
        .iter()
        .map(|terminal| session_at(&terminal.place()?))
        .collect()
}

/// Those of `terminals` that show one of `sessions`, by what imkr knows of them, or
/// were started with it (`codex resume ID`).
fn with_session<'a>(
    terminals: &'a [Process],
    known: &[Option<String>],
    sessions: &[&str],
) -> Vec<&'a Process> {
    terminals
        .iter()
        .zip(known)
        .filter(|(terminal, known)| match known {
            Some(known) => sessions.contains(&known.as_str()),
            None => sessions.iter().any(|session| terminal.has(session)),
        })
        .map(|(terminal, _)| terminal)
        .collect()
}

/// The pane, among those of `terminals`, whose Codex runs a command in
/// one of `sessions`. Its directory says nothing: a Codex may run one anywhere.
fn choose_for_command(
    terminals: &[Process],
    sessions: &[&str],
    session_at: impl Fn(&Place) -> Option<String>,
) -> Option<Place> {
    if sessions.is_empty() {
        // A tool server Codex started: it is for all of them.
        let [only] = terminals else {
            return None;
        };
        return only.place();
    }
    let known = sessions_of(terminals, session_at);
    match with_session(terminals, &known, sessions).as_slice() {
        [] => {}
        [one] => return one.place(),
        _ => return None,
    }
    // Else the only one it can be: the others show another session.
    let mut open = terminals
        .iter()
        .zip(&known)
        .filter(|(_, known)| known.is_none());
    let (Some((only, _)), None) = (open.next(), open.next()) else {
        return None;
    };
    only.place()
}

/// The pane, among those of `terminals`, whose Codex the hook is of.
/// `session_at` is the session imkr knows a pane to show.
fn choose(
    terminals: &[Process],
    hook: &Value,
    session_at: impl Fn(&Place) -> Option<String>,
) -> Option<Place> {
    let session = hook["session_id"].as_str()?;
    let dir = resolved(Path::new(hook["cwd"].as_str()?));
    let known = sessions_of(terminals, session_at);
    // The session itself says it, wherever that Codex works.
    match with_session(terminals, &known, &[session]).as_slice() {
        [] => {}
        [one] => return one.place(),
        _ => return None,
    }
    // Else the one alone in its directory, if that one is in a pane.
    let mut here = terminals
        .iter()
        .zip(&known)
        .filter(|(terminal, _)| resolved(&terminal.dir()) == dir);
    let (Some((only, known)), None) = (here.next(), here.next()) else {
        return None;
    };
    let begins = hook["hook_event_name"]
        .as_str()
        .is_some_and(|event| BEGINS.contains(&event));
    (begins || known.is_none()).then(|| only.place())?
}

/// The session the pane's server knows it to show.
fn session_at(place: &Place) -> Option<String> {
    let panes = crate::client::panes_at(&place.socket).ok()?;
    let pane = panes
        .as_array()?
        .iter()
        .find(|pane| pane["pane"] == place.pane)?;
    pane["session"].as_str().map(str::to_owned)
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
                arg.strip_prefix("--cd=").or_else(|| arg.strip_prefix("-C"))
            };
            if let Some(dir) = dir {
                return self.cwd.join(dir);
            }
        }
        self.cwd.clone()
    }

    /// The pane it runs in, `None` outside imkr.
    fn place(&self) -> Option<Place> {
        Some(Place {
            pane: self.var("IMKR_PANE")?.parse().ok()?,
            socket: self.var("IMKR_SOCKET")?.into(),
            session: self.var("IMKR_SESSION").map(str::to_owned),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Codex in `dir`, in pane `pane` of imkr (`None`: outside).
    fn codex(pane: Option<PaneId>, dir: &str, args: &[&str]) -> Process {
        let mut env = vec![("CODEX_HOME".to_owned(), "/home/.codex".to_owned())];
        if let Some(pane) = pane {
            env.push(("IMKR_PANE".to_owned(), pane.to_string()));
            env.push(("IMKR_SOCKET".to_owned(), "/run/one.sock".to_owned()));
        }
        Process {
            user: 1000,
            argv: std::iter::once("/usr/bin/codex")
                .chain(args.iter().copied())
                .map(str::to_owned)
                .collect(),
            env,
            cwd: dir.into(),
        }
    }

    fn hook(event: &str, dir: &str) -> Value {
        serde_json::json!({ "hook_event_name": event, "session_id": "mine", "cwd": dir })
    }

    /// The pane chosen; `known` are the sessions imkr knows by pane.
    fn chosen(terminals: &[Process], hook: &Value, known: &[(PaneId, &str)]) -> Option<PaneId> {
        let session_at = |place: &Place| {
            known
                .iter()
                .find(|(pane, _)| *pane == place.pane)
                .map(|(_, session)| (*session).to_owned())
        };
        choose(terminals, hook, session_at).map(|place| place.pane)
    }

    #[test]
    fn the_codex_in_the_hooks_directory_is_the_one() {
        let two = [
            codex(Some(0), "/work/a", &[]),
            codex(Some(1), "/work/b", &[]),
        ];
        assert_eq!(chosen(&two, &hook("Stop", "/work/b"), &[]), Some(1));
        assert_eq!(chosen(&two, &hook("Stop", "/work/c"), &[]), None);
        // `-C` says where it works, in each way of writing it.
        for args in [&["-C", "/work/c"][..], &["--cd=../c"], &["-C/work/c"]] {
            let moved = [
                codex(Some(0), "/work/a", &[]),
                codex(Some(1), "/work", args),
            ];
            let dir = moved[1].dir();
            assert_eq!(
                chosen(&moved, &hook("Stop", dir.to_str().unwrap()), &[]),
                Some(1),
                "{args:?}"
            );
            assert_eq!(
                chosen(&moved, &hook("Stop", "/work"), &[]),
                None,
                "{args:?}"
            );
        }
    }

    #[test]
    fn two_in_one_directory_are_told_apart_by_a_known_session_only() {
        let two = [codex(Some(0), "/work", &[]), codex(Some(1), "/work", &[])];
        assert_eq!(chosen(&two, &hook("UserPromptSubmit", "/work"), &[]), None);
        let known = [(0, "other"), (1, "mine")];
        assert_eq!(chosen(&two, &hook("Stop", "/work"), &known), Some(1));
        // One of them outside imkr: it may be that one's.
        let outside = [codex(Some(0), "/work", &[]), codex(None, "/work", &[])];
        assert_eq!(chosen(&outside, &hook("Stop", "/work"), &[]), None);
    }

    /// `codex resume` opens a session of another directory.
    #[test]
    fn a_session_is_found_in_another_directory() {
        let two = [
            codex(Some(0), "/work/a", &[]),
            codex(Some(1), "/work/b", &["resume", "mine"]),
        ];
        let hook = hook("UserPromptSubmit", "/work/a");
        assert_eq!(chosen(&two, &hook, &[]), Some(1));
        assert_eq!(chosen(&two, &hook, &[(1, "mine")]), Some(1));
        // It went on to another session since: the argument is old.
        assert_eq!(chosen(&two, &hook, &[(1, "other")]), Some(0));
        // Two that show it: neither.
        assert_eq!(chosen(&two, &hook, &[(0, "mine"), (1, "mine")]), None);
    }

    /// The turn of a closed Codex runs on in the server. Its end is not the
    /// end of the one that is open in the same directory by now.
    #[test]
    fn a_pane_takes_another_session_only_when_a_turn_begins() {
        let one = [codex(Some(0), "/work", &[])];
        let known = [(0, "other")];
        assert_eq!(chosen(&one, &hook("Stop", "/work"), &known), None);
        assert_eq!(
            chosen(&one, &hook("UserPromptSubmit", "/work"), &known),
            Some(0)
        );
    }

    #[test]
    fn only_terminals_that_share_the_server_count() {
        let server = codex(Some(0), "/work", &["app-server", "--managed-daemon"]);
        assert!(server.is_shared_server());
        assert!(codex(Some(1), "/work", &["--yolo"]).is_terminal_of(&server));
        for args in [&["--no-daemon"][..], &["exec", "do it"], &["app-server"]] {
            assert!(
                !codex(Some(1), "/work", args).is_terminal_of(&server),
                "{args:?}"
            );
        }
        let mut elsewhere = codex(Some(1), "/work", &[]);
        elsewhere.env[0].1 = "/home/other".to_owned();
        assert!(!elsewhere.is_terminal_of(&server));
        // Without CODEX_HOME it is the one in HOME.
        elsewhere.env[0] = ("HOME".to_owned(), "/home".to_owned());
        assert!(elsewhere.is_terminal_of(&server));
    }
    #[test]
    fn a_command_is_of_the_codex_whose_session_it_has() {
        let chosen = |terminals: &[Process], sessions: &[&str], known: &[(PaneId, &str)]| {
            let session_at = |place: &Place| {
                let found = known.iter().find(|(pane, _)| *pane == place.pane);
                found.map(|(_, session)| (*session).to_owned())
            };
            choose_for_command(terminals, sessions, session_at).map(|place| place.pane)
        };
        let two = [codex(Some(0), "/work", &[]), codex(Some(1), "/work", &[])];
        let mine = &["mine"][..];
        assert_eq!(chosen(&two, mine, &[(0, "other"), (1, "mine")]), Some(1));
        // A subagent's, by the session it belongs to.
        assert_eq!(chosen(&two, &["mine", "sub"], &[(1, "mine")]), Some(1));
        // The other one shows another: it is the one not known yet.
        assert_eq!(chosen(&two, mine, &[(0, "other")]), Some(1));
        assert_eq!(chosen(&two, mine, &[]), None);
        // Neither: a closed one's turn runs on.
        assert_eq!(chosen(&two, mine, &[(0, "other"), (1, "more")]), None);
        // The one it can only be is outside imkr.
        let outside = [codex(Some(0), "/work", &[]), codex(None, "/work", &[])];
        assert_eq!(chosen(&outside, mine, &[(0, "other")]), None);
        // A tool server has no session: only one alone can be meant.
        assert_eq!(chosen(&two[..1], &[], &[(0, "other")]), Some(0));
        assert_eq!(chosen(&two, &[], &[(0, "other"), (1, "mine")]), None);
    }

    #[test]
    fn in_the_sandbox_the_pane_that_shows_the_session_is_the_one() {
        let pane = |pane, shows: &str| {
            let place = Place {
                pane,
                socket: "/run/one.sock".into(),
                session: None,
            };
            (place, shows.to_owned())
        };
        let found = |panes, ids: &[&str]| only(panes, ids).map(|place| place.pane);
        let two = vec![pane(0, "other"), pane(1, "mine")];
        assert_eq!(found(two.clone(), &["mine", "sub"]), Some(1));
        assert_eq!(found(two, &["new"]), None);
        assert_eq!(
            found(vec![pane(0, "mine"), pane(1, "mine")], &["mine"]),
            None
        );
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
        for line in ["ls --json", "read api/0", "question ls", "account usage"] {
            assert!(goes_on(line), "{line}");
        }
        assert!(goes_on("msg --help") && goes_on("status working"));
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
        ] {
            assert!(!goes_on(line), "{line}");
        }
    }
}
