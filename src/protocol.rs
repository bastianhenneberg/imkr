//! The wire protocol between client and server, spoken over a Unix socket.
//!
//! Every message is one frame: a tag byte, the payload length as a 4 byte
//! big-endian integer, then the payload.

use crate::locks::Recover;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use crossterm::event::Event;
use serde::{Deserialize, Serialize};

use crate::agent::AgentState;
use crate::conversation::{Asks, Query};
use crate::layout::PaneId;

/// Frames larger than this are treated as a broken stream.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// Client to server.
#[derive(Debug, PartialEq)]
pub enum ClientMsg {
    /// A terminal event: key, paste, resize, ...
    Event(Event),
    /// Shut the server down, killing all panes.
    KillServer,
    /// Become an attached client, showing the session. A connection that
    /// does not send this only makes requests. With `alone`, the other
    /// attached clients are detached, as `tmux attach -d` does.
    Attach { alone: bool },
    /// A command from the CLI or an agent, answered with `ServerMsg::Reply`.
    Request(Request),
    /// What the client's terminal can do, sent after attaching and after
    /// every resize.
    Caps(Caps),
    /// A window from another session, `upgrade::MovedWindow` as JSON. The
    /// ptys follow right after as descriptors, see `fdpass`; the answer is
    /// a `ServerMsg::Reply`.
    Move(Vec<u8>),
    /// Typed into the pane this connection taps, see `Request::Tap`.
    Input(Vec<u8>),
    /// All the server sent before this `ServerMsg::Mark` is written to the
    /// terminal. Only ever the answer to one: a server from before ends the
    /// connection at a message it does not know.
    Marked(u32),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caps {
    /// Shows images sent with the kitty graphics protocol.
    pub graphics: bool,
    /// The size of a cell in pixels, for sizing images.
    pub cell_width: u16,
    pub cell_height: u16,
    /// Follows `ServerMsg::Switch` to `host:session`, i.e. to other
    /// machines. Clients from before do not, they are not sent there.
    #[serde(default)]
    pub hosts: bool,
    /// Follows `ServerMsg::Switch` to `…#pane`, showing that pane there.
    #[serde(default)]
    pub panes: bool,
    /// Follows `ServerMsg::Switch` to `…#new`, opening a window there.
    #[serde(default)]
    pub windows: bool,
    /// Opens URLs it is sent with `ServerMsg::Open`.
    #[serde(default)]
    pub open: bool,
    /// The machine the client runs on, when that is not the server's: where
    /// it can switch back to, with the sessions running there.
    #[serde(default)]
    pub origin: Option<Origin>,
    /// Shown in the middle of the screen for a moment: the session's name,
    /// in the first caps after a switch. A field rather than a request, so
    /// older servers skip it instead of dropping the client.
    #[serde(default)]
    pub banner: Option<String>,
    /// Where `banner` shows, as the client's machine is set up. A field of
    /// its own: servers of v0.21.8 read `banner` as a string.
    #[serde(default)]
    pub banner_at: crate::config::BannerAt,
    /// Which client this is, the same on every connection it makes: one
    /// that comes back after its line broke takes the place of the
    /// connection it had, which the server may not have seen end. Clients
    /// from before do not say.
    #[serde(default)]
    pub client: Option<String>,
    /// Answers `ServerMsg::Mark`. Clients from before would end at one.
    #[serde(default)]
    pub marks: bool,
    /// What it answers a mark for is in front of its user then, see
    /// `Surface::in_sight`. Clients that do not say so prove nothing.
    #[serde(default)]
    pub in_sight: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub host: String,
    pub sessions: Vec<String>,
    /// The same sessions with their agents, sent again every few seconds,
    /// so the sidebar there shows this machine as this one shows it.
    #[serde(default)]
    pub infos: Vec<SessionInfo>,
    /// The other machines the client's own imkr knows, with their
    /// sessions, so every machine shows them all and the client can be
    /// sent there (it connects from its own machine, with its own keys).
    #[serde(default)]
    pub hosts: Vec<HostInfo>,
    /// The name the client reached this server by, e.g. its ssh alias: how
    /// the user calls this machine, which may not be its hostname.
    #[serde(default)]
    pub via: Option<String>,
    /// The plugins of the client's machine, so they are at hand wherever
    /// the user works; they run where they are opened.
    #[serde(default)]
    pub plugins: Vec<crate::plugin::Plugin>,
    /// The session templates of the client's machine, for new sessions
    /// started from wherever the user works.
    #[serde(default)]
    pub templates: Vec<crate::template::Template>,
}

/// A machine with its sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    pub host: String,
    pub sessions: Vec<SessionInfo>,
    /// Why its sessions are unknown, as `short_problem` words it
    /// (`offline`): it did not answer, and `sessions` is empty. Versions
    /// before left such a machine out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl HostInfo {
    /// A machine as it answered when asked for its sessions, or why it
    /// did not. One that answers that it has none is not a problem.
    pub fn answered(host: String, answer: std::result::Result<Vec<SessionInfo>, String>) -> Self {
        let (sessions, problem) = match answer {
            Ok(sessions) => (sessions, None),
            Err(e) => match short_problem(&e) {
                problem if problem == NO_SESSIONS => (Vec::new(), None),
                problem => (Vec::new(), Some(problem)),
            },
        };
        Self {
            host,
            sessions,
            problem,
        }
    }

    /// Its sessions as the lists keep them: why not, for a machine that
    /// did not answer.
    pub fn answer(&self) -> std::result::Result<Vec<SessionInfo>, String> {
        match &self.problem {
            Some(problem) => Err(problem.clone()),
            None => Ok(self.sessions.clone()),
        }
    }
}

const NO_SESSIONS: &str = "no sessions";

/// Why a machine's sessions are unknown, in a few words for a list:
/// `error` is what asking it failed with, or such words already.
pub fn short_problem(error: &str) -> String {
    if error == NO_NEWS {
        NO_NEWS.into()
    } else if error.contains("command not found")
        || error.contains("unknown arguments")
        || error == TOO_OLD
    {
        TOO_OLD.into()
    } else if error.contains(NO_SESSIONS) {
        NO_SESSIONS.into()
    } else {
        "offline".into()
    }
}

const TOO_OLD: &str = "imkr there is too old or missing";

/// A machine the server asking for all (`crate::feed`) has not heard from
/// for a while: it hangs, and what it had may be old.
pub const NO_NEWS: &str = "no news";

/// A session as `imkr ls --json` lists it, for the session list and the
/// sidebar, here and from other machines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub name: String,
    pub panes: usize,
    pub windows: usize,
    /// How many agents are in each state, by state name.
    #[serde(default)]
    pub agents: BTreeMap<String, usize>,
    /// Every agent, for the sidebar of another session.
    #[serde(default)]
    pub agent_panes: Vec<AgentInfo>,
    /// Every pane, agents and shells, for the lists of every window and
    /// pane (`Ctrl+B W`, `Ctrl+B P`); `state` is empty without an agent.
    /// Empty from versions before.
    #[serde(default)]
    pub all_panes: Vec<AgentInfo>,
    /// Not running: `stopped` with the machine or a crash, `closed` on
    /// purpose. Going there brings it back. Versions before list neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dormant: Option<String>,
    /// When it stopped or was closed, seconds since 1970.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dormant_since: u64,
    /// For one that does not run: its id and what comes back with it,
    /// `0123456789ab · claude` or `… · shell only` (`Saved::summary`), so
    /// that it is told apart from an archived one of the same name. Empty
    /// for running ones and from versions before.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub saved: String,
    /// Who had this session started, as an address (`laptop:imker/0`):
    /// an agent that orchestrates others opens sessions for them, and
    /// they belong under it in every list. Empty for a session
    /// the user started, and from versions before.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// A keeper's session. False from versions before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keeper: bool,
    /// Marked "later at the computer" (`imkr later`): something here waits
    /// for the user, who would rather do it at a keyboard. None from
    /// versions before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<Later>,
    /// Its open questions to the user (`imkr question`): a keeper
    /// that waits for an answer shows it in every list. 0 from versions
    /// before.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub questions: usize,
    /// The name and id of the machine, and its register of the user's
    /// machines: only on the first entry of `imkr ls --json` asked with
    /// `machines::HOSTS_ENV`. Empty from versions before.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<crate::machines::Entry>,
    /// The id of the machine's newest event for the phones, and the events
    /// after the one the asking machine named (`live::EVENTS_ENV`): only
    /// on the first entry of `imkr ls --json`, see `live::tell_events`.
    /// Taken out where they arrive (`live::relay`). None from versions
    /// before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<crate::live::Spooled>,
    /// What the build tool there does (`imkr builds`): only on the first
    /// entry of `imkr ls --json`, and only where there is one. None from
    /// versions before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builds: Option<crate::builds::Builds>,
}

fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl SessionInfo {
    /// The default session `client::remote_sessions` names for a machine
    /// that runs none: a place to go, started when switched to, but no
    /// session yet. A running server always has a pane.
    pub fn is_stand_in(&self) -> bool {
        self.panes == 0 && self.dormant.is_none()
    }

    /// Whether it is a session that runs: neither the stand-in nor a
    /// stopped or closed one.
    pub fn runs(&self) -> bool {
        !self.is_stand_in() && self.dormant.is_none()
    }

    /// What a dormant session shows instead of its agents: "stopped 21:57"
    /// or "closed 12.10.".
    pub fn dormant_label(&self) -> Option<String> {
        let kind = self.dormant.as_deref()?;
        let when = chrono_like(self.dormant_since);
        Some(match when {
            Some(when) => format!("{kind} {when}"),
            None => kind.to_owned(),
        })
    }
}

/// `since` (seconds since 1970) as local time: `21:57` today, `12.10.`
/// before. `None` when unknown.
pub fn chrono_like(since: u64) -> Option<String> {
    if since == 0 {
        return None;
    }
    let local = |secs: i64| {
        let t = secs as libc::time_t;
        // SAFETY: localtime_r only writes the `tm` it is given.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: localtime_r only writes the `tm` it is given.
        let ok = !unsafe { libc::localtime_r(&raw const t, &raw mut tm) }.is_null();
        ok.then_some(tm)
    };
    let then = local(i64::try_from(since).ok()?)?;
    let now = local(
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs(),
        )
        .ok()?,
    )?;
    if (then.tm_year, then.tm_yday) == (now.tm_year, now.tm_yday) {
        Some(format!("{:02}:{:02}", then.tm_hour, then.tm_min))
    } else {
        Some(format!("{:02}.{:02}.", then.tm_mday, then.tm_mon + 1))
    }
}

/// An agent of a session, as another session's sidebar lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub pane: PaneId,
    pub program: String,
    pub workspace: u8,
    /// Its window's name, else the name of its directory: what tells
    /// agents apart that are all called `claude`.
    pub dir: String,
    /// Its state's name (`AgentState::name`), empty without an agent. One
    /// waiting in the background is `working` with `background` set:
    /// versions before know no `background` and show it working.
    pub state: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// Seconds in this state.
    #[serde(default)]
    pub since: u64,
    /// Its model and context, e.g. `opus 5.5 · 300k`, if its transcript
    /// is known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub meta: String,
    /// For a waiting or finished agent, the bottom of its screen: its
    /// question, or what it said last (`agent::tail`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tail: String,
    /// What it says it does, from its terminal title (`Pane::title`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Where it sits in its window: what lets a phone draw the window's
    /// layout small. `None` from versions before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Area>,
    /// The notes on its notepad not handed to its agent yet (`Ctrl+B t`).
    /// 0 from versions before.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub notes: usize,
}

impl AgentInfo {
    /// Its state, `None` without an agent: `state` and `background`.
    pub fn agent_state(&self) -> Option<AgentState> {
        match AgentState::from_name(&self.state)? {
            AgentState::Working if self.background => Some(AgentState::Background),
            state => Some(state),
        }
    }

    /// `state` and `background` for `state`, see `state`.
    pub fn wire(state: Option<AgentState>) -> (String, bool) {
        match state {
            Some(AgentState::Background) => (AgentState::Working.name().to_owned(), true),
            state => (state.map_or_default(AgentState::name).to_owned(), false),
        }
    }
}

/// A session marked "later at the computer": when, and from where — a
/// paired device's name or a machine's. It stays until taken off; opening
/// the session does not take it off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Later {
    /// Seconds since 1970.
    pub at: u64,
    pub by: String,
}

/// The symbol of a session marked [`Later`], in every list.
pub const LATER_MARK: &str = "◷";

/// A pane's place in its window, in the cells of the screen the session
/// is drawn on: `x` and `y` from the window's top left, `w` and `h` wide
/// and high. Floating panes come after the tiled ones, over them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl SessionInfo {
    /// How long its agents have been quiet, in seconds: 0 while one works,
    /// waits for the user or for a job in the background, `None` without
    /// agents.
    pub fn quiet_for(&self) -> Option<u64> {
        if self
            .agent_panes
            .iter()
            .any(|a| a.state == "working" || a.state == "blocked")
        {
            return Some(0);
        }
        self.agent_panes.iter().map(|a| a.since).min()
    }

    /// The state the session shows, and how many agents there are: one
    /// waiting for you first, then one still working, then a finished one,
    /// see `SESSION_ORDER`. By its agents where it lists them: `agents`
    /// counts one waiting in the background as working, for versions before.
    pub fn urgent(&self) -> Option<(AgentState, usize)> {
        let total = self.agents.values().sum();
        self.dots().first().map(|&(state, _)| (state, total))
    }

    /// A dot per agent: its state and its window, in `SESSION_ORDER`, then
    /// by window. From a server too old to list its agents, the states only.
    pub fn dots(&self) -> Vec<(AgentState, Option<u8>)> {
        if self.agent_panes.is_empty() {
            return self
                .counts()
                .into_iter()
                .flat_map(|(state, n)| std::iter::repeat_n((state, None), n))
                .collect();
        }
        let mut dots: Vec<(AgentState, Option<u8>)> = self
            .agent_panes
            .iter()
            .filter_map(|a| Some((a.agent_state()?, Some(a.workspace))))
            .collect();
        sort_dots(&mut dots);
        dots
    }

    /// How many agents are in each state, in `SESSION_ORDER`, leaving out
    /// the states nobody is in.
    pub fn counts(&self) -> Vec<(AgentState, usize)> {
        SESSION_ORDER
            .into_iter()
            .filter_map(|state| {
                let n = *self.agents.get(state.name())?;
                (n > 0).then_some((state, n))
            })
            .collect()
    }
}

/// Agent dots in `SESSION_ORDER`, then by window.
pub fn sort_dots(dots: &mut [(AgentState, Option<u8>)]) {
    let rank = |state: &AgentState| SESSION_ORDER.iter().position(|s| s == state);
    dots.sort_by_key(|(state, window)| (rank(state), *window));
}

/// The order a session's agents count in: waiting for you, then still
/// working, in the foreground or for a job in the background, then
/// finished. A session in which one agent still works is not finished
/// because another is (it showed green while the other worked).
pub const SESSION_ORDER: [AgentState; 6] = [
    AgentState::Blocked,
    AgentState::Failed,
    AgentState::Working,
    AgentState::Background,
    AgentState::Done,
    AgentState::Idle,
];

/// This machine's name, as `hostname` prints it, or `$IMKR_HOSTNAME`,
/// which tests use to play several machines on one.
pub fn hostname() -> String {
    if let Ok(name) = std::env::var("IMKR_HOSTNAME")
        && !name.is_empty()
    {
        return name;
    }
    crate::platform::hostname().unwrap_or_else(|| "here".into())
}

/// This machine's name for the user and the other machines: `name` from
/// the settings, e.g. its ssh alias, else its hostname. Two machines can
/// share a hostname (`omarchy` on both), so it only names, `machine_id`
/// tells them apart.
pub fn machine_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        if std::env::var_os("IMKR_HOSTNAME").is_some() {
            return hostname();
        }
        crate::config::Config::load()
            .0
            .name
            .filter(|n| !n.is_empty())
            .unwrap_or_else(hostname)
    })
    .clone()
}

/// The binary to start for another imkr process: this one's path. Once an
/// install replaced the file, `/proc/self/exe` reads `… (deleted)`, a path
/// that names nothing — a long-running server then failed to start every
/// new session with "No such file or directory". The new binary lies where
/// the old one did.
pub fn own_exe() -> std::io::Result<PathBuf> {
    match OWN_EXE.get() {
        Some(exe) => Ok(exe.clone()),
        None => Ok(without_deleted(std::env::current_exe()?)),
    }
}

/// The `imkr` of a program that is not imkr itself.
static OWN_EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Names the `imkr` to start servers with. To be called before anything else
/// by a program built on imkr: its own binary is none. Only the first call
/// counts.
pub fn set_own_exe(imkr: PathBuf) {
    let _ = OWN_EXE.set(imkr);
}

