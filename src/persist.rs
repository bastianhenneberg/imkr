//! Saving the session's layout, so a server that dies with the machine can
//! bring it back: workspaces, splits, floating panes, each pane's directory,
//! and agents that can be resumed.
//!
//! Processes and screen contents cannot survive a restart. The shells start
//! fresh in their old directories, agents with their resume command.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::layout::PaneId;
use crate::workspace::Workspace;

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub version: u32,
    /// The workspace that was shown.
    pub active: u8,
    pub workspaces: BTreeMap<u8, Workspace>,
    pub panes: BTreeMap<PaneId, SavedPane>,
    /// The template it was made from, when it is a new session's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The accounts new shells start with, by agent, see `account`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accounts: BTreeMap<String, String>,
    /// Who had this session started (`imkr new --by`), as an address: it
    /// outlives a restart, a revive and an update, because the session
    /// belongs under its orchestrator in every list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// A keeper's session (`imkr keeper`, `--mark`): marked in every list,
    /// so the user sees which sessions they steer from.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keeper: bool,
    /// The keeper mark was taken off by hand (`imkr keeper --unmark`, `f`):
    /// a bee this session starts does not put it back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unmarked: bool,
    /// Marked "later at the computer" (`imkr later`): kept until taken off,
    /// across restarts, updates and a revive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<crate::protocol::Later>,
    /// The session's own id: the name is a label, free again once
    /// the session ends, the id tells two sessions of one name apart in the
    /// hive `last` and the archive. None in layouts from before and in
    /// templates; the server makes one when it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    pub cwd: Option<PathBuf>,
    /// Since when its agent is idle, seconds since 1970, so it keeps its
    /// age across updates and restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_since: Option<u64>,
    /// The agent running in the pane, if any.
    pub agent: Option<String>,
    /// The agent's session id, from its hooks.
    pub session: Option<String>,
    /// The name the user gave the pane.
    #[serde(default)]
    pub name: Option<String>,
    /// Typed into the fresh shell, from a template. Running sessions save
    /// one only for imkr's own windows onto another machine and its
    /// following views (question board, answers, mailbox): what else ran
    /// before a crash is not started again on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The accounts its agents use, by agent, see `Pane::accounts`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accounts: BTreeMap<String, String>,
    /// Its notepad (`Ctrl+B t`): thoughts kept for its agent, also when the
    /// session ends and comes back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
}

/// One line on a pane's notepad.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub text: String,
    /// Handed to the pane's agent already; kept, struck through.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sent: bool,
}

impl Saved {
    /// What comes back with it, to tell sessions of one name apart in a
    /// list: its agents (`claude`, `claude, codex`) or `shell only`.
    pub fn agents_said(&self) -> String {
        let agents: std::collections::BTreeSet<&str> = self
            .panes
            .values()
            .filter_map(|pane| pane.agent.as_deref())
            .collect();
        if agents.is_empty() {
            "shell only".to_owned()
        } else {
            agents.into_iter().collect::<Vec<_>>().join(", ")
        }
    }

    /// `agents_said` after its id, as `revive` and `forget` take it, when it
    /// has one: `0123456789ab · claude`.
    pub fn summary(&self) -> String {
        match &self.id {
            Some(id) => format!("{id} · {}", self.agents_said()),
            None => self.agents_said(),
        }
    }

    pub fn new(
        active: u8,
        workspaces: BTreeMap<u8, Workspace>,
        panes: BTreeMap<PaneId, SavedPane>,
    ) -> Self {
        Self {
            version: VERSION,
            active,
            workspaces,
            panes,
            template: None,
            accounts: BTreeMap::new(),
            by: None,
            keeper: false,
            unmarked: false,
            later: None,
            id: None,
        }
    }
}

/// A new session id: twelve hex digits, from the kernel's random numbers,
/// else from the clock and the process. Only letters and digits, so it
/// passes as a session name too (`imkr revive ID`).
pub fn new_session_id() -> String {
    let mut bytes = [0u8; 6];
    let random = fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !random {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mixed = nanos ^ (u128::from(std::process::id()) << 64);
        bytes.copy_from_slice(&mixed.to_le_bytes()[..6]);
    }
    bytes.iter().fold(String::new(), |mut hex, b| {
        let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x}"));
        hex
    })
}

/// Whether `a` and `b` are layouts of the same session: the same id, or
/// both from before ids, which went by name.
fn same_session(a: &Saved, b: &Saved) -> bool {
    a.id == b.id
}

impl SavedPane {
    /// The command that picks the agent's conversation up again, typed into
    /// the fresh shell: the agent's one of `commands`, with `{session}`
    /// replaced by the session id its hooks reported. One that needs an id
    /// is left out without one.
    pub fn resume_command(&self, commands: &BTreeMap<String, String>) -> Option<String> {
        let template = commands.get(self.agent.as_deref()?)?;
        if !template.contains("{session}") {
            return Some(template.clone());
        }
        let session = self.session.as_deref()?;
        // Session ids are uuids. Anything else is not typed into a shell.
        if session.is_empty()
            || !session
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return None;
        }
        Some(template.replace("{session}", session))
    }
}

/// Where the session is saved: `$IMKR_STATE`, else next to a socket set
/// with `$IMKR_SOCKET` (so test servers keep their own), else
/// `$XDG_STATE_HOME/imkr/session.json` for the default session and
/// `<name>.json` for named ones, falling back to `~/.local/state`.
/// Not the runtime directory of the socket, that one is gone after a reboot.
pub fn path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("IMKR_STATE") {
        return Ok(PathBuf::from(path));
    }
    if let Some(socket) = crate::protocol::test_socket() {
        return Ok(socket.with_extension("state.json"));
    }
    path_for(&crate::protocol::session_name())
}

/// The sidebar's width as the user set it by dragging its edge or with
/// keys: for every session of this account on this machine. Kept here and
/// not in the config file, which `Config::save` would write anew without
/// the user's comments. `config_width` is the config's `[sidebar] width`
/// it was set under: once the user changes that, the config wins again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidebarWidth {
    pub width: u16,
    pub config_width: u16,
}

impl SidebarWidth {
    /// The width to draw with config width `configured`: the one set by
    /// hand while the config still says what it said then.
    pub fn over(set: Option<Self>, configured: u16) -> u16 {
        set.filter(|set| set.config_width == configured)
            .map_or(configured, |set| set.width)
    }

    /// Reads it from `path`; `None` when it was never set or cannot be read.
    pub fn load(path: &Path) -> Option<Self> {
        Self::parse(&fs::read(path).ok()?)
    }

    /// Reads it from what the file holds.
    pub fn parse(held: &[u8]) -> Option<Self> {
        toml::from_slice(held).ok()
    }

    /// Writes it to `path`, keeping what else the file holds, see
    /// `save_sidebar`.
    pub fn save(self, path: &Path) -> Result<()> {
        save_sidebar(path, &self)
    }
}

/// The sidebar's session tree as the user switched it, every session or
/// the one they are in with its family: like `SidebarWidth`, for every
/// session on this machine, in the same file. `config_sessions` is the
/// config's `[sidebar] sessions` it was set under: once the user changes
/// that, the config wins again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidebarSessions {
    pub sessions: crate::config::SessionsView,
    pub config_sessions: crate::config::SessionsView,
}

impl SidebarSessions {
    /// The view to draw with config view `configured`: the one set by
    /// hand while the config still says what it said then.
    pub fn over(
        set: Option<Self>,
        configured: crate::config::SessionsView,
    ) -> crate::config::SessionsView {
        set.filter(|set| set.config_sessions == configured)
            .map_or(configured, |set| set.sessions)
    }

    /// Reads it from `path`; `None` when it was never set or cannot be read.
    #[cfg(test)]
    pub fn load(path: &Path) -> Option<Self> {
        Self::parse(&fs::read(path).ok()?)
    }

    /// Reads it from what the file holds.
    pub fn parse(held: &[u8]) -> Option<Self> {
        toml::from_slice(held).ok()
    }

    /// Writes it to `path`, keeping what else the file holds, see
    /// `save_sidebar`.
    pub fn save(self, path: &Path) -> Result<()> {
        save_sidebar(path, &self)
    }
}

/// Writes `value`'s keys into the sidebar's file at `path` and keeps the
/// others there (the width beside the session view), one session at a
/// time (`platform::lock_file`) and whole: the others read it when it
/// changes.
fn save_sidebar(path: &Path, value: &impl Serialize) -> Result<()> {
    let _held = crate::platform::lock_file(&path.with_extension("lock"), true)?;
    // Unreadable or from somewhere else: written anew.
    let mut table: toml::Table = fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default();
    table.extend(toml::Table::try_from(value)?);
    let fresh = path.with_extension("toml.new");
    fs::write(&fresh, toml::to_string(&table)?)
        .with_context(|| format!("failed to write {}", fresh.display()))?;
    fs::rename(&fresh, path).with_context(|| format!("failed to write {}", path.display()))
}

/// Where `SidebarWidth` and `SidebarSessions` are kept: in the state folder, or next to a test
/// server's socket like `path`.
pub fn sidebar_width_path() -> Result<PathBuf> {
    if let Some(socket) = crate::protocol::test_socket() {
        return Ok(socket.with_extension("sidebar.toml"));
    }
    Ok(state_dir()?.join("sidebar.toml"))
}

/// The files imkr keeps in the state folder besides the sessions' layouts,
/// without their `.json`, and the default session's. A session of such a name
/// would be saved over that file, and the file would be deleted with the
/// session (#2110). A new file there goes in here too, a test looks.
const KEPT_FILES: &[&str] = &[
    "session",
    "computer-use",
    "contact-brain-seen",
    "contact-inbox",
    "contact-invite",
    "contacts",
    "host-routes",
    "imkr-brain-seen",
    "live-taken",
    "marks",
    "remote-devices",
    "remote-pairing",
    "remote-seen",
    "remote-serving",
    "web-devices",
    "web-pairing",
    "web-seen",
];

/// Whether imkr has a file of its own where a session `name` would be saved.
pub fn kept_name(name: &str) -> bool {
    KEPT_FILES
        .iter()
        .any(|kept| crate::platform::same_file_name(kept, name))
}

/// Refuses `name` for a session if imkr keeps a file of its own by it.
pub fn check_name(name: &str) -> Result<()> {
    if !kept_name(name) {
        return Ok(());
    }
    let back = match layout_over_kept(name) {
        Some(_) => format!("; `imkr revive {name}` brings the old one back under another name"),
        None => String::new(),
    };
    bail!("no session can be called {name}: imkr keeps a file of its own by that name{back}");
}

/// The file of imkr's that session `name` was saved over, as an imkr up to
/// 0.21.229 did (#2110). What was in it is gone. Not for `session`: that file
/// is the default session's.
fn layout_over_kept(name: &str) -> Option<PathBuf> {
    let path = file_of(name).ok()?;
    let over = kept_name(name) && !crate::platform::same_file_name(name, "session");
    (over && matches!(load(&path), Ok(Some(_)))).then_some(path)
}

