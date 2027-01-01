//! Which pane a Codex hook speaks for, where its environment does not say.
//!
//! Every Codex of one `CODEX_HOME` shares an app-server, started by the
//! first of them (measured at 0.175). The hooks are children of that server
//! and have its environment: `IMKR_PANE` is the first Codex's pane, whichever
//! pane the turn is in, and stays so when that one is long gone. What is
//! true is the hook's own JSON — its session and directory — and the
//! environment of the Codex terminals, which are processes of their own.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::layout::PaneId;
use crate::platform;

/// How many processes up from the hook the shared server is looked for.
const ANCESTORS: usize = 32;

/// The events that begin a turn: only these can bring a pane a session it
/// did not show before.
const BEGINS: [&str; 2] = ["SessionStart", "UserPromptSubmit"];

/// A pane, and the socket of the imkr server it is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub pane: PaneId,
    pub socket: PathBuf,
}

/// Whom a hook speaks for.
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
    argv: Vec<String>,
    env: Vec<(String, String)>,
    cwd: PathBuf,
}

/// Whom the Codex hook that got `hook` on its stdin speaks for.
pub(super) fn speaks_for(hook: &Value) -> Speaks {
    let Some(server) = ancestors()
        .filter_map(Process::of)
        .find(Process::is_shared_server)
    else {
        return Speaks::AsItsEnvironmentSays;
    };
    let terminals: Vec<Process> = platform::pids()
        .into_iter()
        .filter_map(Process::of)
        .filter(|process| process.is_terminal_of(&server))
        .collect();
    choose(&terminals, hook, session_at).map_or(Speaks::Unknown, Speaks::For)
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
    let known: Vec<Option<String>> = terminals
        .iter()
        .map(|terminal| session_at(&terminal.place()?))
        .collect();
    // The session itself says it, wherever that Codex works: imkr knows it,
    // or it was started with it (`codex resume ID`).
    let mut with_it = terminals
        .iter()
        .zip(&known)
        .filter(|(terminal, known)| match known {
            Some(known) => known == session,
            None => terminal.has(session),
        });
    if let Some((terminal, _)) = with_it.next() {
        return with_it.next().is_none().then(|| terminal.place())?;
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
    /// Codex only: of any other program nothing but its arguments is read.
    fn of(pid: u32) -> Option<Self> {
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
        Some(Self { argv, env, cwd })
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
}