/// `path` without the ` (deleted)` Linux adds to a link in `/proc` whose
/// target was removed or replaced.
pub fn without_deleted(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

/// What tells this machine apart from every other: `/etc/machine-id`, or
/// `$IMKR_HOSTNAME` where tests play several machines on one
/// (`$IMKR_MACHINE_ID` keeps it while a test renames the machine).
pub fn machine_id() -> String {
    if let Ok(id) = std::env::var("IMKR_MACHINE_ID")
        && !id.is_empty()
    {
        return id;
    }
    if let Ok(name) = std::env::var("IMKR_HOSTNAME")
        && !name.is_empty()
    {
        return name;
    }
    fs::read_to_string("/etc/machine-id")
        .map(|id| id.trim().to_owned())
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(hostname)
}

/// `host:session` for a session on another machine, as `ServerMsg::Switch`
/// carries it; a plain name is a session on the same machine. Either may
/// end in `#pane`, the pane to show there.
pub fn split_target(target: &str) -> (Option<&str>, &str) {
    let target = target.split_once('#').map_or(target, |(place, _)| place);
    match target.split_once(':') {
        Some((host, name)) => (Some(host), name),
        None => (None, target),
    }
}

/// The pane a switch target names after `#`, if any.
pub fn target_pane(target: &str) -> Option<PaneId> {
    target.split_once('#')?.1.parse().ok()
}

/// Whether a switch target ends in `#new`: a new window there.
pub fn target_wants_window(target: &str) -> bool {
    target
        .split_once('#')
        .is_some_and(|(_, what)| what == "new")
}

/// Commands for scripts and agents, sent by `imkr status`, `list`,
/// `send` and `new`.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Request {
    /// Set a pane's agent state, or clear it with `None`.
    Status {
        pane: PaneId,
        state: Option<AgentState>,
        /// The agent's own session id, to resume it after a restart.
        #[serde(default)]
        session: Option<String>,
        /// Its transcript, for the model and context shown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<PathBuf>,
        /// Why the agent failed, with `state` failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The hook event this came from, as the agent named it
        /// (`UserPromptSubmit`, `Stop`, …). `UserPromptSubmit` is the
        /// agent's own word that it took an input line — the only proof
        /// that what imkr typed there was really sent. `None` from
        /// an agent that does not say, and from an older imkr.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        event: Option<String>,
        /// The prompt the agent just took, as its `UserPromptSubmit` hook
        /// hands it over. The count alone is no proof that *this* message
        /// went off: any other prompt raises it too. Measured in Claude
        /// Code 2.1.238: after a restart it resumes with an
        /// `isMeta` "Continue from where you left off." and a synthetic
        /// 0-token answer, which raised the count over a message that had
        /// just been typed in and was thrown away with the old process.
        /// `None` from an agent that does not say, and from an older imkr.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// The agent whose hook this is (`imkr status --agent`, Claude Code
        /// when its hook names its event without one). An agent started by
        /// the pane's agent inherits `IMKR_PANE` and reports here too — a
        /// `codex exec` run by Claude Code (#1972): when this names another
        /// agent than the one in the pane, the server drops the report and
        /// hands it no mail. `None` from an agent that does not say (pi),
        /// and from an older imkr: taken as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        /// What the agent waits for the user to say, from the hook that
        /// tells of it. An older server drops it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asks: Option<Asks>,
        /// The turn a Codex hook is of (`turn_id`): with `prompt` it begins
        /// the pane's own, see `codex_turn`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<String>,
    },
    /// The conversation of the agent in a pane, or what changed of it since
    /// a cursor: answered with a `conversation::Shown`. An older server does
    /// not know it.
    Conversation {
        pane: PaneId,
        #[serde(default)]
        query: Query,
    },
    /// All panes.
    List,
    /// Type `text` into a pane, followed by Enter if `enter`.
    /// Named keys typed into a pane (`imkr send --key`), one of
    /// `keys::NAMED` each: for menus and dialogs, which text cannot
    /// answer. Refused, typing nothing, while the pane asks for rights
    /// (`agent::asks_for_rights`). An older server does not know it and
    /// answers with an error, so nothing is typed unchecked.
    Keys {
        pane: PaneId,
        keys: Vec<String>,
        /// Who types, as with `Send`: an attribution, not a proof.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        /// The user types (`imkr remote`, the app, `send --for-the-user`): also
        /// `keys::FOR_THE_USER`, and not refused at a rights question, which
        /// is theirs to answer. An older server ignores it and refuses
        /// those keys as unknown.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        for_the_user: bool,
        /// As with `Send`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_dialog: bool,
    },
    /// Turns the wheel `lines` notches over pane `pane` for its program,
    /// positive up to older lines, if it takes the mouse: how a phone
    /// scrolls a full screen agent. Replies `{"scrolled": bool}`; an older
    /// server refuses the unknown request.
    Scroll { pane: PaneId, lines: i32 },
    Send {
        pane: PaneId,
        text: String,
        enter: bool,
        /// Refuse, and type nothing, when something unsent already stands
        /// in the pane's input line: the Enter would send it
        /// along. `imkr send` asks for it unless told `--append`; the
        /// tmux shim, `imkr run` and the web page type keys as before. An
        /// older server ignores it and types — the reply then lacks
        /// `guarded`, and `imkr send` says so.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        guard: bool,
        /// Throw away what stands in the input line instead, typing
        /// nothing and sending nothing (`imkr send --clear`). `text` and
        /// `enter` are not used.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        clear: bool,
        /// Refuse, typing nothing, while the pane asks for rights (trust,
        /// owner, a permission, `agent::asks_for_rights`), also with
        /// `--append`: those are the user's to answer. `imkr send`
        /// asks for it always; the web page, where the user types, and
        /// the tmux shim do not.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_rights: bool,
        /// Refuse, typing nothing, while the pane's agent waits, as
        /// `conversation::Shown::state` tells it: who types from a
        /// conversation does not see the dialog that would take the keys.
        /// An older server ignores it and types.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_dialog: bool,
        /// Who types, as an address (`claude@laptop:imkr/2`) or a
        /// description, for the log `imkr mail` shows: `send`
        /// was the one way into a pane that left no trace.
        ///
        /// NOT A PROOF. The caller names itself and nothing here checks it:
        /// it is an attribution, not evidence, and whoever wants to lie
        /// can. It is good enough against mix-ups, the likely case; do not
        /// read the log as evidence against somebody who meant to deceive.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    /// A message for the agent in pane `to` (its number, name or program),
    /// typed in once it is idle, never into a question. `from` is the
    /// sender's address, for the answer.
    Message {
        to: String,
        text: String,
        from: String,
    },
    /// That the agent in pane `pane` sent `to` a message (`imkr msg`), for
    /// the orchestration view: who hands work to whom.
    Sent {
        pane: PaneId,
        to: String,
        text: String,
    },
    /// Hands the messages waiting for pane `pane` over to its agent's own
    /// hook, which puts them in front of it without anything being typed
    /// into its input line. They are gone from the mailbox after,
    /// so `deliver_mail` never types them in too, and the pane counts as
    /// one that fetches its mail itself from now on.
    TakeMail {
        pane: PaneId,
        /// Also the one line about bees that stopped and went to the
        /// board instead of the conversation (`App::pings`): asked for by
        /// `UserPromptSubmit`, where it rides along with the user's prompt.
        #[serde(default)]
        digest: bool,
        /// The agent whose hook asks, as with `Status`: another agent than
        /// the pane's gets nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// Tells the session of a message's **sender** that it has not arrived
    ///: `pane` is the sender's pane here, `to` the address it was
    /// sent to, `why` what is known. Not a message — a message would queue
    /// behind the very one it is about.
    Overdue {
        pane: PaneId,
        to: String,
        text: String,
        why: String,
    },
    /// The message log of this session (`Ctrl+B O`, `imkr mail`): what came
    /// and went, what waits and what reached its agent. Only one pane with
    /// `who` given, its number, name or program as `Message` takes it.
    Mail {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        who: Option<String>,
    },
    /// The text on a pane's screen, or its last `lines` lines including the
    /// history. With `styled` also how each line looks (`styles`, see
    /// `crate::styled`); an older server leaves that out. With `as_shown`
    /// the rows as the terminal shows them, wrapped ones not joined, and
    /// `cursor`, see `crate::styled::read`; an older server joins them and
    /// says no cursor.
    Read {
        pane: PaneId,
        lines: Option<usize>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        styled: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        as_shown: bool,
    },
    /// Name a pane or a workspace, or clear its name with `None`.
    Rename {
        target: RenameTarget,
        name: Option<String>,
    },
    /// Puts `text` on a pane's notepad (the focused one without `pane`),
    /// or with `None` only lists it.
    Note {
        pane: Option<PaneId>,
        text: Option<String>,
    },
    /// Rename the session.
    RenameSession { name: String },
    /// Session `from` of this machine is now called `to`: a session started
    /// for one of its panes follows (`App::follow_rename`). An older server
    /// does not know it and closes the connection.
    SessionRenamed { from: String, to: String },
    /// This session was started for the pane at `by` (`machine:session/pane`),
    /// as if `imkr new --by` had said so; empty: for nobody. For a session
    /// that hangs under the wrong one. An older server does not know it and
    /// closes the connection.
    SetParent { by: String },
    /// Show `text` as a notification, the way the settings say, titled
    /// `title` or else after `pane`.
    Notify {
        text: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Show `text` in the control bar, e.g. why a switch failed.
    Flash { text: String },
    /// An image from the clipboard of the client's machine, base64, to
    /// paste into the focused pane as a file on this one.
    PasteImage { data: String, ending: String },
    /// Read the plugin files again, after `imkr plugin add` and the like.
    ReloadPlugins,
    /// Read the config and plugins again, after `imkr settings sync`.
    ReloadConfig,
    /// Use account `name` of agent `tool` (see `account`): for the shells
    /// this session starts from now on, or, with `pane`, for the agent in
    /// that pane right away, picking its conversation up again there.
    UseAccount {
        tool: String,
        name: String,
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Final switch request; public 91fd2ca rejects this unknown variant entirely.
    SwitchAccount {
        tool: String,
        name: String,
        pane: PaneId,
        brief: Option<PathBuf>,
        dir: Option<PathBuf>,
        source_session: Option<String>,
    },
    /// Marks this session as a keeper's, or takes the mark off. With
    /// `spawned` the mark comes from a bee this session started
    /// (`imkr spawn`): it is set unless someone took it off by hand or the
    /// session was started for another (a bee, `by`), and `mark` is not
    /// read. An older server ignores the field and marks.
    Keeper {
        mark: bool,
        #[serde(default)]
        spawned: bool,
    },
    /// Marks this session "later at the computer" (`set`), from `by` (this
    /// machine without it), or takes the mark off. An older server refuses
    /// it as unknown, which is the honest answer.
    Later {
        set: bool,
        #[serde(default)]
        by: Option<String>,
    },
    /// A pane's notepad (the focused pane's without `pane`), after `edit`.
    /// `imkr note` stays `Note`: an older server took unknown fields of it
    /// as nothing and would have answered an edit with the bare list.
    Notepad {
        pane: Option<PaneId>,
        #[serde(default)]
        edit: Option<NoteEdit>,
    },
    /// Send the active client to `target` (`host:session`), e.g. once a
    /// session started from a template on another machine runs.
    Go { target: String },
    /// Show pane `pane` and focus it, e.g. after switching to its session.
    Reveal { pane: PaneId },
    /// That pane `pane` has been seen elsewhere, so its ✦ can go: somebody
    /// ticked its line off in AI Brain's inbox.
    Seen { pane: PaneId },
    /// Open a new window and ask for its name, as `Ctrl+B n` does, e.g.
    /// after switching to the session it is for.
    NewWindow,
    /// The other machines this server knows, with their sessions, as
    /// `Vec<HostInfo>`.
    Places,
    /// Open the session list, e.g. when `imkr` starts and the settings of
    /// the machine it runs on say so.
    OpenSessions,
    /// Where the user sits who is attached to this session: `machine`,
    /// `via` (the name that machine reaches this one by, if it is another)
    /// and `here`. An error while nobody is attached.
    Operator,
    /// The session's layout as `persist` saves it, for save files.
    Snapshot,
    /// Replace the server with the binary at `exe`, keeping the session,
    /// see `upgrade`.
    Upgrade { exe: PathBuf },
    /// Show or hide the popup `name`, starting `command` (the shell if
    /// empty) in it the first time, titled `title`.
    Popup {
        name: String,
        title: Option<String>,
        command: Vec<String>,
        cwd: Option<PathBuf>,
    },
    /// Move a workspace, the active one without a number, with its running
    /// panes to session `to`, started if needed.
    MoveWindow { workspace: Option<u8>, to: String },
    /// A new window named `name` in git worktree `name` of the repository
    /// `cwd` is in, running `command` (the shell if empty). `fresh`: the
    /// session was started for it, it takes the empty first shell's place.
    Worktree {
        name: String,
        command: Vec<String>,
        cwd: Option<PathBuf>,
        #[serde(default)]
        fresh: bool,
        /// Who asked for the session, as for `New`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// Where a new branch starts (a commit or ref); without it the
        /// main checkout's branch as its upstream has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    /// Gives the active window the layout `name` (a preset or a saved
    /// one), or saves its layout as `name` with `save`.
    Layout { name: String, save: bool },
    /// What the shell in pane `pane` told of its commands (OSC 133): how
    /// many finished, whether one runs, the last one's output and exit.
    LastCommand { pane: PaneId },
    /// Why pane `pane` counts as the agent it is, in its state, or as none.
    Explain { pane: PaneId },
    /// Close pane `pane`, ending its program, as `Ctrl+B x` does. Not the
    /// last one: that would end the session.
    Kill { pane: PaneId },
    /// Close window `workspace` with every pane in it, ending their
    /// programs. Not the last one: that would end the session. An older
    /// server does not know it and closes the connection.
    CloseWindow { workspace: u8 },
    /// A shell in a new pane, in the directory of pane `pane`: beside or
    /// below it, or in a window of its own (`SplitHow`). An older server
    /// does not know it and closes the connection, rather than split
    /// another pane than the one asked for.
    Split { pane: PaneId, how: SplitHow },
    /// Start `command` (the shell if empty) in a new pane.
    New {
        command: Vec<String>,
        float: bool,
        workspace: Option<u8>,
        cwd: Option<PathBuf>,
        /// `imkr new --start` started this server for this very command:
        /// with window 0 it takes the place of the empty first shell
        /// instead of opening a second window beside it. Older
        /// servers do not know the field and behave as before.
        #[serde(default)]
        fresh: bool,
        /// Who asked for this session, as an address: `imkr new --by
        /// laptop:imker/0`, or the pane the command was typed in when
        /// `--start` started the server right here. `None`
        /// leaves the session's own mark alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// The share of the space the pane it splits keeps, so the new one
        /// can be a narrow side pane (`imkr keeper`'s message pane).
        /// `None` halves it, as a split does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ratio: Option<f32>,
        /// The new pane goes on top of the one it splits instead of beside
        /// it, `ratio` being its own share then: the question board above
        /// the keeper's message pane. Older servers do not know
        /// it and put it beside.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        above: bool,
        /// The new pane goes under the one it splits instead of beside it,
        /// that one keeping `ratio`: the answers under the question board.
        /// Older servers do not know it and put it beside.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        below: bool,
    },
    /// Shows pane `pane` on this connection from now on: after the reply,
    /// its history and screen and then its output come as
    /// `ServerMsg::Output`, `ServerMsg::Exited` when it ends. The reply's
    /// `screen` says how many bytes history and screen are, in one message
    /// or several (older servers: one, and no `screen`). Input goes
    /// back as `ClientMsg::Input`, the size as a resize event.
    /// With `watch` the pane keeps its size and answers its program
    /// itself: it is still shown here (the web view); the connection is
    /// cut off when its size changes, to connect again for a fresh screen.
    Tap {
        pane: PaneId,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        watch: bool,
        /// Rows and columns to give the pane first, so its screen comes
        /// at the size it is shown at (not when watching).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<(u16, u16)>,
    },
    /// Shows pane `pane` on `holder`'s screen (a paired phone) at `size`,
    /// rows and columns, for `app::FIT_LEASE`; asked again to keep it.
    /// `None` ends it. See `Pane::hold`.
    Fit {
        pane: PaneId,
        holder: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<(u16, u16)>,
    },
    /// An agent asks to see or drive this machine's screen, with
    /// `computer_use = "ask"`: the session puts the question in
    /// front of whoever is attached here, and its answer goes into
    /// `screen::Grant`, which the asking command reads. `what` is `see`
    /// or `drive`.
    ScreenAsk { who: String, what: String },
    /// Notes a message for pane `to` that was not taken, and why: another
    /// machine held it in the name of a user it does not speak for. A
    /// request of its own, as an older server would deliver a `Message`
    /// whatever else it carried.
    NotTaken {
        to: String,
        text: String,
        from: String,
        why: String,
    },
    /// Which panes here are in a turn of one of `sessions` (none given: of
    /// one of `terminals`), in `turn` if given: `own`. With `prompt`, which that turn begins
    /// with, also which panes of `terminals` sent it: `sent`. Asked for a
    /// hook or a command that runs in the server all Codex share, see
    /// `codex_turn`.
    CodexTurn {
        sessions: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        terminals: Vec<CodexTerminal>,
    },
    /// An agent's hook asks for the user's leave (`PermissionRequest`) and
    /// waits on this connection for `{"allow": bool}`. `{"allow": null}`:
    /// nobody answers here, the agent's own dialog goes on. So does an older
    /// server, by hanging up.
    AskLeave {
        pane: PaneId,
        /// As in `Status`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        asks: crate::conversation::Asks,
        /// When its command would be ended, in milliseconds: the one thing it
        /// is given that `asks` does not tell.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
        /// The kind of subagent that asks, `None` for the agent itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<String>,
    },
}

/// A Codex on a terminal, for `Request::CodexTurn`.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodexTerminal {
    /// Its process group.
    pub group: u32,
    /// Whether the prompt asked for is on its command line.
    pub given: bool,
}

/// Where `Request::Split` puts the new pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitHow {
    Beside,
    Below,
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenameTarget {
    Pane(PaneId),
    Workspace(u8),
}

/// The answer to a request: JSON on success, a message on failure.
pub type Reply = std::result::Result<serde_json::Value, String>;

/// Server to client.
#[derive(Debug, PartialEq)]
pub enum ServerMsg {
    /// Bytes to write to the client's terminal as they are.
    Output(Vec<u8>),
    /// The client was detached, the server keeps running.
    Detached,
    /// The server is shutting down.
    Exited,
    /// The answer to a `ClientMsg::Request`.
    Reply(Reply),
    /// Leave this server and attach to the session with this name instead,
    /// starting it if needed.
    Switch(String),
    /// Open this URL on the client's machine, e.g. after a `Ctrl`+click on
    /// a link. Only to clients with `Caps::open`.
    Open(String),
    /// To be answered with `ClientMsg::Marked` once all before it is written
    /// to the terminal: how the server learns what a slow line still holds.
    /// Only to clients with `Caps::marks`.
    Mark(u32),
}

impl ClientMsg {
    pub fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        match self {
            ClientMsg::Event(event) => write_frame(w, 1, &serde_json::to_vec(event)?),
            ClientMsg::KillServer => write_frame(w, 2, &[]),
            // The flag rides in the payload, which servers from before it
            // ignore.
            ClientMsg::Attach { alone } => write_frame(w, 3, if *alone { &[1] } else { &[] }),
            ClientMsg::Request(request) => write_frame(w, 4, &serde_json::to_vec(request)?),
            ClientMsg::Caps(caps) => write_frame(w, 6, &serde_json::to_vec(caps)?),
            ClientMsg::Move(json) => write_frame(w, 7, json),
            ClientMsg::Input(bytes) => write_frame(w, 8, bytes),
            ClientMsg::Marked(mark) => write_frame(w, 9, &mark.to_be_bytes()),
        }
    }

    /// Reads the next message, `None` at the end of the stream.
    pub fn read_from(r: &mut impl Read) -> io::Result<Option<Self>> {
        let Some((tag, payload)) = read_frame(r)? else {
            return Ok(None);
        };
        match tag {
            1 => Ok(Some(ClientMsg::Event(serde_json::from_slice(&payload)?))),
            2 => Ok(Some(ClientMsg::KillServer)),
            3 => Ok(Some(ClientMsg::Attach {
                alone: payload.first() == Some(&1),
            })),
            4 => Ok(Some(ClientMsg::Request(serde_json::from_slice(&payload)?))),
            6 => Ok(Some(ClientMsg::Caps(serde_json::from_slice(&payload)?))),
            7 => Ok(Some(ClientMsg::Move(payload))),
            8 => Ok(Some(ClientMsg::Input(payload))),
            9 => Ok(Some(ClientMsg::Marked(mark(&payload)?))),
            _ => Err(invalid(format!("unknown client message {tag}"))),
        }
    }
}

impl ServerMsg {
    pub fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        match self {
            ServerMsg::Output(bytes) => write_frame(w, 1, bytes),
            ServerMsg::Detached => write_frame(w, 2, &[]),
            ServerMsg::Exited => write_frame(w, 3, &[]),
            ServerMsg::Reply(reply) => write_frame(w, 4, &serde_json::to_vec(reply)?),
            ServerMsg::Switch(name) => write_frame(w, 5, name.as_bytes()),
            ServerMsg::Open(url) => write_frame(w, 6, url.as_bytes()),
            ServerMsg::Mark(mark) => write_frame(w, 7, &mark.to_be_bytes()),
        }
    }

    /// Reads the next message, `None` at the end of the stream.
    pub fn read_from(r: &mut impl Read) -> io::Result<Option<Self>> {
        let Some((tag, payload)) = read_frame(r)? else {
            return Ok(None);
        };
        match tag {
            1 => Ok(Some(ServerMsg::Output(payload))),
            2 => Ok(Some(ServerMsg::Detached)),
            3 => Ok(Some(ServerMsg::Exited)),
            4 => Ok(Some(ServerMsg::Reply(serde_json::from_slice(&payload)?))),
            5 => Ok(Some(ServerMsg::Switch(
                String::from_utf8(payload).map_err(|e| invalid(e.to_string()))?,
            ))),
            6 => Ok(Some(ServerMsg::Open(
                String::from_utf8(payload).map_err(|e| invalid(e.to_string()))?,
            ))),
            7 => Ok(Some(ServerMsg::Mark(mark(&payload)?))),
            _ => Err(invalid(format!("unknown server message {tag}"))),
        }
    }
}

/// The number of a `Mark` or `Marked`.
fn mark(payload: &[u8]) -> io::Result<u32> {
    let bytes = payload
        .try_into()
        .map_err(|_| invalid(format!("a mark of {} bytes", payload.len())))?;
    Ok(u32::from_be_bytes(bytes))
}

fn write_frame(w: &mut impl Write, tag: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| invalid("frame too large".into()))?;
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(tag);
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    w.write_all(&frame)?;
    w.flush()
}

fn read_frame(r: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0u8; 5];
    match r.read_exact(&mut header) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > MAX_FRAME {
        return Err(invalid(format!("frame of {len} bytes is too large")));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    Ok(Some((header[0], payload)))
}

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// The session this process belongs to: `$IMKR_SESSION`, set by
/// `imkr -s NAME`, or `default`.
/// `IMKR_SOCKET` when it names a socket of its own outside the runtime
/// directory: a test world, with its state and saves next to it. Inside an
/// imkr pane it names the pane's own session in the runtime directory, and
/// that one keeps its files where every session does.
pub fn test_socket() -> Option<PathBuf> {
    std::env::var_os("IMKR_SOCKET")
        .map(PathBuf::from)
        .filter(|path| path.parent() != runtime_dir().ok().as_deref())
}

/// The pane this command was typed in, as an address
/// (`machine:session/pane`), or `None` outside an imkr pane.
///
/// Remembered once, in `main`, **before `-s NAME` overwrites
/// `IMKR_SESSION`**: `imkr -s other new --start` would otherwise read the
/// session it is about to start as the one that asked for it.
static CALLER: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Remembers it. Called once in `main`, before `-s` is taken out.
pub fn remember_caller() {
    let caller = std::env::var("IMKR_PANE")
        .ok()
        .filter(|pane| pane.parse::<PaneId>().is_ok())
        .map(|pane| format!("{}:{}/{pane}", machine_name(), session_name()));
    let _ = CALLER.set(caller);
    let pane = std::env::var("IMKR_PANE")
        .ok()
        .filter(|pane| pane.parse::<PaneId>().is_ok());
    let own = pane
        .and(std::env::var_os("IMKR_SOCKET"))
        .filter(|socket| !socket.is_empty())
        .map(PathBuf::from);
    let _ = OWN_SERVER.set(own);
}

pub fn caller() -> Option<String> {
    CALLER.get().cloned().flatten()
}

/// The socket of the server whose pane this command was typed in, or
/// `None` outside an imkr pane. Remembered with `remember_caller`, before
/// `-s NAME` takes `IMKR_SOCKET` away.
static OWN_SERVER: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// The server this process runs in a pane of: see `OWN_SERVER`.
pub fn own_server() -> Option<PathBuf> {
    OWN_SERVER.get().cloned().flatten()
}

pub fn session_name() -> String {
    if let Some(name) = RENAMED.lock_ok().clone() {
        return name;
    }
    std::env::var("IMKR_SESSION")
        .ok()
        .filter(|name| valid_session_name(name))
        .unwrap_or_else(|| DEFAULT_SESSION.to_owned())
}

pub const DEFAULT_SESSION: &str = "default";

/// The session's name after the server was renamed, which the environment
/// it started with does not know.
static RENAMED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Renames this process's session, see `App::rename_session`.
pub fn set_session_name(name: &str) {
    *RENAMED.lock_ok() = Some(name.to_owned());
}

/// What session `name` of this machine is called now. Renamed, a session
/// leaves its old socket behind as a link to the new one
/// (`App::rename_session`), renamed again a chain of them; they live as
/// long as its server. A pane keeps the `IMKR_SESSION` it started with, so
/// a name from there may be an old one. `name` itself if it is no old name.
pub fn current_session_name(name: &str) -> String {
    match runtime_dir() {
        Ok(dir) => current_name_in(&dir, name),
        Err(_) => name.to_owned(),
    }
}

/// `current_session_name` with the sockets in `dir`.
fn current_name_in(dir: &std::path::Path, name: &str) -> String {
    let mut current = name.to_owned();
    // A circle of links ends here rather than never.
    for _ in 0..32 {
        let Ok(target) = fs::read_link(dir.join(format!("{current}.sock"))) else {
            break;
        };
        // Only a link to another session's socket beside it is an old name;
        // one to a socket that is gone is left over from a crash.
        let next = target
            .parent()
            .filter(|parent| parent.as_os_str().is_empty() || *parent == dir)
            .and(target.file_name())
            .and_then(|file| file.to_str())
            .and_then(|file| file.strip_suffix(".sock"))
            .filter(|next| valid_session_name(next))
            .filter(|next| fs::symlink_metadata(dir.join(format!("{next}.sock"))).is_ok());
        match next {
            Some(next) => next.clone_into(&mut current),
            None => break,
        }
    }
    current
}

/// The address `machine:session/pane` with the session's current name
/// (`current_session_name`) when it is one of this machine. Others, and
/// anything that is no such address, stay as they are.
pub fn current_address(address: &str) -> String {
    let current = |session: &str| current_session_name(session);
    address_with(address, &machine_name(), current)
}

/// The address `machine:session/pane` with session `from` of this machine
/// called `to`. Others, and anything that is no such address, stay as
/// they are.
pub fn address_renamed(address: &str, from: &str, to: &str) -> String {
    let renamed = |session: &str| if session == from { to } else { session }.to_owned();
    address_with(address, &machine_name(), renamed)
}

fn address_with(address: &str, here: &str, current: impl Fn(&str) -> String) -> String {
    let Some((machine, rest)) = address.split_once(':') else {
        return address.to_owned();
    };
    let Some((session, pane)) = rest.split_once('/') else {
        return address.to_owned();
    };
    if machine != here || !valid_session_name(session) {
        return address.to_owned();
    }
    format!("{machine}:{}/{pane}", current(session))
}

/// Takes the session this process belongs to under its current name when
/// `IMKR_SESSION` holds an old one, see `current_session_name`: whatever
/// this process names after its session (`caller`, its address in
/// messages) then names the session as it is called.
///
/// # Safety
///
/// Changes the environment: no other thread may run yet.
pub unsafe fn follow_renamed_session() {
    let Some(name) = std::env::var("IMKR_SESSION")
        .ok()
        .filter(|name| valid_session_name(name))
    else {
        return;
    };
    let current = current_session_name(&name);
    if current != name {
        // SAFETY: the caller promises that no other thread runs.
        unsafe { std::env::set_var("IMKR_SESSION", current) };
    }
}

/// Session names become file names: letters, digits, `-` and `_`.
pub fn valid_session_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Whether `host` may name a machine, typed here or said by another one. It
/// ends up among ssh's arguments and as a line in the list of hosts, so it
/// starts with no `-` and has no control characters (#2058).
pub fn valid_host_name(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && !host.starts_with('-')
        && !host.chars().any(char::is_control)
}

/// Where the sockets live: `$XDG_RUNTIME_DIR/imkr`, falling back to
/// `/tmp/imkr-<uid>`. Created readable only by the current user.
pub fn runtime_dir() -> Result<PathBuf> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(runtime) => PathBuf::from(runtime).join("imkr"),
        None => PathBuf::from(format!("/tmp/imkr-{}", unsafe_getuid())),
    };
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("failed to create {}", dir.display()))?;
    check_own_dir(&dir, unsafe_getuid())?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