/// `layout_over_kept`, if it is that of the session `id`: what a session that
/// is renamed takes along, or a second one of its id would stay.
pub fn own_over_kept(name: &str, id: &str) -> Option<PathBuf> {
    let path = layout_over_kept(name)?;
    let its = load(&path).ok().flatten()?.id;
    (its.as_deref() == Some(id)).then_some(path)
}

/// Why this session is not saved, if it is not: it ran before its name was
/// refused. Names the file it was saved over, which stays as it is.
pub fn unsaved() -> Option<String> {
    let name = crate::protocol::session_name();
    let mut why = format!("{:#}", path().err()?);
    if kept_name(&name) {
        why = format!("imkr keeps a file of its own by the name {name}");
    }
    let lost = layout_over_kept(&name).map_or_default(|path| {
        format!(
            " {} holds this session's layout since then, and what imkr kept in it is lost.",
            path.display()
        )
    });
    Some(format!(
        "this session is not saved: {why}.{lost} Rename it: imkr rename-session NAME"
    ))
}

/// Gives a session that stopped, was closed or is in the archive under a name
/// that is refused now one that is free, and says which. Its layout leaves
/// imkr's file.
pub fn rename_refused(name: &str) -> Result<String> {
    let in_archive = || {
        let named = archived().into_iter().filter(|a| a.name == name);
        named.max_by_key(|a| a.saved_at).map(|a| a.id())
    };
    let id = set_aside(name)?
        .pop()
        .or_else(in_archive)
        .with_context(|| format!("no stopped or closed session {name}, see `imkr ls`"))?;
    let free = crate::keeper::free_name(name, in_use);
    revive_archived(&id, &free)?;
    Ok(free)
}

/// Whether a session here has the name `name`, running or not.
fn in_use(name: &str) -> bool {
    crate::protocol::sessions().iter().any(|s| s == name)
        || dormant_sessions(&[]).iter().any(|d| d.name == name)
        // Also a layout that cannot be read.
        || file_of(name).is_ok_and(|path| path.exists())
}

/// The name the session `id` of a hive comes back under when its own, `name`,
/// is refused now: the one it has here since it did so before, or a free one
/// that none of `others` has, the hive's sessions.
pub fn name_for_refused(name: &str, id: &str, others: &[String]) -> String {
    let has_id = |layout: &Saved| layout.id.as_deref() == Some(id);
    let running = crate::protocol::sessions().into_iter().filter(|n| {
        file_of(n).is_ok_and(|path| matches!(load(&path), Ok(Some(saved)) if has_id(&saved)))
    });
    let dormant = dormant_sessions(&[]).into_iter();
    let dormant = dormant.filter(|d| has_id(&d.layout)).map(|d| d.name);
    let free = |n: &str| !in_use(n) && !others.iter().any(|other| other == n);
    running
        .chain(dormant)
        .find(|n| is_another(name, n))
        .unwrap_or_else(|| crate::keeper::free_name(name, |n| !free(n)))
}

/// Whether `name` is `base-2`, `base-3`, … (`keeper::free_name`).
fn is_another(base: &str, name: &str) -> bool {
    let number = name.strip_prefix(base).and_then(|n| n.strip_prefix('-'));
    number.is_some_and(|n| n.parse::<u32>().is_ok())
}

/// Whether the running session `name` is one of `sessions`, a hive's: also
/// one that came back as `contacts-2`, its own name being refused.
pub fn of_hive(sessions: &BTreeMap<String, HiveSession>, name: &str) -> bool {
    sessions.contains_key(name) || sessions.keys().any(|n| kept_name(n) && is_another(n, name))
}

/// Where session `name` is saved, without the overrides of `path`. An error
/// if what is there is no session's layout: whoever gets the path may write
/// over the file or delete it.
pub fn path_for(name: &str) -> Result<PathBuf> {
    check_name(name)?;
    let path = file_of(name)?;
    if is_something_else(&path) {
        bail!(
            "{} is no session's layout: give the session another name, or move that file away",
            path.display()
        );
    }
    Ok(path)
}

/// `path_for`, whatever is there.
fn file_of(name: &str) -> Result<PathBuf> {
    let file = if name == crate::protocol::DEFAULT_SESSION {
        "session.json".to_owned()
    } else {
        format!("{name}.json")
    };
    Ok(state_dir()?.join(file))
}

/// The layout of session `name` that may be taken away, if there is one: at
/// `path_for`, or over a file of imkr's.
fn stopped_layout(name: &str) -> Result<Option<PathBuf>> {
    if kept_name(name) {
        return Ok(layout_over_kept(name));
    }
    Ok(Some(path_for(name)?).filter(|path| path.exists()))
}

/// Whether the file at `path` holds something, and no session's layout. One
/// that is no JSON may be a layout that broke: that is for `load` to say.
fn is_something_else(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|held| held.get("workspaces").is_none() || held.get("panes").is_none())
}

/// The sessions of this machine that ran when it was last looked, see
/// `note_running`.
fn running_file() -> Result<PathBuf> {
    Ok(state_dir()?.join("running"))
}

/// Notes the sessions running now. Every server keeps it current, so after
/// the machine went down with all of them, it still lists them all: those
/// `were_running`. One quit on purpose is left out by the others.
pub fn note_running(names: &[String]) -> Result<()> {
    let path = running_file()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, names.join("\n") + "\n")?;
    Ok(())
}

/// The sessions that ran last time, by `note_running`.
pub fn were_running() -> Vec<String> {
    running_file()
        .and_then(|path| Ok(fs::read_to_string(path)?))
        .map_or_default(|text| {
            text.lines()
                .filter(|n| crate::protocol::valid_session_name(n))
                .map(str::to_owned)
                .collect()
        })
}

/// `$XDG_STATE_HOME/imkr`, falling back to `~/.local/state/imkr`. For this
/// account alone (layouts, briefings, hosts, the agents' session ids): each
/// server makes it so when it starts (`platform::private_dir`).
pub fn state_dir() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_STATE_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => {
            PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".local/state")
        }
    };
    Ok(base.join("imkr"))
}

/// A session that does not run but can come back: stopped with the machine
/// or a crash, its state file left behind, or ended on purpose and kept in
/// the hive `last`.
#[derive(Debug, Clone)]
pub struct Dormant {
    pub name: String,
    pub layout: Saved,
    /// When it stopped or was closed, seconds since 1970.
    pub since: u64,
    /// Ended on purpose, rather than stopped.
    pub closed: bool,
}

/// The session that does not run but would come back as `name`: in another
/// spelling too, as on macOS that is the same state file.
pub fn dormant_session(name: &str) -> Option<Dormant> {
    let dormant = dormant_sessions(&[]);
    let exact = dormant.iter().position(|d| d.name == name);
    let at = exact.or_else(|| {
        dormant
            .iter()
            .position(|d| d.name.eq_ignore_ascii_case(name))
    })?;
    dormant.into_iter().nth(at)
}

/// The session a file in the state directory may hold the layout of, by
/// its name (`path_for`): `None` for one that is no session's.
fn session_of(path: &Path) -> Option<String> {
    if path.extension().is_none_or(|e| e != "json") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let name = if stem == "session" {
        crate::protocol::DEFAULT_SESSION
    } else {
        stem
    };
    crate::protocol::valid_session_name(name).then(|| name.to_owned())
}

/// The sessions on this machine that do not run, of those not in
/// `running`: stopped ones first, then closed ones, newest first in each.
pub fn dormant_sessions(running: &[String]) -> Vec<Dormant> {
    let mut stopped = Vec::new();
    if let Ok(dir) = state_dir()
        && let Ok(entries) = fs::read_dir(&dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = session_of(&path) else {
                continue;
            };
            if running.contains(&name) {
                continue;
            }
            // Other files live here too, e.g. the marks: only layouts count.
            let Ok(Some(layout)) = load(&path) else {
                continue;
            };
            let since = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            stopped.push(Dormant {
                name,
                layout,
                since,
                closed: false,
            });
        }
    }
    stopped.sort_by_key(|d| std::cmp::Reverse(d.since));
    let mut closed: Vec<Dormant> = load_hive(LAST)
        .ok()
        .flatten()
        .map_or_default(|hive| hive.sessions)
        .into_iter()
        .filter(|(name, _)| !running.contains(name) && !stopped.iter().any(|d| d.name == *name))
        .map(|(name, session)| Dormant {
            name,
            layout: session.layout,
            since: session.saved_at,
            closed: true,
        })
        .collect();
    closed.sort_by_key(|d| std::cmp::Reverse(d.since));
    stopped.extend(closed);
    stopped
}

/// Session `from` of this machine is now called `to`: every layout kept
/// here of a session started for one of its panes says so under the new
/// name, so that brought back it hangs under the renamed session rather
/// than under a name nothing answers to. Stopped sessions' state files,
/// the hives and the archive; the state files of the `running` sessions
/// are their servers' to write (`Request::SessionRenamed`). Says how many
/// layouts changed.
pub fn follow_rename(from: &str, to: &str, running: &[String]) -> usize {
    let (Ok(state), Ok(saves)) = (state_dir(), saves_dir()) else {
        return 0;
    };
    let rename = |by: &str| crate::protocol::address_renamed(by, from, to);
    follow_rename_in(&state, &saves, rename, running)
}

/// `follow_rename` with the state in `state`, the hives and the archive in
/// `saves`, and `rename` saying what becomes of an address.
fn follow_rename_in(
    state: &Path,
    saves: &Path,
    rename: impl Fn(&str) -> String,
    running: &[String],
) -> usize {
    let follow = |layout: &mut Saved| match &layout.by {
        Some(by) if rename(by) != *by => {
            layout.by = Some(rename(by));
            true
        }
        _ => false,
    };
    let mut changed = 0;
    for entry in fs::read_dir(state).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(name) = session_of(&path) else {
            continue;
        };
        if running.contains(&name) {
            continue;
        }
        let Ok(Some(mut layout)) = load(&path) else {
            continue;
        };
        // When it stopped is told by when its file changed: that stays.
        let stopped = entry.metadata().and_then(|m| m.modified());
        if follow(&mut layout)
            && to_json(&layout)
                .and_then(|json| write(&path, &json))
                .is_ok()
        {
            if let Ok(stopped) = stopped {
                let _ = fs::File::options()
                    .write(true)
                    .open(&path)
                    .and_then(|file| file.set_modified(stopped));
            }
            changed += 1;
        }
    }
    for entry in fs::read_dir(saves).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let json = if path.file_name().is_some_and(|f| f == ".archive.json") {
            let Ok(mut list) = serde_json::from_str::<Vec<Archived>>(&text) else {
                continue;
            };
            let n: usize = list
                .iter_mut()
                .map(|a| usize::from(follow(&mut a.layout)))
                .sum();
            changed += n;
            (n > 0).then(|| serde_json::to_string_pretty(&list))
        } else if path.extension().is_some_and(|e| e == "json") {
            let Ok(mut hive) = serde_json::from_str::<Hive>(&text) else {
                continue;
            };
            let n: usize = hive
                .sessions
                .values_mut()
                .map(|s| usize::from(follow(&mut s.layout)))
                .sum();
            changed += n;
            (n > 0).then(|| serde_json::to_string_pretty(&hive))
        } else {
            None
        };
        if let Some(Ok(json)) = json {
            let _ = write(&path, &json);
        }
    }
    changed
}

/// Gets session `name` ready to come back when it was closed on purpose:
/// its layout from the hive `last` becomes its state file again, which the
/// server starting for it restores. A stopped session has one already.
pub fn revive(name: &str) -> Result<()> {
    let path = path_for(name)?;
    if path.exists() || revive_closed(name, &path)? {
        return Ok(());
    }
    // Before a layout from the archive takes the name: the history kept
    // under it may be another archived session's.
    migrate_scrollback(&path, name);
    // Older ones are in the archive; back out of it, it is a session again.
    let mut entry = unarchive(name)?
        .with_context(|| format!("{name} is not among the closed or archived sessions"))?;
    // One from before ids keeps the one its history is kept under.
    entry.layout.id = Some(entry.id());
    write(&path, &to_json(&entry.layout)?)
}

/// `revive` from the hive `last` alone, into the state file `path`: true
/// when session `name` was closed there and has its state file again. False
/// when it has one already or is not in `last`; the archive is left alone.
///
/// A server starting under a closed session's name calls it: before, it
/// started an empty session of that name (a bare `imkr` going back to the
/// last place, `imkr -s NAME proxy --start` from another machine), and
/// when that one ended it pushed the closed one, agent and all, into the
/// archive under a new id (#1983).
pub fn revive_closed(name: &str, path: &Path) -> Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    // Out of `last` for good: it runs again, and when it ends it goes back
    // in as itself, not beside an old copy of itself.
    let Some(mut hive) = load_hive(LAST)? else {
        return Ok(false);
    };
    let Some(session) = hive.sessions.remove(name) else {
        return Ok(false);
    };
    write(path, &to_json(&session.layout)?)?;
    hive.hive_of.remove(name);
    write_hive(LAST, &hive)?;
    Ok(true)
}

/// Forgets session `name` that does not run: its state file and its place
/// in the hive `last` go. False when there was nothing to forget.
pub fn forget(name: &str) -> Result<bool> {
    let stopped = stopped_layout(name)?;
    let path = file_of(name)?;
    let mut found = false;
    // The history of exactly the sessions forgotten, by their ids; and what
    // an older imkr kept under the name.
    let mut ids: Vec<String> = Vec::new();
    if !kept_name(name) {
        prune_dir(&legacy_scrollback_dir(&path), &[]);
    }
    if let Some(path) = stopped {
        ids.extend(load(&path).ok().flatten().and_then(|saved| saved.id));
        fs::remove_file(path)?;
        found = true;
    }
    if let Some(mut hive) = load_hive(LAST)?
        && let Some(session) = hive.sessions.remove(name)
    {
        ids.extend(session.layout.id);
        hive.hive_of.remove(name);
        write_hive(LAST, &hive)?;
        found = true;
    }
    let mut list = archived();
    let before = list.len();
    list.retain(|a| {
        let keep = a.name != name;
        if !keep {
            ids.push(a.id());
        }
        keep
    });
    if list.len() < before {
        write_archive(&list)?;
        found = true;
    }
    for id in &ids {
        forget_kept(&path, id)?;
    }
    Ok(found)
}

/// A save file: the layouts of several sessions at once, like a
/// tmux-resurrect save. `last` is kept up to date by every session that
/// ends on purpose, others are made with `imkr save NAME`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hive {
    /// The sessions of the machine it was saved on.
    pub sessions: BTreeMap<String, HiveSession>,
    /// That machine's name; empty in hives from before.
    #[serde(default)]
    pub machine: String,
    /// Its machine id, which tells it apart where names are alike.
    #[serde(default)]
    pub machine_id: String,
    /// Every other machine known then, with its sessions: a map of where
    /// everything runs, to bring back and to show machines that are off.
    #[serde(default)]
    pub machines: Vec<HiveMachine>,
    /// In `last`: the hive each session ran in when it ended, to file it
    /// under that hive in the archive later.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hive_of: BTreeMap<String, String>,
}

/// Another machine in a hive.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HiveMachine {
    /// How it was reached, the name for ssh.
    pub name: String,
    /// Its own name, as it calls itself.
    pub hostname: String,
    /// Its machine id, to know it again from wherever the hive is used;
    /// empty in hives from before, which go by `hostname`.
    #[serde(default)]
    pub id: String,
    pub sessions: BTreeMap<String, HiveSession>,
}

impl HiveMachine {
    /// Whether `other`, of another hive, is the same machine: by the ids, by
    /// the names where one is from before ids.
    fn is_same(&self, other: &Self) -> bool {
        if self.id.is_empty() || other.id.is_empty() {
            self.hostname == other.hostname
        } else {
            self.id == other.id
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HiveSession {
    /// When it was saved, in seconds since 1970.
    pub saved_at: u64,
    pub layout: Saved,
}

/// The save every session ending on purpose puts itself into.
pub const LAST: &str = "last";

/// Where save files go: `saves` next to the session files, or next to the
/// socket or state file a test set.
pub fn saves_dir() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("IMKR_STATE") {
        return Ok(PathBuf::from(path).with_extension("saves"));
    }
    // Not a pane's own IMKR_SOCKET: `imkr hive ls` in a pane looked in
    // `<socket>.saves` and found no hives.
    if let Some(socket) = crate::protocol::test_socket() {
        return Ok(socket.with_extension("saves"));
    }
    Ok(state_dir()?.join("saves"))
}

/// The save file called `name`.
pub fn save_path(name: &str) -> Result<PathBuf> {
    if !crate::protocol::valid_session_name(name) {
        bail!("{name:?} is no save name: letters, digits, - and _ only");
    }
    Ok(saves_dir()?.join(format!("{name}.json")))
}

pub fn load_hive(name: &str) -> Result<Option<Hive>> {
    let path = save_path(name)?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let hive: Hive =
        serde_json::from_str(&text).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(Some(hive))
}

pub fn write_hive(name: &str, hive: &Hive) -> Result<PathBuf> {
    let path = save_path(name)?;
    write(&path, &serde_json::to_string_pretty(hive)?)?;
    Ok(path)
}

/// Puts `session`'s layout into the save `last`, next to the sessions that
/// are there already.
pub fn keep_in_last(session: &str, layout: Saved) -> Result<()> {
    let mut hive = load_hive(LAST).ok().flatten().unwrap_or_default();
    let dropped = put_in_last(&mut hive, session, layout, hive_for(session), now());
    if !dropped.is_empty() {
        archive(dropped)?;
    }
    write_hive(LAST, &hive)?;
    Ok(())
}

/// `keep_in_last` without the files: `session` into `hive`, ended `at` in
/// the hive `owner`. Returns what goes into the archive: an older session
/// of the same name, and what no longer fits.
fn put_in_last(
    hive: &mut Hive,
    session: &str,
    layout: Saved,
    owner: Option<String>,
    at: u64,
) -> Vec<Archived> {
    // Another session that had this name before goes into the archive, it
    // is not overwritten: a name is free again, its sessions stay.
    let mut before = Vec::new();
    if let Some(old) = hive.sessions.get(session)
        && !same_session(&old.layout, &layout)
        && let Some(old) = hive.sessions.remove(session)
    {
        before.push(Archived {
            hive: hive.hive_of.remove(session),
            name: session.to_owned(),
            saved_at: old.saved_at,
            layout: old.layout,
        });
    }
    hive.sessions.insert(
        session.to_owned(),
        HiveSession {
            saved_at: at,
            layout,
        },
    );
    match owner {
        Some(owner) => hive.hive_of.insert(session.to_owned(), owner),
        None => hive.hive_of.remove(session),
    };
    let dropped = keep_newest(hive, LAST_KEEPS);
    // What falls out of `last` goes into the archive, never away.
    let dropped: Vec<Archived> = before
        .into_iter()
        .chain(dropped.into_iter().map(|(name, session)| Archived {
            hive: hive.hive_of.remove(&name),
            name,
            saved_at: session.saved_at,
            layout: session.layout,
        }))
        .collect();
    dropped
}

/// How many ended sessions `last` keeps: the newest. Older ones go into
/// the archive (`archived`); sessions stopped by a crash or reboot are not
/// in `last` and always stay.
pub const LAST_KEEPS: usize = 10;

/// Takes out the sessions saved longest ago until `keep` are left, and
/// returns them.
fn keep_newest(hive: &mut Hive, keep: usize) -> Vec<(String, HiveSession)> {
    let mut dropped = Vec::new();
    while hive.sessions.len() > keep {
        let Some(oldest) = hive
            .sessions
            .iter()
            .min_by_key(|(_, s)| s.saved_at)
            .map(|(name, _)| name.clone())
        else {
            break;
        };
        if let Some(session) = hive.sessions.remove(&oldest) {
            dropped.push((oldest, session));
        }
    }
    dropped
}

/// An ended session older than the ten in `last`, kept with the hive it
/// ran in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Archived {
    pub name: String,
    /// The hive active on this machine when it ended; none without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive: Option<String>,
    /// When it ended, in seconds since 1970.
    pub saved_at: u64,
    pub layout: Saved,
}

impl Archived {
    /// The id it is picked by in the archive: the session's own,
    /// or for one from before ids its name and when it ended, which no
    /// other entry has either.
    pub fn id(&self) -> String {
        match &self.layout.id {
            Some(id) => id.clone(),
            None => format!("{}-{}", self.name, self.saved_at),
        }
    }

    /// Its id and agents, see `Saved::summary`.
    pub fn summary(&self) -> String {
        format!("{} · {}", self.id(), self.layout.agents_said())
    }
}

/// The archive file, next to the hives; the dot keeps it out of their list.
fn archive_path() -> Result<PathBuf> {
    Ok(saves_dir()?.join(".archive.json"))
}

/// The archived sessions of this machine, newest first.
pub fn archived() -> Vec<Archived> {
    let mut list: Vec<Archived> = archive_path()
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    list.sort_by_key(|a| std::cmp::Reverse(a.saved_at));
    list
}

fn write_archive(list: &[Archived]) -> Result<()> {
    write(&archive_path()?, &serde_json::to_string_pretty(list)?)
}

/// Files `entries` in the archive; an older copy of the same session is
/// replaced, the newer counts. Another session of the same name stays
/// beside it; sessions from before ids go by name and hive.
fn archive(entries: Vec<Archived>) -> Result<()> {
    let mut list = archived();
    file_into(&mut list, entries);
    write_archive(&list)
}

/// `archive` without the file: `entries` into `list`, newest first.
fn file_into(list: &mut Vec<Archived>, entries: Vec<Archived>) {
    for entry in entries {
        list.retain(|a| match (&a.layout.id, &entry.layout.id) {
            (Some(a), Some(b)) => a != b,
            (None, None) => !(a.name == entry.name && a.hive == entry.hive),
            _ => true,
        });
        list.push(entry);
    }
    list.sort_by_key(|a| std::cmp::Reverse(a.saved_at));
}

/// Another machine's archive as last fetched from it, kept here so it
/// shows, and can be started here, while that machine is off.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Replica {
    /// The machine, as ssh reaches it.
    pub host: String,
    pub sessions: Vec<Archived>,
}