fn unsafe_getuid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Whether the file `meta` tells of belongs to this user.
pub fn is_own(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.uid() == unsafe_getuid()
}

/// The sockets' directory has to be a real directory of this user. In `/tmp`
/// anyone can create `/tmp/imkr-<uid>` first — as a link to a directory of
/// theirs, where they could read and replace the sockets — and
/// `set_permissions` follows the link. Asked of the entry itself, as tmux
/// does.
fn check_own_dir(dir: &std::path::Path, uid: u32) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() {
        bail!(
            "{} is not a directory (a link?); refusing to put sockets there",
            dir.display()
        );
    }
    if meta.uid() != uid {
        bail!(
            "{} belongs to user {}, not to you ({uid}); refusing to put sockets there",
            dir.display(),
            meta.uid()
        );
    }
    Ok(())
}

/// The longest socket path, in bytes: `sun_path` holds 108 on Linux and
/// 104 on macOS, the closing null byte included.
#[cfg(target_os = "macos")]
pub const MAX_SOCKET_PATH: usize = 103;
#[cfg(not(target_os = "macos"))]
pub const MAX_SOCKET_PATH: usize = 107;

/// `path` if a socket can live there, else an error that says why and how
/// to get round it, instead of the system's "shorter than `SUN_LEN`".
pub fn fits_socket(path: PathBuf) -> Result<PathBuf> {
    let len = path.as_os_str().len();
    if len > MAX_SOCKET_PATH {
        bail!(
            "socket path is {len} bytes, the limit is {MAX_SOCKET_PATH}: {}\n\
             set IMKR_SOCKET (or XDG_RUNTIME_DIR) to something shorter, e.g. /tmp/imkr.sock",
            path.display()
        );
    }
    Ok(path)
}