/// Where the archive of `host` is kept here: a dot file next to the hives.
fn replica_path(host: &str) -> Result<PathBuf> {
    let safe: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Ok(saves_dir()?.join(format!(".archive.{safe}.json")))
}

/// Keeps `sessions`, the archive of `host`, until the next fetch.
pub fn store_replica(host: &str, sessions: Vec<Archived>) -> Result<()> {
    let replica = Replica {
        host: host.to_owned(),
        sessions,
    };
    write(&replica_path(host)?, &serde_json::to_string(&replica)?)
}

/// The archives of the other machines, as last fetched.
pub fn replicas() -> Vec<Replica> {
    let Ok(entries) = saves_dir().and_then(|dir| Ok(fs::read_dir(dir)?)) else {
        return Vec::new();
    };
    let mut list: Vec<Replica> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(".archive.") && name.ends_with(".json")
        })
        .filter_map(|e| serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    list.sort_by(|a, b| a.host.cmp(&b.host));
    list
}

/// Takes `name` out of the archive kept of `host`, once it came back or
/// was forgotten there, so it does not show until the next fetch.
pub fn drop_from_replica(host: &str, name: &str) -> Result<()> {
    let Some(mut replica) = replicas().into_iter().find(|r| r.host == host) else {
        return Ok(());
    };
    replica.sessions.retain(|a| a.name != name);
    store_replica(host, replica.sessions)
}

/// Takes out of this machine's archive the entry `name` ended at
/// `saved_at`, and only that one: another machine started it meanwhile.
/// Its mail goes with it: the senders were told when the session closed,
/// and nothing here would ever deliver it. False when it is not there (any
/// more).
pub fn drop_archived(name: &str, saved_at: u64) -> Result<bool> {
    let (dropped, left): (Vec<_>, Vec<_>) = archived()
        .into_iter()
        .partition(|a| a.name == name && a.saved_at == saved_at);
    if dropped.is_empty() {
        return Ok(false);
    }
    write_archive(&left)?;
    let state = path_for(crate::protocol::DEFAULT_SESSION)?;
    for entry in &dropped {
        crate::mailstore::forget(&state, &entry.id())?;
    }
    Ok(true)
}

/// An archived session of another machine started here while that machine
/// was off; it is to leave that machine's archive once it answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Taken {
    pub host: String,
    pub name: String,
    pub saved_at: u64,
}

fn taken_path() -> Result<PathBuf> {
    Ok(saves_dir()?.join(".archive-taken.json"))
}

/// The archived sessions taken from other machines and not yet dropped there.
pub fn taken() -> Vec<Taken> {
    taken_path()
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Remembers that `entry` of `host` was started here.
pub fn note_taken(host: &str, entry: &Archived) -> Result<()> {
    let mut list = taken();
    list.push(Taken {
        host: host.to_owned(),
        name: entry.name.clone(),
        saved_at: entry.saved_at,
    });
    write(&taken_path()?, &serde_json::to_string(&list)?)
}

/// Forgets `done`, dropped on its machine now.
pub fn clear_taken(done: &Taken) -> Result<()> {
    let mut list = taken();
    list.retain(|t| t != done);
    write(&taken_path()?, &serde_json::to_string(&list)?)
}

/// Takes session `name` out of the archive: the one of the active hive,
/// else the newest of that name.
fn unarchive(name: &str) -> Result<Option<Archived>> {
    let mut list = archived();
    let active = active_hive();
    let at = list
        .iter()
        .position(|a| a.name == name && a.hive == active)
        .or_else(|| list.iter().position(|a| a.name == name));
    let Some(at) = at else {
        return Ok(None);
    };
    let entry = list.remove(at);
    write_archive(&list)?;
    Ok(Some(entry))
}

/// The archived session with id `id` (`Archived::id`), if there is one.
pub fn archived_by_id(id: &str) -> Option<Archived> {
    archived().into_iter().find(|a| a.id() == id)
}

/// Gets the archived session `id` ready to come back as session `as_name`:
/// out of the archive, its layout the state file the server starting for
/// `as_name` restores. Picked by id, so the one meant comes back, not
/// another of the same name.
pub fn revive_archived(id: &str, as_name: &str) -> Result<()> {
    let mut list = archived();
    let at = list
        .iter()
        .position(|a| a.id() == id)
        .with_context(|| format!("{id} is not in the archive (any more)"))?;
    let mut entry = list.remove(at);
    // One from before ids keeps the one it was picked by.
    entry.layout.id.get_or_insert_with(|| id.to_owned());
    let path = path_for(as_name)?;
    // History kept under `as_name` by an older imkr is another session's.
    migrate_scrollback(&path, as_name);
    write(&path, &to_json(&entry.layout)?)?;
    write_archive(&list)
}

/// Forgets the archived session `id`, and only that one. False when it is
/// not there.
pub fn forget_archived(id: &str) -> Result<bool> {
    let mut list = archived();
    let before = list.len();
    list.retain(|a| a.id() != id);
    if list.len() == before {
        return Ok(false);
    }
    write_archive(&list)?;
    // Its history and mail, next to the state files of this machine's sessions.
    forget_kept(&path_for(crate::protocol::DEFAULT_SESSION)?, id)?;
    Ok(true)
}

/// Frees the name `name` for a new session: the session that
/// stopped under it (state file) and the one closed under it (hive `last`)
/// go into the archive, from where they can be brought back by their id.
/// Returns the ids of those moved, the last one saved at the end, empty when
/// nothing had the name.
pub fn set_aside(name: &str) -> Result<Vec<String>> {
    let mut moved = Vec::new();
    let stopped = stopped_layout(name)?;
    if let Some(path) = &stopped
        && let Some(mut layout) = load(path)?
    {
        let since = fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(now, |d| d.as_secs());
        layout.id.get_or_insert_with(new_session_id);
        moved.push(Archived {
            name: name.to_owned(),
            hive: hive_for(name),
            saved_at: since,
            layout,
        });
    }
    if let Some(mut hive) = load_hive(LAST)?
        && let Some(mut session) = hive.sessions.remove(name)
    {
        session.layout.id.get_or_insert_with(new_session_id);
        moved.push(Archived {
            name: name.to_owned(),
            hive: hive.hive_of.remove(name),
            saved_at: session.saved_at,
            layout: session.layout,
        });
        write_hive(LAST, &hive)?;
    }
    // Both may be the same session: then the newer one counts, filed last.
    moved.sort_by_key(|entry| entry.saved_at);
    let ids = moved.iter().map(Archived::id).collect();
    if !moved.is_empty() {
        archive(moved)?;
    }
    // Only once it is safe in the archive. Its history stays, by its id.
    if let Some(path) = stopped {
        fs::remove_file(path)?;
    }
    Ok(ids)
}

/// The hive session `session` of this machine belongs to as it ends: the
/// active hive if it holds it, else the newest saved hive that does (a
/// switch saves the hive it leaves before ending its sessions, and has made
/// the next one active by then), else the active hive, as the one worked in.
fn hive_for(session: &str) -> Option<String> {
    let active = active_hive();
    let id = crate::protocol::machine_id();
    let holding: Vec<(String, u64)> = saves()
        .into_iter()
        .filter(|name| name != LAST)
        .filter_map(|name| {
            let hive = load_hive(&name).ok()??;
            let here = if hive.machine_id.is_empty() || hive.machine_id == id {
                hive.sessions.get(session)
            } else {
                hive.machines
                    .iter()
                    .find(|m| m.id == id)
                    .and_then(|m| m.sessions.get(session))
            };
            here.map(|s| (name, s.saved_at))
        })
        .collect();
    if let Some(active) = &active
        && holding.iter().any(|(name, _)| name == active)
    {
        return Some(active.clone());
    }
    holding
        .into_iter()
        .max_by_key(|(_, saved_at)| *saved_at)
        .map(|(name, _)| name)
        .or(active)
}

/// The hive the user works in on this machine: set by switching to a hive
/// and by saving one, saved again before the next switch.
pub fn active_hive() -> Option<String> {
    let text = fs::read_to_string(saves_dir().ok()?.join(".active")).ok()?;
    let name = text.trim();
    (crate::protocol::valid_session_name(name) && name != LAST).then(|| name.to_owned())
}

/// Remembers `name` as the active hive, or none.
pub fn set_active_hive(name: Option<&str>) -> Result<()> {
    let path = saves_dir()?.join(".active");
    match name.filter(|&n| n != LAST) {
        Some(name) => write(&path, name),
        None => match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        },
    }
}

/// A hive as its menu lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiveInfo {
    pub name: String,
    pub sessions: Vec<String>,
    /// The other machines' sessions, as `machine:session`.
    pub elsewhere: Vec<String>,
    /// When its newest session was saved, in seconds since 1970.
    pub saved_at: u64,
}

/// Every hive, `last` first, then by name. Files that cannot be read are
/// left out.
pub fn hive_infos() -> Vec<HiveInfo> {
    let mut infos: Vec<HiveInfo> = saves()
        .into_iter()
        .filter_map(|name| {
            let hive = load_hive(&name).ok()??;
            Some(HiveInfo {
                saved_at: hive
                    .sessions
                    .values()
                    .map(|s| s.saved_at)
                    .max()
                    .unwrap_or(0),
                elsewhere: hive
                    .machines
                    .iter()
                    .flat_map(|m| m.sessions.keys().map(move |s| format!("{}:{s}", m.name)))
                    .collect(),
                sessions: hive.sessions.into_keys().collect(),
                name,
            })
        })
        .collect();
    infos.sort_by_key(|info| (info.name != LAST, info.name.clone()));
    infos
}

/// When a hive was saved: its newest session, on any machine.
pub fn hive_time(hive: &Hive) -> u64 {
    hive.sessions
        .values()
        .chain(hive.machines.iter().flat_map(|m| m.sessions.values()))
        .map(|s| s.saved_at)
        .max()
        .unwrap_or(0)
}

/// The hives to share with other machines, by name: all but `last`, which
/// every machine keeps of its own ended sessions.
pub fn shared_hives() -> BTreeMap<String, Hive> {
    saves()
        .into_iter()
        .filter(|name| name != LAST)
        .filter_map(|name| Some((name.clone(), load_hive(&name).ok()??)))
        .collect()
}