/// The socket of session `name`. Names come from other machines too: with a
/// `../` in it, one would lead out of the runtime directory (#2078).
pub fn session_socket(name: &str) -> Result<PathBuf> {
    if !valid_session_name(name) {
        bail!("{name:?} is no session name: letters, digits, - and _ only");
    }
    fits_socket(runtime_dir()?.join(format!("{name}.sock")))
}

/// The server socket: `$IMKR_SOCKET` if set, otherwise the socket of this
/// process's session in the runtime directory.
pub fn socket_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("IMKR_SOCKET") {
        return fits_socket(PathBuf::from(path));
    }
    session_socket(&session_name())
}

/// The sessions with a server running, by name, sorted.
pub fn sessions() -> Vec<String> {
    let Ok(dir) = runtime_dir() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        // Links are old names of renamed sessions.
        .filter(|entry| entry.file_type().is_ok_and(|t| !t.is_symlink()))
        .filter_map(|entry| {
            let path = entry.path();
            let name = path
                .file_name()?
                .to_str()?
                .strip_suffix(".sock")?
                .to_owned();
            // A socket without a server behind it is left over from a crash.
            std::os::unix::net::UnixStream::connect(&path).ok()?;
            Some(name)
        })
        .collect();
    names.sort();
    names
}

/// A message waiting for a pane (`imkr msg`): `App::deliver_mail` types it
/// in, or the agent's own hook fetches it (`Request::TakeMail`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mail {
    /// The `MailNote` it arrived as, so that holding it back and handing it
    /// over can be told about this very message.
    #[serde(default)]
    pub seq: u64,
    /// The pane it is for.
    pub pane: PaneId,
    /// The sender's address, as `imkr msg` takes it.
    #[serde(default)]
    pub from: String,
    /// The message with its header, as the agent gets it.
    pub text: String,
    /// When it arrived, seconds since 1970.
    #[serde(default)]
    pub at: u64,
}

/// A change to a pane's notepad. `Send` and `Remove` name the note by its
/// place and its text: when the pad changed in between, the text no longer
/// matches and nothing happens to another note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum NoteEdit {
    Add {
        text: String,
    },
    /// Hands the note to the pane's agent the way the mailbox does: typed
    /// in once it is idle, never into a question. It stays, struck through.
    Send {
        index: usize,
        text: String,
    },
    Remove {
        index: usize,
        text: String,
    },
}

/// What a `MailNote` tells about a message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailWhat {
    /// It came or went (`sent` says which): what the orchestration view
    /// shows, and all an older imkr ever wrote.
    #[default]
    Message,
    /// It waits, nothing was typed in: the user is writing in that pane, or
    /// its agent is busy.
    Held,
    /// It was typed into the pane.
    Typed,
    /// The agent's own hook fetched it, so nothing was typed.
    Taken,
    /// The agent itself said it took what was typed in, and the prompt it
    /// took carried the message: the only proof a typed message arrived
    ///.
    Confirmed,
    /// It has waited longer than `MAIL_OVERDUE` without arriving. Said out
    /// loud rather than typed in after all: typing is what lost a message
    /// in the first place.
    Overdue,
    /// It was handed to an agent that was then ended on purpose before it
    /// had shown it acted on it, so it goes again. Said out loud
    /// rather than quietly re-delivered: otherwise a keeper sees the same
    /// message twice at a bee and cannot tell whether they sent it twice.
    Again,
    /// Typed into the pane with `imkr send` (or the tmux shim, the web
    /// page), not a message: `peer` says who, `text` what.
    Send,
    /// An `imkr send` refused because something unsent stood in the
    /// input line: `why` is what stood there, `text` what was not typed.
    Refused,
    /// The input line was emptied with `imkr send --clear`, nothing sent:
    /// `why` is what stood there.
    Cleared,
    /// A bee said it stopped (`tell_keeper`): done, or waiting for its
    /// background jobs. Noted for the message pane, not put into the
    /// keeper's conversation — there the pings buried the questions the
    /// user still had to answer.
    Status,
    /// What the user said, in imkr, to a command an agent asked leave for:
    /// `why` is whether that was sent or taken, `peer` where they sat,
    /// `text` the command.
    Leave,
}

/// A bee's stop that went to its keeper's board instead of into its
/// conversation (`MailWhat::Status`), until the keeper is told of it in one
/// line with the others (`App::digest_pings`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ping {
    /// The keeper's pane here.
    pub pane: PaneId,
    /// The bee's address, as it signed.
    pub from: String,
    /// The bee's session, which is what the keeper calls it.
    pub bee: String,
    /// `done`. A server before #1865 kept `waiting` here as well.
    pub word: String,
    /// Seconds since 1970.
    pub at: u64,
}

/// A message an agent here sent or got (`imkr msg`), kept for the
/// orchestration view (`Ctrl+B O`) and the message pane (`imkr mail`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MailNote {
    /// Seconds since 1970.
    pub at: u64,
    /// Counts up per session, so that `imkr mail --follow` can tell what it
    /// has not shown yet. 0 in notes an older imkr wrote.
    #[serde(default)]
    pub seq: u64,
    /// The pane here that sent or got it.
    pub pane: PaneId,
    /// The other side's address, as `imkr msg` takes it; empty for what
    /// became of a message (held, typed, taken).
    pub peer: String,
    /// Sent by the pane here, else got.
    pub sent: bool,
    /// Its start, on one line.
    pub text: String,
    /// What this note tells: a message, or what became of it.
    #[serde(default)]
    pub what: MailWhat,
    /// The note of the message this one is about, with `what` not a
    /// message: held, typed in, taken by its hook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<u64>,
    /// Why it waits, with `what` held: `you are typing`, `working`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// With `what` taken or confirmed: how many turns its agent had ended
    /// by then (`Pane::turns`). The turn that worked on the message is over
    /// once it has ended more. `None` for an agent that does not say when
    /// its turns end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turns: Option<u64>,
}