/// Takes in hives from another machine, each only if it is newer than the
/// one here of that name. Returns the names taken.
///
/// Their sessions stay started for the panes that `may` allows, else only for
/// the one this machine has noted itself, in the session or in the hive that
/// is replaced: brought back here, that pane gets their reports.
pub fn import_hives(
    hives: BTreeMap<String, Hive>,
    may: impl Fn(&str) -> bool,
) -> Result<Vec<String>> {
    let mut taken = Vec::new();
    // Asked for once it is needed: the sessions have to answer.
    let own = std::cell::LazyCell::new(crate::client::started_for_whom);
    for (name, mut hive) in hives {
        // In any spelling: on macOS it is the same file.
        if name.eq_ignore_ascii_case(LAST) {
            continue;
        }
        let before = load_hive(&name)?;
        let newer = before
            .as_ref()
            .is_none_or(|before| hive_time(&hive) > hive_time(before));
        if newer {
            let before = before.map_or_default(crate::client::hive_machines);
            let mut machines = crate::client::hive_machines(hive.clone());
            for machine in &mut machines {
                let is_here = crate::client::is_this_machine(machine);
                let replaced = before.iter().find(|b| b.is_same(machine));
                for (session, saved) in &mut machine.sessions {
                    let noted_here = |by: &str| {
                        is_here && own.get(session).is_some_and(|own| own == by)
                            || replaced
                                .and_then(|before| before.sessions.get(session)?.layout.by.as_ref())
                                .is_some_and(|before| before == by)
                    };
                    let by = saved.layout.by.take();
                    saved.layout.by = by.filter(|by| may(by) || noted_here(by));
                }
            }
            hive.sessions = machines.remove(0).sessions;
            hive.machines = machines;
            write_hive(&name, &hive)?;
            taken.push(name);
        }
    }
    Ok(taken)
}

pub fn delete_hive(name: &str) -> Result<()> {
    let path = save_path(name)?;
    fs::remove_file(&path).with_context(|| format!("there is no hive called {name}"))?;
    if active_hive().as_deref() == Some(name) {
        set_active_hive(None)?;
    }
    Ok(())
}

/// Renames hive `old` to `name`, never over another hive.
pub fn rename_hive(old: &str, name: &str) -> Result<()> {
    let from = save_path(old)?;
    let to = save_path(name)?;
    if to.exists() {
        bail!("there is a hive called {name} already");
    }
    fs::rename(&from, &to).with_context(|| format!("there is no hive called {old}"))?;
    if active_hive().as_deref() == Some(old) {
        set_active_hive(Some(name))?;
    }
    Ok(())
}

/// The save files by name.
pub fn saves() -> Vec<String> {
    let Ok(entries) = saves_dir().and_then(|dir| Ok(fs::read_dir(dir)?)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.strip_suffix(".json")?.to_owned();
            // The archive lives here too, as a dot file.
            (!name.starts_with('.')).then_some(name)
        })
        .collect();
    names.sort();
    names
}

/// Seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn to_json(saved: &Saved) -> Result<String> {
    Ok(serde_json::to_string_pretty(saved)?)
}

/// Writes `json` to `path` through a temporary file, so a crash while
/// writing never leaves half a file.
pub fn write(path: &Path, json: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // For this account alone, as the history is (`write_scrollback`): it
    // holds the panes' notes and commands. A file left over keeps its
    // mode through `truncate`, so that is set as well.
    let tmp = path.with_extension("tmp");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(json.as_bytes())?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// The saved session, `None` if there is none. A file that cannot be read
/// is an error, the caller starts fresh.
pub fn load(path: &Path) -> Result<Option<Saved>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let saved: Saved =
        serde_json::from_str(&text).with_context(|| format!("cannot read {}", path.display()))?;
    if saved.version != VERSION {
        bail!("{} is from another imkr version", path.display());
    }
    Ok(Some(saved))
}