#[cfg(test)]
mod tests {
    /// A directory of its own for sockets and links, gone after the test.
    struct Sockets(PathBuf);

    impl Sockets {
        fn new(name: &str) -> Sockets {
            let dir =
                std::env::temp_dir().join(format!("imkr-names-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Sockets(dir)
        }

        fn socket(&self, name: &str) -> PathBuf {
            self.0.join(format!("{name}.sock"))
        }

        /// Renames session `from` to `to` as `App::rename_session` does.
        fn rename(&self, from: &str, to: &str) {
            fs::rename(self.socket(from), self.socket(to)).unwrap();
            std::os::unix::fs::symlink(self.socket(to), self.socket(from)).unwrap();
        }
    }

    impl Drop for Sockets {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Renamed twice, rusty-claw → rusty-nanoclaw → nanobee: the first
    /// name and the second lead to the session as it is called now.
    #[test]
    fn an_old_session_name_leads_to_the_current_one_through_every_rename() {
        let sockets = Sockets::new("chain");
        fs::write(sockets.socket("rusty-claw"), "").unwrap();
        sockets.rename("rusty-claw", "rusty-nanoclaw");
        sockets.rename("rusty-nanoclaw", "nanobee");
        assert_eq!(current_name_in(&sockets.0, "rusty-claw"), "nanobee");
        assert_eq!(current_name_in(&sockets.0, "rusty-nanoclaw"), "nanobee");
        assert_eq!(current_name_in(&sockets.0, "nanobee"), "nanobee");
        assert_eq!(current_name_in(&sockets.0, "other"), "other");
    }

    /// Only a link to a socket beside it that is there is an old name; a
    /// circle of links ends.
    #[test]
    fn a_link_elsewhere_to_nothing_or_in_a_circle_is_no_old_name() {
        let sockets = Sockets::new("odd");
        std::os::unix::fs::symlink("/elsewhere/nanobee.sock", sockets.socket("away")).unwrap();
        std::os::unix::fs::symlink(sockets.0.join("notes.txt"), sockets.socket("notes")).unwrap();
        std::os::unix::fs::symlink(sockets.socket("b"), sockets.socket("a")).unwrap();
        std::os::unix::fs::symlink(sockets.socket("a"), sockets.socket("b")).unwrap();
        assert_eq!(current_name_in(&sockets.0, "away"), "away");
        assert_eq!(current_name_in(&sockets.0, "notes"), "notes");
        std::os::unix::fs::symlink(sockets.socket("gone"), sockets.socket("crashed")).unwrap();
        assert_eq!(current_name_in(&sockets.0, "crashed"), "crashed");
        let circled = current_name_in(&sockets.0, "a");
        assert!(circled == "a" || circled == "b", "{circled}");
    }

    /// An address follows a rename of a session of this machine only.
    #[test]
    fn an_address_follows_a_rename_of_this_machine_only() {
        let renamed = |session: &str| {
            if session == "rusty-claw" {
                "nanobee"
            } else {
                session
            }
            .to_owned()
        };
        let with = |address: &str| address_with(address, "codingmachine", renamed);
        assert_eq!(
            with("codingmachine:rusty-claw/0"),
            "codingmachine:nanobee/0"
        );
        assert_eq!(with("laptop:rusty-claw/0"), "laptop:rusty-claw/0");
        assert_eq!(with("codingmachine:imkr/3"), "codingmachine:imkr/3");
        assert_eq!(with("rusty-claw/0"), "rusty-claw/0");
        assert_eq!(with("pixel"), "pixel");
    }

    /// A machine that does not answer is listed, with why, and read
    /// back as the error the lists keep; one with no sessions is no problem.
    #[test]
    fn a_machine_that_does_not_answer_says_why() {
        use super::{HostInfo, SessionInfo};
        let off = HostInfo::answered(
            "laptop".into(),
            Err("ssh: connect to host: timed out".into()),
        );
        assert_eq!(off.problem.as_deref(), Some("offline"));
        let json = serde_json::to_value(&off).unwrap();
        assert_eq!(json["problem"], "offline");
        let back: HostInfo = serde_json::from_value(json).unwrap();
        assert_eq!(back.answer(), Err("offline".to_owned()));
        // The words survive being worded again, as the sidebar does.
        let old = HostInfo::answered("old".into(), Err("imkr: command not found".into()));
        let old_words = old.problem.clone().unwrap();
        assert_eq!(super::short_problem(&old_words), old_words);

        let empty = HostInfo::answered("desktop".into(), Err("no sessions running".into()));
        assert_eq!(empty.problem, None);
        assert_eq!(empty.answer(), Ok(Vec::new()));
        let on = HostInfo::answered(
            "kiserver".into(),
            Ok(vec![SessionInfo {
                name: "main".into(),
                ..Default::default()
            }]),
        );
        let json = serde_json::to_value(&on).unwrap();
        assert!(json.get("problem").is_none(), "{json}");
        // From a version before: no problem field, sessions as they are.
        let before: HostInfo =
            serde_json::from_str(r#"{"host":"kiserver","sessions":[]}"#).unwrap();
        assert_eq!(before.answer(), Ok(Vec::new()));
    }

    #[test]
    fn a_frame_larger_than_the_limit_is_refused_before_it_is_read() {
        let mut header = vec![1u8];
        header.extend_from_slice(&u32::try_from(MAX_FRAME + 1).unwrap().to_be_bytes());
        let err = read_frame(&mut header.as_slice()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_socket_directory_must_be_a_real_own_directory() {
        let base = crate::testdir::root().join(format!("imkr-own-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("real")).unwrap();
        std::os::unix::fs::symlink(base.join("real"), base.join("link")).unwrap();
        let uid = unsafe_getuid();
        assert!(check_own_dir(&base.join("real"), uid).is_ok());
        assert!(check_own_dir(&base.join("link"), uid).is_err());
        assert!(check_own_dir(&base.join("real"), uid + 1).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    /// A pane's place in its window goes to the phone with the pane, and a
    /// list from a version before, without it, still reads.
    #[test]
    fn a_panes_place_travels_with_it_and_is_optional() {
        let pane = AgentInfo {
            pane: 4,
            program: "claude".into(),
            workspace: 2,
            rect: Some(Area {
                x: 40,
                y: 0,
                w: 39,
                h: 24,
            }),
            ..AgentInfo::default()
        };
        let json = serde_json::to_value(&pane).unwrap();
        assert_eq!(
            json["rect"],
            serde_json::json!({ "x": 40, "y": 0, "w": 39, "h": 24 })
        );
        assert_eq!(serde_json::from_value::<AgentInfo>(json).unwrap(), pane);
        let before: AgentInfo = serde_json::from_value(serde_json::json!({
            "pane": 4, "program": "sh", "workspace": 1, "dir": "", "state": ""
        }))
        .unwrap();
        assert_eq!(before.rect, None);
        assert!(serde_json::to_value(&before).unwrap().get("rect").is_none());
    }

    /// Bug #1804: an agent waiting in the background travels as working
    /// with a flag. A version before reads it working, not as no agent; a
    /// version now reads it waiting in the background, and a session with
    /// only such an agent shows that, not working.
    #[test]
    fn waiting_in_the_background_reads_as_working_before() {
        let (state, background) = AgentInfo::wire(Some(AgentState::Background));
        let pane = AgentInfo {
            pane: 1,
            program: "claude".into(),
            workspace: 1,
            state,
            background,
            ..AgentInfo::default()
        };
        let json = serde_json::to_value(&pane).unwrap();
        assert_eq!(json["state"], "working");
        assert_eq!(json["background"], true);
        assert_eq!(
            AgentState::from_name(json["state"].as_str().unwrap()),
            Some(AgentState::Working),
            "what a version before reads"
        );
        let read: AgentInfo = serde_json::from_value(json).unwrap();
        assert_eq!(read.agent_state(), Some(AgentState::Background));
        for state in [
            AgentState::Working,
            AgentState::Blocked,
            AgentState::Idle,
            AgentState::Done,
            AgentState::Failed,
        ] {
            let (name, background) = AgentInfo::wire(Some(state));
            assert_eq!((name.as_str(), background), (state.name(), false));
            let json = serde_json::to_value(AgentInfo {
                state: name,
                ..AgentInfo::default()
            })
            .unwrap();
            assert!(json.get("background").is_none(), "{json}");
        }
        assert_eq!(AgentInfo::wire(None), (String::new(), false));
        let mut info = SessionInfo {
            agent_panes: vec![read.clone()],
            ..SessionInfo::default()
        };
        info.agents.insert("working".into(), 1);
        assert_eq!(info.urgent(), Some((AgentState::Background, 1)));
        info.agent_panes.push(AgentInfo {
            background: false,
            ..read
        });
        info.agents.insert("working".into(), 2);
        assert_eq!(info.urgent(), Some((AgentState::Working, 2)));
    }

    #[test]
    fn a_session_with_one_agent_working_is_not_finished() {
        let mut info = SessionInfo::default();
        info.agents.insert("done".into(), 1);
        info.agents.insert("working".into(), 1);
        assert_eq!(info.urgent(), Some((AgentState::Working, 2)));
        assert_eq!(
            info.counts(),
            [(AgentState::Working, 1), (AgentState::Done, 1)]
        );
        info.agents.insert("blocked".into(), 1);
        assert_eq!(info.urgent(), Some((AgentState::Blocked, 3)));
    }

    use super::*;

    #[test]
    fn long_socket_paths_say_how_long() {
        let short = PathBuf::from("/tmp/imkr.sock");
        assert_eq!(fits_socket(short.clone()).unwrap(), short);
        let edge = PathBuf::from(format!("/{}", "a".repeat(MAX_SOCKET_PATH - 1)));
        assert!(fits_socket(edge).is_ok());
        let long = PathBuf::from(format!("/{}", "a".repeat(MAX_SOCKET_PATH)));
        let error = fits_socket(long).unwrap_err().to_string();
        assert!(
            error.contains(&format!("{} bytes", MAX_SOCKET_PATH + 1)),
            "{error}"
        );
        assert!(error.contains("IMKR_SOCKET"), "{error}");
    }
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn client_messages_round_trip() {
        let msgs = [
            ClientMsg::Event(Event::Key(KeyEvent::new(
                KeyCode::Char('b'),
                KeyModifiers::CONTROL,
            ))),
            ClientMsg::Event(Event::Resize(120, 40)),
            ClientMsg::Event(Event::Paste("hallo\nwelt".into())),
            ClientMsg::KillServer,
            ClientMsg::Attach { alone: false },
            ClientMsg::Attach { alone: true },
            ClientMsg::Caps(Caps {
                graphics: true,
                cell_width: 9,
                cell_height: 19,
                hosts: true,
                panes: true,
                windows: true,
                open: true,
                origin: Some(Origin {
                    host: "omarchy".into(),
                    sessions: vec!["default".into()],
                    infos: Vec::new(),
                    hosts: Vec::new(),
                    via: Some("workstation".into()),
                    plugins: Vec::new(),
                    templates: Vec::new(),
                }),
                banner: Some("work".into()),
                banner_at: crate::config::BannerAt::Top,
                client: Some("0123456789ab".into()),
                marks: true,
                in_sight: true,
            }),
            ClientMsg::Marked(70_000),
            ClientMsg::Request(Request::Status {
                pane: 3,
                state: Some(AgentState::Blocked),
                session: Some("abc".into()),
                transcript: Some("/tmp/t.jsonl".into()),
                reason: None,
                event: Some("Notification".into()),
                prompt: None,
                agent: Some("codex".into()),
                asks: Some(Asks {
                    tool: "Bash".into(),
                    ..Asks::default()
                }),
                turn: Some("t1".into()),
            }),
            ClientMsg::Request(Request::Conversation {
                pane: 4,
                query: Query {
                    since: Some("abc.1f:200".into()),
                    ..Query::default()
                },
            }),
            ClientMsg::Request(Request::Status {
                pane: 4,
                state: Some(AgentState::Failed),
                session: None,
                transcript: None,
                reason: Some("limit reached".into()),
                event: None,
                prompt: Some("do the thing".into()),
                agent: None,
                asks: None,
                turn: None,
            }),
            ClientMsg::Request(Request::Notify {
                text: "build finished".into(),
                title: None,
                pane: Some(2),
            }),
            ClientMsg::Request(Request::New {
                command: vec!["claude".into(), "--resume".into()],
                float: true,
                workspace: Some(2),
                cwd: None,
                fresh: false,
                by: Some("laptop:imker/0".into()),
                ratio: None,
                above: false,
                below: false,
            }),
            ClientMsg::Request(Request::Tap {
                pane: 4,
                watch: false,
                size: None,
            }),
            ClientMsg::Request(Request::Tap {
                pane: 4,
                watch: false,
                size: Some((40, 50)),
            }),
            ClientMsg::Request(Request::Tap {
                pane: 4,
                watch: true,
                size: None,
            }),
            ClientMsg::Request(Request::Fit {
                pane: 4,
                holder: "Pixel 9".into(),
                size: Some((40, 48)),
            }),
            ClientMsg::Request(Request::Fit {
                pane: 4,
                holder: "Pixel 9".into(),
                size: None,
            }),
            ClientMsg::Input(b"\x1b[A\r".to_vec()),
        ];
        let mut wire = Vec::new();
        for msg in &msgs {
            msg.write_to(&mut wire).unwrap();
        }
        let mut r = wire.as_slice();
        for msg in msgs {
            assert_eq!(ClientMsg::read_from(&mut r).unwrap(), Some(msg));
        }
        assert_eq!(ClientMsg::read_from(&mut r).unwrap(), None);
    }

    #[test]
    fn server_messages_round_trip() {
        let msgs = [
            ServerMsg::Output(b"\x1b[2J\x1b[Hhi".to_vec()),
            ServerMsg::Output(Vec::new()),
            ServerMsg::Detached,
            ServerMsg::Exited,
            ServerMsg::Reply(Ok(serde_json::json!({"pane": 4}))),
            ServerMsg::Reply(Err("no pane 9".into())),
            ServerMsg::Switch("work".into()),
            ServerMsg::Open("https://example.com".into()),
            ServerMsg::Mark(70_000),
        ];
        let mut wire = Vec::new();
        for msg in &msgs {
            msg.write_to(&mut wire).unwrap();
        }
        let mut r = wire.as_slice();
        for msg in msgs {
            assert_eq!(ServerMsg::read_from(&mut r).unwrap(), Some(msg));
        }
        assert_eq!(ServerMsg::read_from(&mut r).unwrap(), None);
    }

    /// The hook's agent (#1972) crosses old and new imkr both ways: an
    /// older `imkr status` sends no `agent` and is taken as before, and an
    /// older server reads past the key it does not know, as it does any.
    #[test]
    fn the_hooks_agent_is_left_out_and_skipped_by_older_imkr() {
        let old: Request =
            serde_json::from_str(r#"{"cmd":"status","pane":3,"state":"idle","session":"s"}"#)
                .unwrap();
        assert!(
            matches!(old, Request::Status { agent: None, .. }),
            "{old:?}"
        );
        let old: Request = serde_json::from_str(r#"{"cmd":"take-mail","pane":3}"#).unwrap();
        assert!(
            matches!(old, Request::TakeMail { agent: None, .. }),
            "{old:?}"
        );
        // What an older server sees of a newer request: a key unknown to it.
        let newer: Request = serde_json::from_str(
            r#"{"cmd":"take-mail","pane":3,"digest":true,"agent":"codex","unknown":1}"#,
        )
        .unwrap();
        assert!(
            matches!(newer, Request::TakeMail { digest: true, .. }),
            "{newer:?}"
        );
        // Nothing to say, nothing sent: the wire stays as it was.
        let none = serde_json::to_string(&Request::TakeMail {
            pane: 3,
            digest: false,
            agent: None,
        })
        .unwrap();
        assert!(!none.contains("agent"), "{none}");
    }

    #[test]
    fn session_names_are_safe_file_names() {
        assert!(valid_session_name("work"));
        assert!(valid_session_name("side-project_2"));
        assert!(!valid_session_name(""));
        assert!(!valid_session_name("../x"));
        assert!(!valid_session_name("a b"));
        assert!(session_socket("../x").is_err());
    }

    #[test]
    fn truncated_frame_is_an_error_not_a_clean_end() {
        let mut wire = Vec::new();
        ServerMsg::Output(b"hello".to_vec())
            .write_to(&mut wire)
            .unwrap();
        wire.truncate(7);
        assert!(ServerMsg::read_from(&mut wire.as_slice()).is_err());
    }

    #[test]
    fn oversized_frame_is_rejected() {
        let wire = [1u8, 0xff, 0xff, 0xff, 0xff];
        assert!(ServerMsg::read_from(&mut wire.as_slice()).is_err());
    }

    /// The dots in the order the app's core puts them, the same input and
    /// order as its test `dots_put_who_needs_the_user_first`
    /// (mobile/core/src/sessions.rs): most urgent first, then by window, so
    /// the sidebar and the app show a row's circles alike.
    #[test]
    fn dots_come_in_the_apps_order() {
        let mut dots = [
            (AgentState::Idle, Some(3)),
            (AgentState::Working, Some(1)),
            (AgentState::Blocked, Some(2)),
            (AgentState::Done, Some(1)),
            (AgentState::Failed, Some(4)),
            (AgentState::Background, Some(5)),
        ];
        sort_dots(&mut dots);
        assert_eq!(
            dots,
            [
                (AgentState::Blocked, Some(2)),
                (AgentState::Failed, Some(4)),
                (AgentState::Working, Some(1)),
                (AgentState::Background, Some(5)),
                (AgentState::Done, Some(1)),
                (AgentState::Idle, Some(3)),
            ]
        );
    }
}