pub fn remove(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Where the panes' history of the sessions is kept, next to their state
/// files (`state` is one of them): one folder per session id, one text file
/// per pane. It outlives the state file: a session closed on purpose, or set
/// aside into the archive, comes back with its history, also under another
/// name (#1984).
pub fn scrollback_root(state: &Path) -> PathBuf {
    state
        .parent()
        .map_or_else(|| PathBuf::from("scrollback"), |dir| dir.join("scrollback"))
}

/// The history folder of session `id`, next to the state file `state`.
/// None for an id that is no plain word (letters, digits, - and _), which
/// could point out of the folder.
pub fn scrollback_dir(state: &Path, id: &str) -> Option<PathBuf> {
    crate::protocol::valid_session_name(id).then(|| scrollback_root(state).join(id))
}

/// Where imkr up to 0.21.221 kept the history of the session saved at
/// `state`: by its name, which a namesake took over (#1984).
fn legacy_scrollback_dir(state: &Path) -> PathBuf {
    state.with_extension("scrollback")
}

/// Keeps `text`, pane `pane`'s history in session `id`, readable by the
/// user only: it holds whatever ran in the terminal.
pub fn write_scrollback(state: &Path, id: &str, pane: PaneId, text: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = scrollback_dir(state, id).with_context(|| format!("{id:?} is no session id"))?;
    private_dirs(&dir)?;
    let tmp = dir.join(format!("{pane}.tmp"));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(text.as_bytes())?;
    fs::rename(&tmp, dir.join(format!("{pane}.txt")))?;
    Ok(())
}

/// Makes `dir` and the folders up to it that are missing, for the user only.
fn private_dirs(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Pane `pane`'s history in session `id` kept by `write_scrollback`, if any.
pub fn read_scrollback(state: &Path, id: &str, pane: PaneId) -> Option<String> {
    fs::read_to_string(scrollback_dir(state, id)?.join(format!("{pane}.txt"))).ok()
}

/// Drops what is kept by session id beside the state file `state`: the
/// history of session `id` and its mail.
fn forget_kept(state: &Path, id: &str) -> Result<()> {
    prune_scrollback(state, id, &[]);
    crate::mailstore::forget(state, id)
}

/// Drops the history of every pane of session `id` but `keep`, all of it
/// when `keep` is empty. No other session's.
pub fn prune_scrollback(state: &Path, id: &str, keep: &[PaneId]) {
    let Some(dir) = scrollback_dir(state, id) else {
        return;
    };
    prune_dir(&dir, keep);
}

fn prune_dir(dir: &Path, keep: &[PaneId]) {
    if keep.is_empty() {
        let _ = fs::remove_dir_all(dir);
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let pane = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<PaneId>().ok());
        if !pane.is_some_and(|pane| keep.contains(&pane)) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Moves the history an older imkr kept under the name of the session saved
/// at `state` to session `id`. File by file, each with a rename: a file is
/// only ever moved, never copied or deleted, so two servers doing it at once
/// lose nothing, and doing it again does nothing. A file already there is
/// replaced: the one under the name is newer, an older server wrote it after
/// a first move. The folder under the name goes once it is empty.
pub fn adopt_legacy_scrollback(state: &Path, id: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let legacy = legacy_scrollback_dir(state);
    let entries = match fs::read_dir(&legacy) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let dir = scrollback_dir(state, id).with_context(|| format!("{id:?} is no session id"))?;
    private_dirs(&dir)?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        // Only a pane's history: not a file an older server writes now.
        if Path::new(&name).extension().is_none_or(|e| e != "txt") {
            continue;
        }
        let (from, to) = (entry.path(), dir.join(&name));
        match fs::rename(&from, &to) {
            // For the user only, whatever an older imkr left it as.
            Ok(()) => fs::set_permissions(&to, fs::Permissions::from_mode(0o600))?,
            // Another server moved it meanwhile. Linux says so with ENOENT;
            // macOS can say EINVAL when the other rename lands between its
            // lookup of the file and the move, so ask the folder, not errno.
            Err(_) if moved_away(&from) => {}
            Err(e) => return Err(e.into()),
        }
    }
    // Only when empty: what is left was not ours to take.
    let _ = fs::remove_dir(&legacy);
    Ok(())
}

/// Whether nothing is at `path` any more.
fn moved_away(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Moves the history kept under name `name` by an older imkr, next to the
/// state file `state`, to the session it belongs to: the one that ran under
/// the name last. That is the one in the state file, else the one closed
/// under it in the hive `last`, else the newest of the name in the archive
/// (an older imkr wiped it when it set a session aside, and left it when a
/// session fell out of `last`). Left where it is when the state file holds
/// a session from before ids: its restore takes it. Called before a state
/// file is written from `last` or the archive, which would make the history
/// that session's.
pub fn migrate_scrollback(state: &Path, name: &str) {
    if !legacy_scrollback_dir(state).exists() {
        return;
    }
    let owner = match load(state) {
        Ok(Some(saved)) => saved.id,
        _ => match load_hive(LAST).ok().flatten().map(|h| h.sessions) {
            Some(mut sessions) if sessions.contains_key(name) => {
                sessions.remove(name).and_then(|s| s.layout.id)
            }
            _ => archived()
                .into_iter()
                .find(|a| a.name == name)
                .map(|a| a.id()),
        },
    };
    if let Some(owner) = owner
        && let Err(e) = adopt_legacy_scrollback(state, &owner)
    {
        eprintln!("could not move the history of {name} to {owner}: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new file of imkr's own beside the layouts has to be refused as a
    /// session's name as well (#2110).
    #[test]
    fn every_json_file_named_in_the_source_is_known() {
        // In folders of their own, or not in the state folder at all;
        // `state` and `upgrade` follow the name of a socket.
        let elsewhere = [
            "auth",
            "bees",
            "composer",
            "connection",
            "hooks",
            "ids",
            "layouts",
            "former-names",
            "names",
            "package",
            "places",
            "register",
            "settings",
            "sources",
            "state",
            "tried",
            "upgrade",
            "usage",
            "used-up",
        ];
        let mut folders = vec![PathBuf::from("src")];
        let mut found = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = fs::read_to_string(&path).unwrap();
                    let code = text.split("mod tests {").next().unwrap();
                    found.extend(code.split('"').filter_map(|word| {
                        let name = word.strip_suffix(".json")?;
                        crate::protocol::valid_session_name(name).then(|| name.to_owned())
                    }));
                }
            }
        }
        assert!(found.iter().any(|name| name == "contacts"), "{found:?}");
        found.retain(|name| !kept_name(name) && !elsewhere.contains(&name.as_str()));
        assert!(found.is_empty(), "{found:?}");
    }

    /// Renamed rusty-claw → nanobee: kept layouts started for one of its
    /// panes follow, a stopped session's file keeps when it stopped, and a
    /// running session's file and others' parents stay.
    #[test]
    fn kept_layouts_follow_a_rename() {
        let dir = std::env::temp_dir().join(format!("imkr-follow-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (state, saves) = (dir.join("state"), dir.join("saves"));
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&saves).unwrap();
        let put = |path: &Path, saved: &Saved| write(path, &to_json(saved).unwrap()).unwrap();
        put(&state.join("stopped.json"), &tests_by("here:rusty-claw/0"));
        put(&state.join("running.json"), &tests_by("here:rusty-claw/0"));
        put(&state.join("other.json"), &tests_by("laptop:rusty-claw/0"));
        put(&state.join("session.json"), &tests_by(""));
        let stopped_at =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        fs::File::options()
            .write(true)
            .open(state.join("stopped.json"))
            .unwrap()
            .set_modified(stopped_at)
            .unwrap();
        let session = |by: &str| HiveSession {
            saved_at: 1,
            layout: tests_by(by),
        };
        let mut hive = Hive::default();
        hive.sessions
            .insert("closed".into(), session("here:rusty-claw/2"));
        hive.sessions.insert("mine".into(), session("here:imkr/0"));
        fs::write(
            saves.join("last.json"),
            serde_json::to_string(&hive).unwrap(),
        )
        .unwrap();
        let archived = vec![Archived {
            name: "old".into(),
            hive: None,
            saved_at: 1,
            layout: tests_by("here:rusty-claw/1"),
        }];
        fs::write(
            saves.join(".archive.json"),
            serde_json::to_string(&archived).unwrap(),
        )
        .unwrap();

        let rename = |by: &str| by.replace("here:rusty-claw/", "here:nanobee/");
        let changed = follow_rename_in(&state, &saves, rename, &["running".to_owned()]);

        let by_of = |file: &str| load(&state.join(file)).unwrap().unwrap().by;
        assert_eq!(by_of("stopped.json").as_deref(), Some("here:nanobee/0"));
        assert_eq!(by_of("running.json").as_deref(), Some("here:rusty-claw/0"));
        assert_eq!(by_of("other.json").as_deref(), Some("laptop:rusty-claw/0"));
        assert_eq!(by_of("session.json"), None);
        let modified = fs::metadata(state.join("stopped.json"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(modified, stopped_at);
        let hive: Hive =
            serde_json::from_str(&fs::read_to_string(saves.join("last.json")).unwrap()).unwrap();
        assert_eq!(
            hive.sessions["closed"].layout.by.as_deref(),
            Some("here:nanobee/2")
        );
        assert_eq!(
            hive.sessions["mine"].layout.by.as_deref(),
            Some("here:imkr/0")
        );
        let archived: Vec<Archived> =
            serde_json::from_str(&fs::read_to_string(saves.join(".archive.json")).unwrap())
                .unwrap();
        assert_eq!(archived[0].layout.by.as_deref(), Some("here:nanobee/1"));
        assert_eq!(changed, 3);
        let _ = fs::remove_dir_all(&dir);
    }

    /// A layout started for `by`, for nobody when empty.
    fn tests_by(by: &str) -> Saved {
        let mut saved = Saved::new(1, BTreeMap::new(), BTreeMap::new());
        saved.by = Some(by.to_owned()).filter(|by| !by.is_empty());
        saved
    }
    use crate::layout::Axis;
    use ratatui::layout::Rect;

    /// The width and the session view share one file: writing either
    /// keeps the other, and each still reads when the other was never set.
    #[test]
    fn the_sidebars_width_and_session_view_keep_each_other() {
        use crate::config::SessionsView;
        let dir = crate::testdir::root().join("sidebar-file-shared");
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("sidebar.toml");
        let width = SidebarWidth {
            width: 44,
            config_width: 38,
        };
        let view = SidebarSessions {
            sessions: SessionsView::Here,
            config_sessions: SessionsView::All,
        };
        width.save(&path).unwrap();
        assert_eq!(SidebarSessions::load(&path), None);
        view.save(&path).unwrap();
        assert_eq!(SidebarWidth::load(&path), Some(width), "the width stays");
        assert_eq!(SidebarSessions::load(&path), Some(view));
        let wider = SidebarWidth { width: 50, ..width };
        wider.save(&path).unwrap();
        assert_eq!(SidebarSessions::load(&path), Some(view), "the view stays");
        assert_eq!(SidebarWidth::load(&path), Some(wider));
        // Set by hand under "all": the config saying "here" since wins.
        assert_eq!(
            SidebarSessions::over(Some(view), SessionsView::All),
            SessionsView::Here
        );
        let back = SidebarSessions {
            sessions: SessionsView::All,
            config_sessions: SessionsView::All,
        };
        assert_eq!(
            SidebarSessions::over(Some(back), SessionsView::Here),
            SessionsView::Here
        );
        assert_eq!(
            SidebarSessions::over(None, SessionsView::All),
            SessionsView::All
        );
        // A file that is no TOML is written anew.
        fs::write(&path, "not = [toml").unwrap();
        view.save(&path).unwrap();
        assert_eq!(SidebarSessions::load(&path), Some(view));
    }

    fn sample() -> Saved {
        let mut one = Workspace::new(0);
        one.split(Axis::Row, 1);
        one.add_float(2, Rect::new(0, 0, 100, 40));
        let workspaces = BTreeMap::from([(1, one), (3, Workspace::new(5))]);
        let panes = BTreeMap::from([
            (
                0,
                SavedPane {
                    cwd: Some("/tmp".into()),
                    ..Default::default()
                },
            ),
            (
                1,
                SavedPane {
                    cwd: Some("/home".into()),
                    agent: Some("claude".into()),
                    session: Some("0b8a-42".into()),
                    name: Some("backend".into()),
                    command: None,
                    idle_since: Some(1_790_000_000),
                    accounts: BTreeMap::from([("claude".into(), "privat".into())]),
                    notes: vec![Note {
                        text: "ask about the login tests".into(),
                        sent: false,
                    }],
                },
            ),
            (2, SavedPane::default()),
            (5, SavedPane::default()),
        ]);
        Saved::new(3, workspaces, panes)
    }

    /// The "later" mark is kept with the layout, so a restart, an update and
    /// a revive bring it back; a layout from before has none.
    #[test]
    fn the_later_mark_is_kept_with_the_layout() {
        let mut saved = sample();
        let before = to_json(&saved).unwrap();
        assert!(!before.contains("later"), "{before}");
        let old: Saved = serde_json::from_str(&before).unwrap();
        assert_eq!(old.later, None);
        saved.later = Some(crate::protocol::Later {
            at: 1_790_000_000,
            by: "pixel".into(),
        });
        let back: Saved = serde_json::from_str(&to_json(&saved).unwrap()).unwrap();
        assert_eq!(back.later, saved.later);
    }

    #[test]
    fn survives_a_round_trip_through_a_file() {
        let dir = crate::testdir::root().join(format!("imkr-test-{}", std::process::id()));
        let path = dir.join("session.json");
        let saved = sample();
        write(&path, &to_json(&saved).unwrap()).unwrap();
        assert_eq!(load(&path).unwrap(), Some(saved));
        remove(&path);
        assert_eq!(load(&path).unwrap(), None);
        let _ = fs::remove_dir(dir);
    }

    #[test]
    fn restored_layout_keeps_its_panes() {
        let saved = sample();
        let text = to_json(&saved).unwrap();
        let back: Saved = serde_json::from_str(&text).unwrap();
        assert_eq!(back.workspaces[&1].panes(), vec![0, 1, 2]);
        assert!(back.workspaces[&1].is_floating(2));
        assert_eq!(back.active, 3);
    }

    #[test]
    fn only_known_agents_with_clean_session_ids_resume() {
        let claude = |session: &str| SavedPane {
            agent: Some("claude".into()),
            session: Some(session.into()),
            ..Default::default()
        };
        let commands = crate::config::Config::default().resume_commands();
        assert_eq!(
            claude("9f1c-77ab").resume_command(&commands).as_deref(),
            Some("claude --resume 9f1c-77ab")
        );
        assert_eq!(claude("x; rm -rf ~").resume_command(&commands), None);
        assert_eq!(claude("").resume_command(&commands), None);
        // Agents without session ids continue their last conversation.
        let aider = SavedPane {
            agent: Some("aider".into()),
            ..Default::default()
        };
        assert_eq!(
            aider.resume_command(&commands).as_deref(),
            Some("aider --restore-chat-history")
        );
        let kilo = SavedPane {
            agent: Some("kilo".into()),
            ..Default::default()
        };
        assert_eq!(kilo.resume_command(&commands), None); // pi with the session its extension reported.
        let pi = SavedPane {
            agent: Some("pi".into()),
            session: Some("0b5c9f2e-1111".into()),
            ..Default::default()
        };
        assert_eq!(
            pi.resume_command(&commands).as_deref(),
            Some("pi --session 0b5c9f2e-1111")
        );
    }

    #[test]
    fn last_keeps_the_newest_ten() {
        let mut hive = Hive::default();
        for i in 1..=12u64 {
            hive.sessions.insert(
                format!("s{i:02}"),
                HiveSession {
                    saved_at: i,
                    layout: sample(),
                },
            );
        }
        keep_newest(&mut hive, LAST_KEEPS);
        assert_eq!(hive.sessions.len(), 10);
        assert!(!hive.sessions.contains_key("s01") && !hive.sessions.contains_key("s02"));
        assert!(hive.sessions.contains_key("s03") && hive.sessions.contains_key("s12"));
    }

    #[test]
    fn hives_collect_sessions_and_are_managed() {
        let dir = crate::testdir::root().join(format!("imkr-saves-{}", std::process::id()));
        // SAFETY: the only test that sets IMKR_STATE and XDG_STATE_HOME; the
        // latter keeps the state files `revive` writes out of the real one.
        unsafe { std::env::set_var("IMKR_STATE", dir.join("state.json")) };
        // SAFETY: test only: these variables are read by this test's code alone.
        unsafe { std::env::set_var("XDG_STATE_HOME", dir.join("xdg")) };
        keep_in_last("work", sample()).unwrap();
        keep_in_last("play", Saved::new(1, BTreeMap::new(), BTreeMap::new())).unwrap();
        keep_in_last("work", sample()).unwrap();
        let hive = load_hive(LAST).unwrap().unwrap();
        assert_eq!(hive.sessions.keys().collect::<Vec<_>>(), ["play", "work"]);
        assert_eq!(hive.sessions["work"].layout, sample());
        assert_eq!(saves(), ["last"]);
        assert!(save_path("../evil").is_err());

        // Hives are listed with `last` first, renamed and deleted.
        let mut hive = Hive::default();
        hive.sessions.insert(
            "api".into(),
            HiveSession {
                saved_at: 7,
                layout: sample(),
            },
        );
        write_hive("alpha", &hive).unwrap();
        let infos = hive_infos();
        let names: Vec<&str> = infos.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["last", "alpha"]);
        assert_eq!(infos[1].sessions, ["api"]);
        assert_eq!(infos[1].saved_at, 7);
        assert!(rename_hive("alpha", "last").is_err());
        rename_hive("alpha", "beta").unwrap();
        delete_hive("beta").unwrap();
        assert!(delete_hive("beta").is_err());
        assert_eq!(saves(), ["last"]);

        // The active hive follows renames and goes with its hive.
        write_hive("alpha", &Hive::default()).unwrap();
        set_active_hive(Some("alpha")).unwrap();
        assert_eq!(active_hive().as_deref(), Some("alpha"));
        rename_hive("alpha", "kunde").unwrap();
        assert_eq!(active_hive().as_deref(), Some("kunde"));
        set_active_hive(Some(LAST)).unwrap();
        assert_eq!(active_hive(), None, "`last` is never the active hive");
        set_active_hive(Some("kunde")).unwrap();

        // What falls out of `last` goes into the archive with its hive,
        // never away, and comes back from there.
        for i in 0..LAST_KEEPS + 2 {
            keep_in_last(&format!("s{i:02}"), sample()).unwrap();
        }
        let last = load_hive(LAST).unwrap().unwrap();
        assert_eq!(last.sessions.len(), LAST_KEEPS);
        let archived = archived();
        assert_eq!(archived.len(), 4);
        // Nothing is lost: every session is in `last` or in the archive.
        let mut all: Vec<String> = last.sessions.keys().cloned().collect();
        all.extend(archived.iter().map(|a| a.name.clone()));
        all.sort();
        let mut expected: Vec<String> = (0..LAST_KEEPS + 2).map(|i| format!("s{i:02}")).collect();
        expected.extend(["play".to_owned(), "work".to_owned()]);
        expected.sort();
        assert_eq!(all, expected);
        // Each carries the hive it ended in: none before one was active.
        for entry in &archived {
            let hive = entry.name.starts_with('s').then(|| "kunde".to_owned());
            assert_eq!(entry.hive, hive, "{}", entry.name);
        }
        assert_eq!(saves(), ["kunde", "last"], "the archive is no hive");
        // Saved over the contacts by an older imkr (#2110), and closed before
        // that with an older layout: the newer one comes back, under a name
        // whose file is not there, be it a broken one.
        let put = |name: &str, text: &str| write(&file_of(name).unwrap(), text).unwrap();
        let mut newer = sample();
        newer.id = Some("one".into());
        let mut older = newer.clone();
        newer.by = Some("here:newer/0".into());
        older.by = Some("here:older/0".into());
        put("contacts", &to_json(&newer).unwrap());
        put("contacts-2", "broken");
        let mut hive = load_hive(LAST).unwrap().unwrap();
        let closed = HiveSession {
            saved_at: 7,
            layout: older,
        };
        hive.sessions.insert("contacts".into(), closed);
        write_hive(LAST, &hive).unwrap();
        assert_eq!(
            own_over_kept("contacts", "one"),
            file_of("contacts").ok(),
            "renamed, it takes its file along"
        );
        assert_eq!(own_over_kept("contacts", "another"), None);
        assert_eq!(rename_refused("contacts").unwrap(), "contacts-3");
        let back = file_of("contacts-3").unwrap();
        assert_eq!(load(&back).unwrap().unwrap().by, newer.by);
        assert!(!file_of("contacts").unwrap().exists());
        assert!(load(&file_of("contacts-2").unwrap()).is_err());
        // Only in the archive, where the newest of the name is meant.
        let old = |id: &str, saved_at| {
            let mut layout = sample();
            layout.id = Some(id.into());
            Archived {
                name: "marks".into(),
                hive: None,
                saved_at,
                layout,
            }
        };
        archive(vec![old("newest", 9), old("oldest", 8)]).unwrap();
        assert_eq!(rename_refused("marks").unwrap(), "marks-2");
        let back = load(&file_of("marks-2").unwrap()).unwrap().unwrap();
        assert_eq!(back.id.as_deref(), Some("newest"));
        assert!(forget_archived("oldest").unwrap());
        // A hive's session comes back under the name it has here already.
        assert_eq!(name_for_refused("marks", "newest", &[]), "marks-2");
        assert_eq!(name_for_refused("marks", "another", &[]), "marks-3");
        // One of that id the user calls otherwise is none of the hive's.
        for name in ["work-2", "marks-old"] {
            fs::copy(file_of("marks-2").unwrap(), file_of(name).unwrap()).unwrap();
        }
        fs::rename(file_of("marks-2").unwrap(), dir.join("away")).unwrap();
        assert_eq!(name_for_refused("marks", "newest", &[]), "marks-2");
        fs::rename(dir.join("away"), file_of("marks-2").unwrap()).unwrap();
        for name in ["work-2", "marks-old"] {
            fs::remove_file(file_of(name).unwrap()).unwrap();
        }
        fs::rename(file_of("marks-2").unwrap(), file_of("marks-3").unwrap()).unwrap();
        assert_eq!(name_for_refused("marks", "newest", &[]), "marks-3");
        assert_eq!(name_for_refused("marks", "another", &[]), "marks-2");
        fs::remove_file(file_of("marks-3").unwrap()).unwrap();
        // The default session's layout is none of a session `session`.
        put("default", &to_json(&newer).unwrap());
        assert!(layout_over_kept("session").is_none() && rename_refused("session").is_err());
        for name in ["contacts-2", "contacts-3", "default"] {
            fs::remove_file(file_of(name).unwrap()).unwrap();
        }

        let back = archived[0].name.clone();
        let path = path_for(&back).unwrap();
        revive(&back).unwrap();
        assert!(path.exists());
        assert!(!self::archived().iter().any(|a| a.name == back));
        fs::remove_file(&path).unwrap();
        let gone = archived[1].name.clone();
        assert!(forget(&gone).unwrap());
        assert!(!self::archived().iter().any(|a| a.name == gone));
        // Another machine's archive is kept here, apart from this one's.
        let theirs = Archived {
            name: "api".into(),
            hive: Some("kunde".into()),
            saved_at: 5,
            layout: sample(),
        };
        store_replica("coding.machine", vec![theirs.clone()]).unwrap();
        let replicas = replicas();
        assert_eq!(replicas.len(), 1);
        assert_eq!(replicas[0].host, "coding.machine");
        assert_eq!(replicas[0].sessions, std::slice::from_ref(&theirs));
        assert!(!self::archived().iter().any(|a| a.name == "api"));
        assert!(!saves().iter().any(|s| s.starts_with('.')), "{:?}", saves());
        drop_from_replica("coding.machine", "api").unwrap();
        let replicas = self::replicas();
        assert!(
            replicas[0].sessions.is_empty(),
            "{:?}",
            replicas[0].sessions
        );
        // Started here while that machine was off: noted until it dropped it.
        note_taken("coding.machine", &theirs).unwrap();
        assert_eq!(taken().len(), 1);
        clear_taken(&taken()[0]).unwrap();
        let got = taken();
        assert!(got.is_empty(), "{got:?}");
        // Only the very entry leaves an archive, not one ended later.
        let first = self::archived()[0].clone();
        let state = path_for(crate::protocol::DEFAULT_SESSION).unwrap();
        let mail = state.with_file_name("mail");
        crate::platform::private_dir(&mail).unwrap();
        let mail = mail.join(format!("{}.json", first.id()));
        fs::write(&mail, "{}").unwrap();
        assert!(!drop_archived(&first.name, first.saved_at + 1).unwrap());
        assert!(mail.exists());
        assert!(drop_archived(&first.name, first.saved_at).unwrap());
        assert!(!mail.exists(), "its mail would never leave");
        assert!(!self::archived().contains(&first));
        delete_hive("kunde").unwrap();
        assert_eq!(active_hive(), None);

        // A name is free again: a new session under it sets the
        // old ones aside into the archive, from where each comes back by id.
        let mut stopped = sample();
        stopped.id = Some("aaaaaaaaaaaa".into());
        write(&path_for("api").unwrap(), &to_json(&stopped).unwrap()).unwrap();
        let mut closed = sample();
        closed.id = Some("bbbbbbbbbbbb".into());
        // An empty `last`: full, it would push one saved in the same second
        // straight on into the archive.
        write_hive(LAST, &Hive::default()).unwrap();
        keep_in_last("api", closed.clone()).unwrap();
        let moved = set_aside("api").unwrap();
        assert_eq!(moved, ["aaaaaaaaaaaa", "bbbbbbbbbbbb"]);
        assert!(!path_for("api").unwrap().exists(), "the name is free");
        assert!(
            !load_hive(LAST)
                .unwrap()
                .unwrap()
                .sessions
                .contains_key("api")
        );
        assert!(
            set_aside("api").unwrap().is_empty(),
            "nothing left to set aside"
        );
        let both: Vec<String> = self::archived()
            .iter()
            .filter(|a| a.name == "api")
            .map(Archived::id)
            .collect();
        assert_eq!(both.len(), 2, "two sessions of one name, both kept");
        // The one picked comes back, under the name asked for; the other stays.
        revive_archived("aaaaaaaaaaaa", "api-2").unwrap();
        let back = load(&path_for("api-2").unwrap()).unwrap().unwrap();
        assert_eq!(back.id.as_deref(), Some("aaaaaaaaaaaa"));
        assert!(archived_by_id("aaaaaaaaaaaa").is_none());
        assert!(archived_by_id("bbbbbbbbbbbb").is_some());
        assert!(
            revive_archived("aaaaaaaaaaaa", "api-3").is_err(),
            "gone already"
        );
        fs::remove_file(path_for("api-2").unwrap()).unwrap();
        assert!(forget_archived("bbbbbbbbbbbb").unwrap());
        assert!(!forget_archived("bbbbbbbbbbbb").unwrap());
        // A closed session brought back leaves `last` for good: ended again,
        // it is itself there, not next to an old copy.
        keep_in_last("web", closed.clone()).unwrap();
        revive("web").unwrap();
        assert!(
            !load_hive(LAST)
                .unwrap()
                .unwrap()
                .sessions
                .contains_key("web")
        );
        fs::remove_file(path_for("web").unwrap()).unwrap();

        // What a server starting under a name takes (#1983): from `last`
        // only. An archived one stays there, the name starts empty.
        let mut old = closed.clone();
        old.id = Some("cccccccccccc".into());
        keep_in_last("docs", old).unwrap();
        set_aside("docs").unwrap();
        let docs = path_for("docs").unwrap();
        assert!(!revive_closed("docs", &docs).unwrap());
        assert!(!docs.exists(), "an archived session came back on its own");
        assert!(archived_by_id("cccccccccccc").is_some());
        // A state file there already is the session's own: kept, and the
        // closed one stays in `last`.
        keep_in_last("web", closed.clone()).unwrap();
        let web = path_for("web").unwrap();
        write(&web, &to_json(&with_id(Some("dddddddddddd"))).unwrap()).unwrap();
        assert!(!revive_closed("web", &web).unwrap());
        assert_eq!(
            load(&web).unwrap().unwrap().id.as_deref(),
            Some("dddddddddddd")
        );
        assert!(
            load_hive(LAST)
                .unwrap()
                .unwrap()
                .sessions
                .contains_key("web")
        );
        fs::remove_file(&web).unwrap();
        // Closed: back into the path asked for, out of `last`.
        assert!(revive_closed("web", &web).unwrap());
        assert_eq!(load(&web).unwrap().unwrap().id, closed.id);
        fs::remove_file(&web).unwrap();

        // SAFETY: test only: these variables are read by this test's code alone.
        unsafe { std::env::remove_var("XDG_STATE_HOME") };
        // SAFETY: test only: these variables are read by this test's code alone.
        unsafe { std::env::remove_var("IMKR_STATE") };
        let _ = fs::remove_dir_all(dir);
    }

    fn with_id(id: Option<&str>) -> Saved {
        let mut saved = sample();
        saved.id = id.map(str::to_owned);
        saved
    }

    #[test]
    fn a_new_session_of_a_name_puts_the_old_one_into_the_archive() {
        // Ending a session used to overwrite whatever had its name
        // in `last`, so a new session of an old name lost the old one.
        let mut hive = Hive::default();
        let got = put_in_last(&mut hive, "api", with_id(Some("old")), None, 1);
        assert!(got.is_empty(), "{got:?}");
        let out = put_in_last(&mut hive, "api", with_id(Some("new")), None, 2);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].layout.id.as_deref(), Some("old"));
        assert_eq!(out[0].name, "api");
        assert_eq!(hive.sessions["api"].layout.id.as_deref(), Some("new"));
        // The same session ending again replaces itself.
        let got = put_in_last(&mut hive, "api", with_id(Some("new")), None, 3);
        assert!(got.is_empty(), "{got:?}");
        // Layouts from before ids go by name, as before.
        let mut old = Hive::default();
        put_in_last(&mut old, "web", with_id(None), None, 1);
        let got = put_in_last(&mut old, "web", with_id(None), None, 2);
        assert!(got.is_empty(), "{got:?}");
        // One from before and one with an id are not the same: kept.
        assert_eq!(
            put_in_last(&mut old, "web", with_id(Some("x")), None, 3).len(),
            1
        );
    }

    #[test]
    fn the_archive_keeps_several_sessions_of_one_name() {
        let entry = |id: Option<&str>, at: u64| Archived {
            name: "api".into(),
            hive: Some("kunde".into()),
            saved_at: at,
            layout: with_id(id),
        };
        let mut list = Vec::new();
        file_into(&mut list, vec![entry(Some("a"), 1), entry(Some("b"), 2)]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id(), "b", "newest first");
        // The same session again: the newer copy counts.
        file_into(&mut list, vec![entry(Some("a"), 3)]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].saved_at, 3);
        // Entries from before ids: one per name and hive, as before, and
        // picked by name and end time.
        file_into(&mut list, vec![entry(None, 4)]);
        file_into(&mut list, vec![entry(None, 5)]);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id(), "api-5");
    }

    #[test]
    fn session_ids_are_short_clean_and_differ() {
        let a = new_session_id();
        let b = new_session_id();
        assert_eq!(a.len(), 12);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(
            crate::protocol::valid_session_name(&a),
            "usable where a name goes"
        );
        assert_ne!(a, b);
        // Kept in the layout, and absent from layouts from before.
        let mut saved = sample();
        saved.id = Some(a.clone());
        let back: Saved = serde_json::from_str(&to_json(&saved).unwrap()).unwrap();
        assert_eq!(back.id, Some(a));
        let before: Saved = serde_json::from_str(&to_json(&sample()).unwrap()).unwrap();
        assert_eq!(before.id, None);
    }

    #[test]
    fn scrollback_is_kept_private_and_pruned_by_session_id() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::testdir::root().join(format!("imkr-scroll-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let state = dir.join("work.json");
        write_scrollback(&state, "aaaa", 1, "one\ntwo").unwrap();
        write_scrollback(&state, "aaaa", 2, "other").unwrap();
        // A namesake, another id: its own folder.
        write_scrollback(&state, "bbbb", 1, "namesake").unwrap();
        assert_eq!(
            read_scrollback(&state, "aaaa", 1).as_deref(),
            Some("one\ntwo")
        );
        assert_eq!(
            read_scrollback(&state, "bbbb", 1).as_deref(),
            Some("namesake")
        );
        let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let file = scrollback_dir(&state, "aaaa").unwrap().join("1.txt");
        assert_eq!(mode(file), 0o600);
        assert_eq!(mode(scrollback_dir(&state, "aaaa").unwrap()), 0o700);
        assert_eq!(mode(scrollback_root(&state)), 0o700);
        prune_scrollback(&state, "aaaa", &[2]);
        assert_eq!(read_scrollback(&state, "aaaa", 1), None);
        assert_eq!(read_scrollback(&state, "aaaa", 2).as_deref(), Some("other"));
        prune_scrollback(&state, "aaaa", &[]);
        assert!(!scrollback_dir(&state, "aaaa").unwrap().exists());
        assert_eq!(
            read_scrollback(&state, "bbbb", 1).as_deref(),
            Some("namesake")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_id_that_is_no_word_keeps_no_history() {
        let dir = crate::testdir::root().join(format!("imkr-scroll-bad-{}", std::process::id()));
        let state = dir.join("work.json");
        for id in ["../escape", "a/b", "", ".."] {
            assert!(scrollback_dir(&state, id).is_none(), "{id:?}");
            assert!(write_scrollback(&state, id, 0, "x").is_err(), "{id:?}");
            assert_eq!(read_scrollback(&state, id, 0), None);
        }
        assert!(!dir.join("escape").exists());
        let _ = fs::remove_dir_all(dir);
    }

    /// History as imkr up to 0.21.221 kept it, by name, for `state`.
    fn legacy(state: &Path, files: &[(&str, &str)]) {
        let dir = legacy_scrollback_dir(state);
        fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            fs::write(dir.join(name), text).unwrap();
        }
    }

    #[test]
    fn history_kept_by_name_moves_to_the_id_once_and_merges() {
        let dir = crate::testdir::root().join(format!("imkr-scroll-adopt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let state = dir.join("work.json");
        // Moved before; an older server wrote pane 0 again since.
        write_scrollback(&state, "aaaa", 0, "older").unwrap();
        legacy(&state, &[("0.txt", "newer"), ("1.txt", "pane one")]);
        adopt_legacy_scrollback(&state, "aaaa").unwrap();
        assert_eq!(read_scrollback(&state, "aaaa", 0).as_deref(), Some("newer"));
        assert_eq!(
            read_scrollback(&state, "aaaa", 1).as_deref(),
            Some("pane one")
        );
        assert!(!legacy_scrollback_dir(&state).exists());
        // Again: nothing there, nothing changes.
        adopt_legacy_scrollback(&state, "aaaa").unwrap();
        assert_eq!(read_scrollback(&state, "aaaa", 0).as_deref(), Some("newer"));
        // A file being written by an older server is not taken, and the
        // folder holding it stays.
        legacy(&state, &[("2.tmp", "half"), ("2.txt", "whole")]);
        adopt_legacy_scrollback(&state, "aaaa").unwrap();
        assert_eq!(read_scrollback(&state, "aaaa", 2).as_deref(), Some("whole"));
        assert_eq!(
            fs::read_to_string(legacy_scrollback_dir(&state).join("2.tmp")).unwrap(),
            "half"
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// Two servers starting at once (after a reboot) moving the same
    /// history: every file arrives once, none is lost or left half.
    #[test]
    fn history_moved_by_two_at_once_loses_nothing() {
        let dir = crate::testdir::root().join(format!("imkr-scroll-race-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let state = dir.join("work.json");
        for round in 0..20 {
            let files: Vec<(String, String)> = (0..50)
                .map(|pane| (format!("{pane}.txt"), format!("round {round} pane {pane}")))
                .collect();
            let refs: Vec<(&str, &str)> = files
                .iter()
                .map(|(n, t)| (n.as_str(), t.as_str()))
                .collect();
            legacy(&state, &refs);
            let barrier = std::sync::Barrier::new(4);
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        barrier.wait();
                        adopt_legacy_scrollback(&state, "aaaa").unwrap();
                    });
                }
            });
            for pane in 0..50 {
                assert_eq!(
                    read_scrollback(&state, "aaaa", pane),
                    Some(format!("round {round} pane {pane}")),
                    "round {round} pane {pane}"
                );
            }
            assert!(!legacy_scrollback_dir(&state).exists());
        }
        let _ = fs::remove_dir_all(dir);
    }

    /// A move that fails while the file is still there is an error, not
    /// taken for another server's move: the file stays where it was.
    #[test]
    fn history_that_cannot_move_is_an_error_and_stays() {
        let dir = crate::testdir::root().join(format!("imkr-scroll-stuck-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let state = dir.join("work.json");
        legacy(&state, &[("0.txt", "stuck")]);
        // A folder with something in it where the file would go.
        let blocker = scrollback_dir(&state, "aaaa").unwrap().join("0.txt");
        fs::create_dir_all(blocker.join("inside")).unwrap();
        assert!(adopt_legacy_scrollback(&state, "aaaa").is_err());
        assert_eq!(
            fs::read_to_string(legacy_scrollback_dir(&state).join("0.txt")).unwrap(),
            "stuck"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn history_kept_by_name_goes_to_the_session_of_the_state_file() {
        let dir = crate::testdir::root().join(format!("imkr-scroll-owner-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let state = dir.join("work.json");
        write(&state, &to_json(&with_id(Some("aaaa"))).unwrap()).unwrap();
        legacy(&state, &[("0.txt", "its own")]);
        migrate_scrollback(&state, "work");
        assert_eq!(
            read_scrollback(&state, "aaaa", 0).as_deref(),
            Some("its own")
        );
        assert!(!legacy_scrollback_dir(&state).exists());
        // From before ids: it stays for the restore, which gives the id.
        let old = dir.join("old.json");
        write(&old, &to_json(&with_id(None)).unwrap()).unwrap();
        legacy(&old, &[("0.txt", "before ids")]);
        // A name no `last` has: with no id in the state file it is asked.
        migrate_scrollback(&old, "imkr-unit-none-such-9f3c");
        assert!(legacy_scrollback_dir(&old).join("0.txt").exists());
        let _ = fs::remove_dir_all(dir);
    }
    /// A session's layout holds the notes of its panes and the commands
    /// they run: like its history, it is for the user's account alone,
    /// also when it is written over a file that was readable before.
    #[test]
    fn a_saved_layout_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::testdir::root().join("private-layout");
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("work.json");
        write(&path, "{}").unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(path.with_extension("tmp"), "left over").unwrap();
        fs::set_permissions(
            path.with_extension("tmp"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        write(&path, "{\"a\":1}").unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"a\":1}");
        let _ = fs::remove_dir_all(dir);
    }

    /// The state folder is for this account alone, made so or taken back
    /// to it: briefings, hosts and session ids lie next to the layouts.
    #[test]
    fn the_state_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::testdir::root().join("private-state");
        let _ = fs::remove_dir_all(&dir);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let state = dir.join("new/imkr");
        crate::platform::private_dir(&state).unwrap();
        assert_eq!(mode(&state), 0o700);
        let open = dir.join("open/imkr");
        fs::create_dir_all(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
        crate::platform::private_dir(&open).unwrap();
        assert_eq!(mode(&open), 0o700);
        let _ = fs::remove_dir_all(dir);
    }
}
