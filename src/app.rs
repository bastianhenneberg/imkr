//! The server's state and event loop. Pty output, client input and client
//! connections all come in over one channel, and after each batch of events
//! the screen is rendered for the attached client.

use crate::locks::Recover;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use ratatui::{Frame, Terminal, TerminalOptions, Viewport};

use crate::agent::{self, AgentState};
use crate::bindings::{self, Command, Menu};
use crate::config::{
    self, BarEdge, Bars, Config, Notifications, Placement, SETTINGS, Side, Spacing,
};
use crate::filetree::FileTree;
use crate::keys;
use crate::layout::{Axis, MIN_PANE_SIZE, PaneId};
use crate::menu;
use crate::pane::{Pane, Spawn};
use crate::persist::{self, Saved, SavedPane};
use crate::protocol::{self, Caps, ClientMsg, RenameTarget, Reply, Request, ServerMsg};
use crate::render::ScreenView;
use crate::sidebar::{self, state_style};
use crate::theme;
use crate::upgrade::{self, Handover};
use crate::workspace::Workspace;
use crate::{clipboard, mouse};

/// How long after a repeatable command (focus, resize) another arrow key
/// repeats it without pressing the prefix again. Same idea as tmux's
/// `repeat-time`.
const REPEAT_TIME: Duration = Duration::from_millis(600);

/// How often the server looks at agent states without other events.
const TICK: Duration = Duration::from_millis(500);
/// How long the session's name shows after a switch, see `draw_banner`.
const BANNER_FOR: Duration = Duration::from_millis(1200);
/// What `Ctrl+B S` shows for a machine that runs no session yet, in place
/// of the stand-in's name (#1362).
const NEW_SESSION_ENTRY: &str = "+ new session…";
/// The shortest time between two frames drawn for program output alone.
const FRAME: Duration = Duration::from_millis(8);
/// How often agents, hooks, git and files are looked at while busy.
const UPKEEP: Duration = Duration::from_millis(100);

/// Seconds since 1970.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Whether `event` comes from the user or a client, to be drawn at once.
fn is_input(event: &AppEvent) -> bool {
    !matches!(event, AppEvent::PtyOutput)
}

/// The screen size assumed until a client tells us its real one.
const DEFAULT_SCREEN: Rect = Rect::new(0, 0, 80, 24);

pub type ClientId = u64;

pub enum AppEvent {
    PtyOutput,
    PtyExited(PaneId),
    /// A program put something into the clipboard (OSC 52), for the
    /// terminal of the client.
    Clipboard(Vec<u8>),
    ClientConnected(UnixStream),
    ClientMsg(ClientId, ClientMsg),
    /// A window moved here from another session, with its ptys, or why it
    /// could not be read.
    MoveIn(
        ClientId,
        std::result::Result<(upgrade::MovedWindow, Vec<OwnedFd>), String>,
    ),
    ClientGone(ClientId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    /// The prefix was pressed, the next key is a command in this menu.
    Prefix(Menu),
    /// The which-key menu, its entries picked with the arrows: the menu
    /// and the entry chosen, see `bindings::pick_keys`.
    Pick(Menu, usize),
    /// A repeatable command just ran from this menu, its keys repeat without
    /// the prefix until the deadline.
    Repeat(Instant, Menu),
    /// A destructive action waits for the user to confirm it with `y`.
    Confirm(Action),
    /// The key reference is shown, scrolled down by this many lines. j/k
    /// scroll, any other key closes it.
    Help(u16),
    /// The quit menu is open with the given entry selected.
    Menu(usize),
    /// The settings menu is open with the given setting selected.
    Settings(usize),
    /// Scrolling and selecting with the keyboard, see `App::copy`.
    Copy,
    /// Typing a name, see `App::prompt`.
    Prompt,
    /// The sidebar has the keyboard, the given clickable row is selected.
    Sidebar(usize),
    /// The pane picker is open, see `App::picker`.
    Picker,
    /// The session switcher is open with the given entry selected.
    Sessions(usize),
    /// The hives menu is open with the given hive selected.
    Hives(usize),
    /// The agents' accounts, see `account_items`.
    Accounts(usize),
    /// The account to start an agent in, see `AgentStart`.
    AgentAccount(usize),
    /// A jump like flash.nvim's, see `Jump`.
    Jump,
    /// Choosing the session to move this window to, that entry selected.
    MoveTo(u8, usize),
    /// The list of every agent, here and elsewhere, that one selected.
    Agents(usize),
    /// The agents waiting for the user or done, that one selected, its
    /// question below with the answer typed so far (`App::inbox_answer`).
    Inbox(usize),
    /// Who hands work to whom, that row selected.
    Crew(usize),
    /// Choosing the machine for a new session, that one selected.
    NewSessionWhere(usize),
    /// Choosing the session, on any machine, for a new window.
    NewWindowWhere(usize),
    /// Choosing the template for the new session `App::new_session`.
    NewSessionTemplate(usize),
    /// The list of every window everywhere, that one selected.
    Windows(usize),
    /// The list of every pane everywhere, that one selected.
    Panes(usize),
    /// The marks, that one selected.
    Marks(usize),
    /// Reviewing the changes in `App::review`.
    Review,
    /// The notepad in `App::notepad` is open.
    Notes,
    /// The layouts for this window, that one selected.
    Layouts(usize),
    /// The menu of `App::context`, that item selected.
    Context(usize),
    /// What agents did since then (seconds since 1970), that one selected.
    Recap(u64, usize),
}

/// A pane's notepad while it is open (`Ctrl+B t`). The notes themselves
/// live in `Pane::notes`, so they are saved with the pane.
struct Notepad {
    pane: PaneId,
    /// The note selected with ↑↓; `None` while typing a new one.
    selected: Option<usize>,
    /// The line being typed.
    input: String,
}

/// A menu opened by a right click: where, and what it offers.
struct Context {
    area: Rect,
    title: String,
    items: Vec<(char, &'static str, Command)>,
}

/// A review open with `Ctrl+B v`: the diff, where the cursor is, the
/// notes so far, and the pane they go to.
struct Review {
    target: PaneId,
    root: PathBuf,
    lines: Vec<crate::review::Line>,
    cursor: usize,
    scroll: usize,
    notes: Vec<crate::review::Note>,
}

/// The pane picker: every pane in every workspace, filtered by what is
/// typed.
struct Picker {
    query: String,
    selected: usize,
    /// Everything, not only panes: the search of `Ctrl+B /`.
    global: bool,
    /// The hives, read once when it opens rather than on every frame.
    hives: Vec<persist::HiveInfo>,
}

/// Where an entry of the window or pane list leads.
#[derive(Clone)]
enum Spot {
    Window(u8),
    Pane(PaneId),
    /// A pane in another session, here or on another machine.
    Elsewhere(Place, PaneId),
}

/// A session in the session list before it becomes a line: where it is,
/// the hint, its agents by state, what it says when it does not run, how
/// long its agents are quiet (`App::quiet_for`), and who had it started
/// (`SessionInfo::by`, #9087).
type SessionEntry = (
    Place,
    String,
    BTreeMap<String, usize>,
    Option<String>,
    Option<u64>,
    Option<String>,
);

/// An agent in the agent list before it becomes a line: its state, how
/// long, where it leads, its label, its session and its machine.
type AgentEntry = (
    AgentState,
    Duration,
    AgentAt,
    String,
    String,
    Option<String>,
);

/// A pane in the pane list before it becomes a line: where it leads, its
/// label, its agent's state, the hint and its machine.
type PaneEntry = (Spot, String, Option<AgentState>, String, Option<String>);

/// A window in the window list, before it becomes a line.
struct WindowEntry {
    spot: Spot,
    number: u8,
    name: String,
    states: Vec<AgentState>,
    programs: Vec<String>,
    /// Where it is in its machine: `shown`, `this session` or the session.
    at: String,
    /// Its machine, the group it is listed under.
    group: Option<String>,
}

/// The key of entry `i` in a list: 1 to 9, then none.
fn list_key_char(i: usize) -> char {
    if i < 9 {
        char::from_digit(i as u32 + 1, 10).unwrap_or(' ')
    } else {
        ' '
    }
}

/// How many agents are in each state, in `protocol::SESSION_ORDER`: "◆1 ●2".
fn state_counts(states: &[AgentState]) -> String {
    protocol::SESSION_ORDER
        .into_iter()
        .filter_map(|state| {
            let n = states.iter().filter(|s| **s == state).count();
            (n > 0).then(|| format!("{}{n}", state.symbol()))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One thing found by the picker, and where Enter goes.
struct Found {
    /// What it is, e.g. `window`; empty in the pane picker.
    kind: &'static str,
    label: String,
    hint: String,
    style: Style,
    go: Go,
}

enum Go {
    Pane(PaneId),
    Window(u8),
    Place(Place),
    Agent(usize),
    Plugin(String),
    Hive(String),
    Mark(usize),
    Command(Command),
}

/// One pane in the picker.
struct PickerEntry {
    pane: PaneId,
    workspace: u8,
    label: String,
    state: Option<AgentState>,
    dir: String,
}

/// What a new session starts with, chosen after its name.
#[derive(Clone, PartialEq, Eq)]
enum NewStart {
    /// One shell.
    Shell,
    Template(crate::template::Template),
    /// An agent with the keeper skill, as `imkr keeper` starts it (#9291).
    Keeper,
}

/// A line of text being typed.
struct Prompt {
    purpose: PromptFor,
    text: String,
}

#[derive(Clone, PartialEq, Eq)]
enum PromptFor {
    Rename(RenameTarget),
    /// A new name for the session called this.
    RenameSession(String),
    /// Searching the copy mode's pane, down or up.
    Search {
        forward: bool,
    },
    /// The name of a session to start and switch to, on that machine
    /// (`None`: this one).
    NewSession(Option<String>),
    /// The directory session `Place` starts in, with what it starts with.
    SessionDir(Place, NewStart),
    /// The name to save the running sessions as a hive under.
    SaveHive,
    /// A new name for the hive called this.
    RenameHive(String),
    /// The session to move this window to.
    MoveWindow(u8),
    /// The branch of a new worktree window.
    Worktree,
    /// A note on the line under the review's cursor.
    ReviewNote,
    /// The name to save this window's layout as.
    SaveLayout,
    /// The name of a window just opened. Esc closes it again and goes back
    /// to the window it was opened from.
    NewWindow {
        window: u8,
        pane: PaneId,
        back: u8,
    },
}

/// A mouse drag in progress.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Drag {
    /// Moving a floating pane by its title bar, grabbed `dx` cells from its
    /// left edge.
    Move { id: PaneId, dx: u16 },
    /// Resizing a floating pane by its bottom right corner.
    Resize { id: PaneId },
    /// Selecting text.
    Select,
    /// Moving the divider between tiled panes at this path in the layout.
    Divider,
}

/// Selected text in a pane, from `anchor` to `head`, as (absolute row,
/// column) where row 0 is the oldest line of the pane's history.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Selection {
    pane: PaneId,
    anchor: (usize, u16),
    head: (usize, u16),
}

/// The copy mode cursor, in the same coordinates as a selection.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CopyCursor {
    pane: PaneId,
    pos: (usize, u16),
}

/// A jump like flash.nvim's (`Mode::Jump`): what is typed so far and the
/// matches on screen, each with its label.
#[derive(Clone, Debug, Default)]
struct Jump {
    query: String,
    targets: Vec<JumpTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JumpTarget {
    pane: PaneId,
    /// Absolute row and column, as `CopyCursor::pos`.
    pos: (usize, u16),
    /// Where it shows: the pane's view row.
    row: u16,
    label: Option<char>,
}

/// A move by words in copy mode, see `word_motion`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Word {
    Next,
    Back,
    End,
}

/// How many rows around the cursor a move by words looks at.
const WORD_ROWS: usize = 50;

/// Where a move by words lands in `rows` from `at` (row, column in
/// characters): the start of the next word, of this or the one before, or
/// the end of this or the next. Words are runs of anything but blanks.
fn word_motion(rows: &[String], at: (usize, usize), motion: Word) -> Option<(usize, usize)> {
    // Every cell as (row, col, is part of a word), a blank between rows.
    let mut cells: Vec<(usize, usize, bool)> = Vec::new();
    for (r, text) in rows.iter().enumerate() {
        for (c, ch) in text.chars().enumerate() {
            cells.push((r, c, !ch.is_whitespace()));
        }
        cells.push((r, text.chars().count(), false));
    }
    let here = cells
        .iter()
        .position(|&(r, c, _)| (r, c) >= at)
        .unwrap_or(cells.len().saturating_sub(1));
    let word = |i: usize| cells.get(i).is_some_and(|cell| cell.2);
    let found = match motion {
        Word::Next => (here + 1..cells.len()).find(|&i| word(i) && !word(i - 1)),
        Word::End => (here + 1..cells.len()).find(|&i| word(i) && !word(i + 1)),
        Word::Back => (0..here)
            .rev()
            .find(|&i| word(i) && (i == 0 || !word(i - 1))),
    }?;
    Some((cells[found].0, cells[found].1))
}

/// The keys labels are taken from, the easy ones first.
const JUMP_LABELS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// The entries of the quit menu, in order.
const MENU: [(char, MenuEntry); 3] = [
    ('d', MenuEntry::Detach),
    ('x', MenuEntry::ClosePane),
    ('Q', MenuEntry::EndSession),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuEntry {
    Detach,
    ClosePane,
    EndSession,
}

/// Actions that destroy something and are therefore confirmed first.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    ClosePane(PaneId),
    /// Close window n with every pane in it.
    CloseWorkspace(u8),
    KillServer,
    /// End the session named in `App::confirm_target`.
    EndSession,
    /// Forget the stopped or closed session named in `App::confirm_target`.
    ForgetSession,
    /// Delete the hive named in `App::confirm_target`.
    DeleteHive,
    /// Save the running sessions over the hive named in `App::confirm_target`.
    OverwriteHive,
    /// Switch to the hive named in `App::confirm_target`, ending the
    /// sessions in `App::confirm_list`.
    SwitchHive,
    /// Start here the archived session `host:name` in `App::confirm_target`
    /// of a machine that does not answer.
    StartArchivedHere,
    /// A new session was asked for under the name of one that does not run
    /// (stopped, closed or archived), in `App::reuse` (#10630): Enter, `n`
    /// or `y` start it anew (here the old one goes into the archive),
    /// `r` brings the old one back, any other key cancels.
    ReuseName,
    /// Let the agent in `App::screen_ask` see or drive this machine's
    /// screen for half an hour (#9074). Any key but `y` refuses it, which
    /// the waiting command is told right away.
    AllowScreen,
}

#[derive(Clone)]
struct RemoteAlert {
    host: String,
    title: String,
    body: String,
    desktop: crate::desktop::Alert,
}

/// The sessions besides this one, here and on other machines, as the
/// watcher thread last found them.
#[derive(Clone, Default)]
struct Places {
    /// The other sessions on this machine.
    local: Vec<protocol::SessionInfo>,
    /// Every known host with its sessions, or why they could not be listed.
    hosts: Vec<(
        String,
        std::result::Result<Vec<protocol::SessionInfo>, String>,
    )>,
    /// Agents on other machines that came to need the user or finished,
    /// as notification title and text, for the server to pass on.
    alerts: Vec<RemoteAlert>,
    /// The sessions each host had when it last answered, to show them
    /// while it is off.
    last_seen: HashMap<String, Vec<String>>,
    /// Machines of the Tailscale network that are online, as suggestions.
    tailnet: Vec<String>,
    /// Machines of the register that are not hosts here yet: not reached
    /// so far, but the user's own, so they are offered with that said.
    unreached: Vec<String>,
    /// The devices that have `imkr web` of this machine open.
    web: Vec<crate::web::Seen>,
    /// Whether the thread has filled this in once. Before it has, an
    /// empty `local` means "not asked yet" and not "nothing runs" —
    /// which is the difference between a session whose orchestrator is
    /// gone and one nobody has looked for yet (#9087).
    polled: bool,
}

/// Orders sessions so that each one that was started for another follows
/// it right away, and says how deep each one sits (#9087).
///
/// Across machines as well (#9621): a worker on another machine than its
/// orchestrator moves out of its own machine's group and under it. The
/// lists group by machine and a group has to stay in one piece
/// (`MenuItem::group`), so the callers file every session under the
/// machine of its root (`root_hosts`) and name its own machine in the
/// line. One whose orchestrator is not in the list stays a root and says
/// `by …` instead.
fn tree_order<T>(
    items: Vec<T>,
    key: impl Fn(&T) -> (Option<String>, String),
    boss: impl Fn(&T) -> Option<(Option<String>, String)>,
) -> Vec<(T, usize)> {
    let keys: Vec<(Option<String>, String)> = items.iter().map(&key).collect();
    let parent: Vec<Option<usize>> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let wanted = boss(item)?;
            keys.iter().position(|k| *k == wanted).filter(|p| *p != i)
        })
        .collect();
    let mut order: Vec<(usize, usize)> = Vec::with_capacity(items.len());
    let mut done = vec![false; items.len()];
    for root in 0..items.len() {
        if parent[root].is_some() {
            continue;
        }
        let mut stack = vec![(root, 0usize)];
        while let Some((i, depth)) = stack.pop() {
            if done[i] {
                continue;
            }
            done[i] = true;
            order.push((i, depth));
            // Reversed, so that popping gives them back in their order.
            let mut kids: Vec<usize> = (0..items.len())
                .filter(|&kid| parent[kid] == Some(i))
                .collect();
            kids.reverse();
            for kid in kids {
                // Three levels are plenty; deeper would only eat width.
                stack.push((kid, (depth + 1).min(3)));
            }
        }
    }
    // Whoever is left works for each other in a circle: in their own order.
    for (i, done) in done.iter().enumerate() {
        if !done {
            order.push((i, 0));
        }
    }
    let mut taken: Vec<Option<T>> = items.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|(i, depth)| Some((taken[i].take()?, depth)))
        .collect()
}

/// The machine of the root each session of a `tree_order` sits under: the
/// group it is listed in (#9621). A worker from another machine belongs to
/// its orchestrator's group, not to its own.
fn root_hosts<T>(
    ordered: &[(T, usize)],
    host: impl Fn(&T) -> Option<String>,
) -> Vec<Option<String>> {
    let mut root = None;
    ordered
        .iter()
        .map(|(item, depth)| {
            if *depth == 0 {
                root = host(item);
            }
            root.clone()
        })
        .collect()
}

/// The session an address names, as a place in the lists here (#9087,
/// #9621): which machine (`None` for this one) and which session. `host`
/// is the machine of whoever wrote the address — a session on another
/// machine names its own machine, and an address without one means that
/// machine, not this. `ours` says whether a machine name is this machine.
fn by_place_from(by: &str, host: Option<&str>, ours: impl Fn(&str) -> bool) -> Option<Place> {
    let (machine, session, _) = crate::cli::address_parts(by).ok()?;
    let name = session?;
    let host = match machine {
        // Written without a machine, or naming the writer's own.
        None => host.map(str::to_owned),
        Some(m) if host.map_or_else(|| ours(&m), |h| h == m) => host.map(str::to_owned),
        // Another machine: this one, or one the lists know by that name.
        Some(m) if ours(&m) => None,
        Some(m) => Some(m),
    };
    Some(Place {
        host,
        name,
        ..Default::default()
    })
}

/// What a session's `by` address points at, as far as this machine can
/// see (#9087). A machine that does not answer says nothing about its
/// sessions, so "gone" is only ever said about one that does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Boss {
    /// It runs: that session is there, and so is the pane.
    Running(Place),
    /// The session or its pane is not there any more. The session it
    /// started keeps running — it is only on its own now.
    Gone,
    /// Not visible from here: another machine that is off, or nothing
    /// asked yet.
    Unknown,
}

/// A session to switch to: on this machine (`host` is `None`) or another.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Place {
    host: Option<String>,
    name: String,
    /// An entry of this machine's archive, by its id (`Archived::id`):
    /// there can be several of one name (#10630).
    archive: Option<String>,
}

impl Place {
    /// The target `ServerMsg::Switch` carries.
    fn target(&self) -> String {
        match &self.host {
            Some(host) => format!("{host}:{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// A pane outside every window, shown over the active one on demand, e.g.
/// a plugin's TUI. It runs on while hidden.
struct Popup {
    pane: PaneId,
    title: String,
}

/// A pane marked for Alt+1 … Alt+9, like Harpoon: where it runs and how
/// to know it again after a restart gave it another id.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Mark {
    /// The machine, `None` for this one.
    host: Option<String>,
    session: String,
    pane: PaneId,
    window: u8,
    /// Its name or program then, e.g. `claude`.
    label: String,
    /// The agent's own session id, the surest way to find it again.
    #[serde(default)]
    agent: Option<String>,
}

/// Where the marks are kept: next to the session files, per machine.
fn marks_path() -> Option<PathBuf> {
    Some(persist::saves_dir().ok()?.with_file_name("marks.json"))
}

fn load_marks() -> Vec<Mark> {
    marks_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// A row of the orchestration view: where the agent is, what its screen
/// and the latest messages say, and the line itself.
struct CrewRow {
    at: Option<AgentAt>,
    preview: String,
    item: menu::MenuItem,
}

/// A line of the orchestration view, colored by the agent's state.
fn crew_item(
    state: Option<AgentState>,
    label: String,
    hint: String,
    group: Option<String>,
) -> menu::MenuItem {
    let symbol = state.map_or("·", |s| s.symbol());
    menu::MenuItem {
        key: ' ',
        title: format!("{symbol} {label}"),
        hint,
        danger: state == Some(AgentState::Blocked),
        apart: false,
        color: state.and_then(|s| sidebar::state_style(s).fg),
        group,
        marks: Vec::new(),
    }
}

/// Where an agent in the agent list runs: a pane of this session, or the
/// one at this index of `App::other_agents`.
#[derive(Clone, Copy)]
enum AgentAt {
    Here(PaneId),
    Other(usize),
}

/// What the inbox lists: an agent, or a contact's message waiting to be
/// accepted (`contacts::waiting`).
#[derive(Clone, Copy)]
enum InboxAt {
    Agent(AgentAt),
    Message(u64),
}

/// An inbox entry, kept across the list's changes: an agent by its machine
/// (`None` for this one), session and pane, or a message by its number.
#[derive(Clone, PartialEq)]
enum InboxId {
    Agent(Option<String>, String, PaneId),
    Message(u64),
}

/// What the hooks compare: each pane's state (empty without an agent),
/// program and window.
type HookPanes = BTreeMap<PaneId, (String, String, u8)>;

/// How often the panes' history is kept for after a restart, and how many
/// lines of it.
const SCROLLBACK_EVERY: Duration = Duration::from_secs(20);
const SCROLLBACK_KEPT: usize = 3000;

/// What a pane restored after a restart starts with: its history as text,
/// then a line that says where the new shell begins.
fn restored_history(text: &str) -> Vec<u8> {
    let mut bytes = text.trim_end().replace('\n', "\r\n").into_bytes();
    bytes.extend_from_slice(b"\r\n\x1b[2m\xe2\x94\x80\xe2\x94\x80 restored after a restart \xe2\x94\x80\xe2\x94\x80\x1b[0m\r\n");
    bytes
}

/// How many messages the orchestration view remembers.
const MAIL_LOG: usize = 400;

/// How long an agent has to stay done, blocked or failed before its keeper
/// is told (#1538). A `Stop` that hands the agent its mail by hook
/// (`decision: block`) reports idle for a moment, and the agent goes on
/// working in the same turn: that is no stop.
const STOP_SETTLES: Duration = Duration::from_secs(10);

/// How long an agent has to work on end for a second stop in the same
/// state to be told, where it does not say which prompts it took (#1538).
/// A flicker between idle and working is shorter than that.
const WORK_COUNTS: Duration = Duration::from_secs(30);

/// What the keeper of a session was last told about one of its panes
/// (`App::tell_keeper`, #1538), and what has happened since.
struct KeeperTold {
    /// The stop it was told of last (`stop_word`), `None` before any.
    word: Option<&'static str>,
    /// The agent's prompt count (`Pane::prompts`) when it was told.
    prompts: u64,
    /// The longest stretch the agent has worked on end since.
    worked: Duration,
    /// Since when it works, while it does.
    working_from: Option<Instant>,
    /// When its current turn began, seconds since 1970: the last prompt it
    /// took, else when its keeper was told last. Messages the pane sent
    /// itself after that belong to this turn.
    turn_from: u64,
    /// The prompt count `turn_from` was last moved for.
    seen_prompts: u64,
}

/// The word a keeper is told for an agent's state (#1538): `done`,
/// `blocked`, `failed`; `None` while it works. `tell_keeper` makes a
/// `done` with background jobs still running `waiting`.
fn stop_word(state: AgentState) -> Option<&'static str> {
    match state {
        AgentState::Idle | AgentState::Done => Some("done"),
        AgentState::Blocked => Some("blocked"),
        AgentState::Failed => Some("failed"),
        AgentState::Working => None,
    }
}

/// Whether a keeper is told that its bee stopped with `word` (#1538), the
/// stop having lasted `STOP_SETTLES` (`settled`).
///
/// Once per stop, never again for a flicker: the same word again only
/// after new work — a prompt the agent took since (`prompts` above what it
/// was when told), or `WORK_COUNTS` of work on end for an agent that does
/// not say which prompts it takes. A different word is a different stop:
/// a bee that was blocked and is done now has news.
fn tells_keeper(told: &KeeperTold, word: &'static str, settled: bool, prompts: u64) -> bool {
    let new_work = prompts > told.prompts || told.worked >= WORK_COUNTS;
    settled && (told.word != Some(word) || new_work)
}

/// The message a keeper gets when its bee stops (#1538): who (session and
/// address to answer to), which stop, and what it said last or why. A
/// `done` the bee has already written to its keeper about this turn
/// (`wrote`) comes as one line without the screen, so as not to say twice
/// what the bee said itself; blocked and failed always come whole.
fn keeper_note(session: &str, from: &str, word: &str, said: Option<&str>, wrote: bool) -> String {
    let who = format!("[imkr] bee {session} ({from})");
    let said = said.filter(|s| !s.is_empty());
    match (word, said) {
        ("done", _) if wrote => format!("{who} is done; it wrote to you this turn"),
        ("blocked", Some(said)) => format!("{who} is blocked and asks: {said}"),
        ("failed", Some(said)) => format!("{who} failed: {said}"),
        ("waiting", Some(jobs)) => {
            format!("{who} is not done yet, it waits for its background jobs: {jobs}")
        }
        (word, Some(said)) => format!("{who} is {word}: {said}"),
        (word, None) => format!("{who} is {word}"),
    }
}

/// The sender of the one line about the bees on a keeper's board.
const DIGEST_FROM: &str = "imkr";

/// What a note `keeper_note` wrote says, when it belongs on the keeper's
/// board and not into its conversation (#10254): the bee's session and
/// `done`, `waiting` or `wrote` (done, and it wrote to the keeper this
/// turn itself). `None` for blocked, failed and every other message: those
/// the keeper has to act on.
///
/// Read from the text, not from a flag: the note comes from the bee's
/// imkr, which may be an older one and on another machine.
fn board_ping(text: &str) -> Option<(String, &'static str)> {
    let rest = text.trim_start().strip_prefix("[imkr] bee ")?;
    let (bee, rest) = rest.split_once(" (")?;
    let (_, said) = rest.split_once(") ")?;
    let word = if said.starts_with("is done; it wrote to you") {
        "wrote"
    } else if said.starts_with("is done") {
        "done"
    } else if said.starts_with("is not done yet") {
        "waiting"
    } else {
        return None;
    };
    (!bee.is_empty() && !bee.contains(char::is_whitespace)).then(|| (bee.to_owned(), word))
}

/// Up to how many characters a bee's message goes into its keeper's
/// conversation in full (#658); a longer one is a report and is filed.
const REPORT_IN_FULL: usize = 400;

/// How often a keeper's folder is looked at for its mirror (#583).
const MIRROR_LOOK: Duration = Duration::from_secs(60);

/// How often a keeper's folder is mirrored even when nothing changed: AI
/// Brain counts a keeper as active while it hears from it.
const MIRROR_ALIVE: Duration = Duration::from_secs(600);

/// How long a filed report is kept, in seconds.
const REPORTS_KEPT: u64 = 14 * 24 * 3600;

/// Writes the report `text` of bee `from` into keeper `keeper`'s folder,
/// `berichte/<time>-<bee>.md`, and clears out reports older than
/// `REPORTS_KEPT`. Returns the file.
fn file_report(keeper: &str, from: &str, text: &str) -> std::io::Result<std::path::PathBuf> {
    let folder = crate::keeper::dir(keeper)
        .map_err(std::io::Error::other)?
        .join("berichte");
    std::fs::create_dir_all(&folder)?;
    let now = crate::persist::now();
    if let Ok(entries) = std::fs::read_dir(&folder) {
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > REPORTS_KEPT);
            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let bee: String = from
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut path = folder.join(format!("{now}-{bee}.md"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = folder.join(format!("{now}-{bee}-{n}.md"));
    }
    std::fs::write(&path, format!("# Report from {from}\n\n{text}\n"))?;
    Ok(path)
}

/// What a keeper's conversation gets of a filed report (#658): its
/// beginning, how long it is and the file to read the whole of it in.
fn report_line(text: &str, path: &std::path::Path) -> String {
    let start: String = text.chars().take(160).collect();
    format!(
        "{}… [report, {} characters — read it whole before acting on it: {}]",
        start.trim_end(),
        text.chars().count(),
        path.display()
    )
}

/// The one line a keeper gets about the bees on its board (#10254): name
/// and state, never what the bee said last — that stands in the message
/// pane, and it is what flooded the conversation.
fn digest_line(pings: &[&protocol::Ping]) -> String {
    let bees: Vec<String> = pings
        .iter()
        .map(|ping| format!("{} {}", ping.bee, ping.word))
        .collect();
    format!(
        "[imkr] bees that stopped and have not written to you: {} (what they said: imkr mail)",
        bees.join(", ")
    )
}

/// Sends `text` to the keeper at `to` as pane `from`, the way `imkr msg`
/// does: into its session here, over ssh to another machine, or into the
/// outbox when that is out of reach (#1538). In the background, by this
/// very binary, so that every way `msg` knows is this one too.
fn send_to_keeper(to: &str, from: &str, text: &str) {
    let Ok(exe) = crate::protocol::own_exe() else {
        return;
    };
    let (to, from, text) = (to.to_owned(), from.to_owned(), text.to_owned());
    thread::spawn(move || {
        let child = std::process::Command::new(exe)
            .args(["msg", "--stdin", "--from", &from, &to])
            // Its own pane's session would take the note for its own.
            .env_remove("IMKR_PANE")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if let Ok(out) = child.wait_with_output()
            && !out.status.success()
        {
            eprintln!(
                "telling the keeper {to}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    });
}

/// A pane Enter was typed into, until the program has taken it (#9379).
struct Entered {
    pane: PaneId,
    /// When Enter last went in.
    at: Instant,
    /// When the message was typed in, which the retries do not move: the
    /// clock for `MAIL_OVERDUE` (#1307).
    since: Instant,
    /// The message this was, so that proof and overdue can be noted against
    /// it. 0 for what `type_into` typed, which is nobody's message.
    seq: u64,
    /// Who sent it, so that they are the ones told it did not arrive
    /// (#1307). Empty for what `type_into` typed.
    from: String,
    /// Whether it has already been said that this one is overdue, so it is
    /// said once (#1307).
    told: bool,
    /// What was typed before it, to find again on the screen.
    text: String,
    /// How often Enter went again.
    tries: u8,
    /// The pane's `prompts` when Enter went in: the agent has taken the
    /// input line once its own count is higher (#9379).
    prompts: u64,
    /// Whether the agent has said since that it began a turn. Only for
    /// agents that do not count prompts (no hooks), see `enter_again`.
    began: bool,
}

/// Whether Enter has to go into a pane again, `ENTER_AGAIN` after it was
/// typed there (#9379).
///
/// `took`: the agent itself said it took the input line (`took_input`:
/// its `UserPromptSubmit` count went up, or, without hooks, it reported a
/// turn). That is the only proof that the Enter arrived. What is on the
/// screen is none: an agent redraws its input line whether it took the
/// Enter or not, and once it has taken it the text stands in its
/// transcript, which from outside looks the same.
///
/// `typed_since`: the user has touched this pane since. Then never — an
/// Enter would send whatever they are writing, the very mistake this is
/// here to stop. Their own Enter is theirs to press.
///
/// `shown`: the end of what was typed is still on the screen at all. Gone
/// from there, nothing can be stuck in an input line.
/// What to say about the agents a restart could not pick up again (#1357),
/// each as "codex in pane 3", or nothing when there were none. Says how to
/// do it by hand, because the shell they ran in is all that came back.
fn not_resumed(lost: &[String]) -> Option<String> {
    if lost.is_empty() {
        return None;
    }
    Some(format!(
        "not picked up again, no session id known: {} (`codex resume` or `claude --resume` \
         there lets you choose)",
        lost.join(", ")
    ))
}

fn enter_again(took: bool, typed_since: bool, shown: bool) -> bool {
    !took && !typed_since && shown
}

/// Whether one of the prompts an agent took carries what imkr typed, and
/// so really went off (#1307).
///
/// `submitted` are the prompts it said it took with the count it had at the
/// time (`Pane::submitted`), `since` the count when the message was typed
/// in: only prompts after it can be about it.
///
/// Counting alone was the mistake. On 03.11.2026 a bee lost a decision this
/// way: imkr typed it in at 12:18:33, and five seconds later its agent was
/// restarted by an account switch. Claude Code came back with its resume
/// prompt — `isMeta` "Continue from where you left off." and a synthetic
/// 0-token answer — which raised the count while carrying none of the
/// message. The count said "taken", the agent had never seen a word of it,
/// and nobody was told.
///
/// The restart is what lost the text; the count is what hid it. Any prompt
/// that is not ours does that, whoever wrote it — so the proof cannot be
/// that a prompt happened.
/// Whether a state an agent just reported shows that it survived a
/// hand-over of its mail, so the copy kept for it can go (#1313).
///
/// Any state at all counts. `Pane::handed` only has to answer one
/// question: is the agent that was given the mail still there and running
/// its hooks? A living agent reports constantly, and the hand-over's own
/// report arrives before `Request::TakeMail` in the same `imkr status`
/// run — so the next report is a later one.
///
/// `Working` alone would not do, tempting as it is. After a `Stop` with
/// `decision: block` the agent carries on in the same run without a new
/// user prompt, so it reports `working` only if it uses a tool. One that
/// answers a message in text alone — "understood, doing it" — never fires
/// a hook that says working, and the copy would sit there until the next
/// SIGTERM and then be delivered a second time. Waiting for a signal that
/// does not always come turns the rare duplicate into the normal case.
///
/// Whoever tightens this because a stricter signal sounds safer: name the
/// hook that reports it on a turn where the agent answers in text alone.
/// There is none. The absence of this signal is what triggers a
/// re-delivery, so a signal that rarely arrives makes re-delivery the
/// default — worse than the loss it was built against.
fn handed_done(reported: Option<AgentState>) -> bool {
    reported.is_some()
}

/// Whether a pane that once fetched its mail by hook (`takes_mail`) still
/// does, with `front` the command line of what runs in front (#1358).
/// Back at the shell, the agent is gone; a Codex that quits sends no
/// `SessionEnd` that would say so, and its messages would wait for a hook
/// that never comes.
fn fetches_mail(takes_mail: bool, front: &[String]) -> bool {
    takes_mail && !agent::is_shell(front)
}

/// Whether a message waits for the agent's own hook rather than being
/// typed into its input line (#9379, #1307).
///
/// `fetches`: the agent has fetched its mail through its own hook before,
/// so that way exists at all. `busy`: it is working, and the `Stop` at the
/// end of its turn is bound to come. `age`: a message younger than
/// `HOOK_WITHIN` waits for the hook even from an agent that looks parked,
/// because the `Stop` of a turn that has just ended is still on its way.
///
/// An agent that is really parked fires no hook at all: it is typed to, or
/// nobody would ever reach it. That typing is not taken on trust — it has
/// to be confirmed by the agent itself, and is said out loud if it is not.
///
/// Until #1538 a parked agent with **more than one** message pending was
/// not typed to either, so that all of them went the same way (on
/// 03.11.2026 a bee read three out of order: the later two arrived in its
/// `Stop` hook while the first still stood unsent in its input line). But
/// a parked agent fires no hook, so with two messages pending only a
/// person could ever free them: measured at one keeper, five messages
/// from its bees waited 31 minutes until the user wrote to it. The order is kept elsewhere now: the oldest is
/// typed, the next waits for it to be taken (`unsent_typed`, the
/// `settling` gap), and `take_mail` hands nothing out while a typed one
/// stands unconfirmed — so the hook can no longer overtake it.
fn waits_for_hook(fetches: bool, busy: bool, age: u64) -> bool {
    fetches && (busy || age < HOOK_WITHIN)
}

/// Whether the user's half-written line holds a message back (#1538):
/// `drafting` is what the keys said (`Pane::drafting`), `standing` what
/// imkr sees in the input line (`None`: it cannot see one), `lately`
/// whether keys came in so lately that the screen may not show them yet.
///
/// The keys are a guess. Every key but Enter, Esc, Ctrl+C and Ctrl+U
/// counts as writing — an arrow, Shift+Tab, Ctrl+O as much as a letter —
/// because imkr cannot see most programs' input lines, and for those the
/// guess is all there is. Where it can see the line, the screen decides,
/// as it already did for `imkr send` (`send_hold`): an input line seen
/// empty, with no key in the last moment, holds no draft, whatever key
/// came before. On 20.11.2026 one keeper was held "you are
/// typing" from 11:19 for half an hour (`DRAFT_HOLDS`) on such a guess.
///
/// Only the guess is overruled, never what stands there: text seen in the
/// line keeps holding, and so does a line imkr cannot see.
fn drafting_seen(standing: Option<&str>, drafting: bool, lately: bool) -> bool {
    drafting && (lately || standing.is_none_or(|text| !text.trim().is_empty()))
}

/// Why a message must not be typed into a pane whose foreground program
/// is `argv`: never into a shell (#1717). A message is for an agent; in a
/// shell it is a command line, and the Enter after it runs it. Seen after an
/// account switch that gave up: `imkr msg` said "delivered" and typed into
/// zsh, which only refused it because the text began with `[imkr`. It waits
/// instead, for an agent to come back or for the overdue notice.
fn shell_hold(argv: &[String]) -> Option<&'static str> {
    agent::is_shell(argv).then_some("no agent runs there, a shell is in front")
}

/// The session and pane to tell that a message has not arrived, from the
/// `from` a message carries (#1307): the machine (`None`: this one), the
/// session, and the pane there.
///
/// `None` where there is nobody to tell. Not every sender is a pane: a
/// person typing `imkr msg` in a plain terminal is "the user at <machine>",
/// and `review` and `notes` put messages in the mailbox as well. Those must
/// not be guessed into an address — a notice sent to a pane that does not
/// exist is worse than none, because it looks like one that went out.
fn sender_place(from: &str) -> Option<(Option<String>, String, PaneId)> {
    let (machine, session, who) = crate::cli::parse_address(from).ok()?;
    let pane = who.parse::<PaneId>().ok()?;
    Some((
        machine,
        session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned()),
        pane,
    ))
}

fn prompt_took(submitted: &[(u64, String)], since: u64, typed: &str) -> bool {
    submitted
        .iter()
        .any(|(seen, prompt)| *seen > since && crate::pane::shows_text(prompt, typed))
}

/// Why a message cannot be typed into a pane right now, if it cannot.
///
/// `restarting`: its agent was ended to start again in another account and
/// is not back yet — `switching` while it is being ended, `resumed` from
/// the moment the restart command is typed until the agent answers
/// (#1314). **Both halves**, because `finish_switches` takes the pane out
/// of `switching` and only then types the command: the second half is the
/// one where the bare shell really is in front, and guarding only the
/// first leaves it open.
///
/// It outranks everything, because a pane in that state has no agent at
/// all. What lands in the shell is eaten by it — and for a note without
/// imkr's header (`review`, `notes`) the first word is run as a command;
/// a message from `imkr msg` begins with `[imkr message from …]`, which
/// the shell refuses (measured: `zsh: bad pattern: [imkr`), so there the
/// loss is the whole of it. The message waits in the mailbox and the new
/// agent's hook fetches it; past `MAIL_OVERDUE` it is said out loud, so
/// the wait is named rather than silent.
///
/// `drafting`: the user began a line there and has not sent it (#9379).
/// Typing a message into it would land in the middle of what they write,
/// and the Enter after the message would send the lot — the whole reason
/// this exists. It beats every agent state: an idle agent is exactly the
/// one whose input line somebody is using.
///
/// `unsent`: imkr typed a message into this pane and the agent has not
/// taken it yet (`unsent_typed`). Typing the next one in would append it to
/// the first, and the Enter would send both as one prompt with the older
/// message's header in front — the receiving agent then reads the same
/// message again and the new one is buried (#9379, found by the bee
/// event-shop). Waiting is always the better half of that trade.
///
/// Then the agent: never into a question, which is the user's to answer,
/// and into work only for agents that queue what is typed meanwhile, so a
/// long task does not hold a message back (#8800).
fn mail_hold(
    restarting: bool,
    drafting: bool,
    unsent: bool,
    state: Option<AgentState>,
    queues: bool,
) -> Option<&'static str> {
    if restarting {
        return Some("its agent is restarting in another account");
    }
    if drafting {
        return Some("you are typing");
    }
    if unsent {
        return Some("what was typed in before is still in its input line");
    }
    match state {
        None | Some(AgentState::Idle | AgentState::Done | AgentState::Failed) => None,
        Some(AgentState::Working) if queues => None,
        Some(AgentState::Working) => Some("working"),
        Some(AgentState::Blocked) => Some("asking something"),
    }
}

/// Who typed with `Request::Send` when the request does not say: an imkr
/// older than idea #641, or a caller that left it out.
const UNKNOWN_SENDER: &str = "an unknown sender";

/// How much of what stands in an input line a refusal quotes: enough to
/// recognise it, not the whole of a pasted briefing.
const SHOWN_INPUT: usize = 40;

/// `text` as a refusal quotes it: one line, short enough to recognise.
fn quoted(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut shown: String = one_line.chars().take(SHOWN_INPUT).collect();
    if one_line.chars().count() > SHOWN_INPUT {
        shown.push('…');
    }
    format!("«{shown}»")
}

/// Why `imkr send` must not type into a pane (idea #641), `None` when it
/// may. `standing` is what imkr sees in its input line (`None`: it cannot
/// see one), `drafting` whether the user began a line there by hand.
///
/// What is on the screen decides where imkr can see it. Where it cannot,
/// it refuses: see the last arm.
///
/// `lately`: keys came in so lately that the screen may not show them yet
/// (`Pane::typed_lately`). Then an empty line on the screen proves
/// nothing — measured: an `imkr send` right after a paste saw the line
/// empty and sent the paste along with its own Enter.
fn send_hold(standing: Option<&str>, drafting: bool, lately: bool) -> Option<String> {
    if lately && standing.is_none_or(|text| text.trim().is_empty()) {
        return Some("keys went in a moment ago that its screen does not show yet".to_owned());
    }
    match standing {
        Some(text) if !text.trim().is_empty() => {
            Some(format!("its input line holds {}, unsent", quoted(text)))
        }
        Some(_) => None,
        None if drafting => Some("somebody began a line there and has not sent it".to_owned()),
        // imkr cannot see this program's input line, so it cannot know
        // what stands there — and an unknown line is a reason NOT to
        // type, not a reason to. Not because this is common: it is not
        // (measured on 19.11.2026, which programs land here, see
        // `Pane::input_line`: everything but Claude Code and Codex — every
        // shell measured, vim, pi not measured). Because in this case the
        // harm has no bound. In an agent a stale line is a prompt; in a
        // shell — a revived session brings back its windows as shells —
        // it is a command line, and the Enter of `send` runs whatever
        // stands there, which nothing can take back. This arm let `send`
        // through until v0.21.113 ("refusing would make `send` useless
        // for programs imkr does not know"): that weighed the convenience
        // of the common case against harm that was never measured.
        // `--append` is the deliberate way past it, for whoever knows
        // what stands there.
        None => Some("imkr cannot see its input line and cannot tell what stands there".to_owned()),
    }
}

/// Whether what stands in a pane's input line is imkr's own (idea #641):
/// imkr filled it while it was its own (`Pane::filled`), and nobody typed
/// a key into the pane after that (`Pane::last_typed`: every key from a
/// client, a paste, a tap's input — Enter included).
///
/// Proof, not a guess: what counts is what imkr did itself, not what the
/// line looks like. Without the mark — imkr never typed there, typed after
/// somebody's text, or was restarted since — the line is nobody's.
fn imkrs_line(filled: Option<Instant>, typed: Option<Instant>) -> bool {
    filled.is_some_and(|filled| typed.is_none_or(|typed| typed < filled))
}

/// Why `imkr send --clear` must not empty an input line holding `standing`
/// (idea #641), `None` when it may: only a line imkr filled itself
/// (`imkrs_line`) is cleared.
///
/// What `--clear` throws away may be the half-written line of a person,
/// which was never stored anywhere and cannot be had back. A stuck message
/// imkr typed in, it can clear: that one is in `imkr mail`. Everything
/// else is left to whoever sits at the pane — there is no switch past
/// this, because a switch that lifts a lock becomes a habit.
///
/// `came_over`: the pane came over from another server process (`imkr
/// update`, a moved window, `Pane::came_over`), and what imkr typed before
/// that is not known here. Refusing then is fail-closed on purpose — and
/// the refusal SAYS that this is the reason (the keeper's condition): the
/// first `--clear` after every update refuses, and without the reason in
/// the message that looks like a bug somebody goes looking for.
fn clear_hold(
    standing: &str,
    filled: Option<Instant>,
    typed: Option<Instant>,
    came_over: bool,
) -> Option<String> {
    if imkrs_line(filled, typed) {
        return None;
    }
    let shown = quoted(standing);
    Some(if filled.is_some() {
        format!(
            "its input line holds {shown}, and somebody typed into it by hand after imkr \
             did — that may be a person's work, so nothing was cleared"
        )
    } else if came_over {
        format!(
            "its input line holds {shown}, and imkr cannot tell who typed that: this pane \
             came over from an imkr before `imkr update` (or from another session), and \
             what was typed in before that is not known here. Not an error — it refuses \
             on purpose, since it may be a person's work, so nothing was cleared"
        )
    } else {
        format!(
            "its input line holds {shown}, which imkr did not type in itself — it may be \
             a person's work, so nothing was cleared"
        )
    })
}

/// The keys that empty an input line holding `standing` without sending
/// anything (idea #641): per row Ctrl+K (to its end), Ctrl+U (to its
/// start) and Backspace (into the row above), plus one round more.
///
/// Measured on Claude Code: Ctrl+U alone only deletes back to the start of
/// the row the cursor is on, and a cursor in the middle leaves the rest.
/// Not Esc Esc, which also empties it but stops an agent that is working,
/// and never Ctrl+C, which on an empty line ends Claude Code. All three
/// keys do the same in zsh and bash. Whether it worked, the caller reads
/// back from the screen — these are keys, not a promise.
fn clearing_keys(standing: &str) -> String {
    "\x0b\x15\x7f".repeat(standing.lines().count() + 1)
}

/// Types `text` into `p`, then Enter if `enter`: what `type_into` does to
/// the pane itself.
fn type_keys(p: &mut Pane, text: &str, enter: bool) -> Result<(), String> {
    // Whose the line is once this is in (idea #641): still imkr's when it
    // was seen empty — and nobody began a line by hand that the screen may
    // not show yet — or was imkr's already.
    let program = p.program();
    let ours = match input_standing(p.input_line(), program.as_deref(), &p.screen()) {
        Some(standing) if standing.trim().is_empty() => !p.drafting(),
        Some(_) => imkrs_line(p.filled(), p.last_typed()),
        None => false,
    };
    p.note_filled(ours);
    p.note_input();
    p.note_keyed(text, enter);
    let bracketed = p.screen().screen().bracketed_paste();
    let mut bytes = Vec::new();
    // A single-line burst can leave Codex's [Pasted Content ...] unsent
    // despite our Enter 20 ms later (#1339, duplicate #1343; real TUI test).
    // Give it an explicit paste boundary before our one Enter instead
    // of relying on a timing gap. Keep shell single-line input as keys.
    if bracketed && (text.contains('\n') || p.program().as_deref() == Some("codex")) {
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
    } else {
        bytes.extend_from_slice(text.as_bytes());
    }
    p.write(&bytes).map_err(|e| e.to_string())?;
    if enter {
        // A separate write, so programs see Enter as a key and
        // not as part of a paste.
        thread::sleep(Duration::from_millis(20));
        p.write(b"\r").map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// What `send_into` did.
#[derive(Debug, PartialEq)]
enum SendDone {
    /// Typed the text (and Enter).
    Typed,
    /// Typed nothing: something unsent stands in the input line, and why.
    Refused(String),
    /// Cleared nothing: what stands in the input line may be a person's
    /// (`clear_hold`), and why.
    Kept(String),
    /// Typed the keys that empty the input line, or none where it was
    /// empty already; what stood there before, `None` where imkr cannot
    /// see it (and typed nothing).
    Cleared(Option<String>),
}

/// The note `imkr mail` shows for what `send_into` did (idea #641): who
/// typed what into the pane, who was refused, who cleared it. `None` for
/// clearing a line that was empty already — nothing happened to it.
///
/// `from` is what the caller said about itself (`Request::Send::from`):
/// "from kommt vom Aufrufer selbst, ist also Zuschreibung und kein
/// Nachweis - wer luegen will, kann luegen. Fuer Verwechslungen taugt es
/// vollstaendig, und die sind der wahrscheinliche Fall." A note a log
/// shows looks more certain than it is; this one is attribution only.
fn send_note(done: &SendDone, from: &str, text: &str, enter: bool) -> Option<protocol::MailNote> {
    let (what, text, why) = match done {
        SendDone::Typed => (
            protocol::MailWhat::Send,
            if enter {
                format!("{text} ⏎")
            } else {
                text.to_owned()
            },
            None,
        ),
        SendDone::Refused(why) => (
            protocol::MailWhat::Refused,
            text.to_owned(),
            Some(why.clone()),
        ),
        SendDone::Kept(why) => (
            protocol::MailWhat::Refused,
            "--clear".to_owned(),
            Some(why.clone()),
        ),
        SendDone::Cleared(Some(was)) if !was.is_empty() => (
            protocol::MailWhat::Cleared,
            String::new(),
            Some(was.clone()),
        ),
        SendDone::Cleared(_) => return None,
    };
    Some(protocol::MailNote {
        at: 0,
        seq: 0,
        pane: 0,
        peer: from.to_owned(),
        sent: false,
        text,
        what,
        about: None,
        why,
    })
}

/// What stands unsent in a pane's input line, for `send_into` (idea #641):
/// what the pane reads off itself (`own`, Claude Code and shells with
/// OSC 133 `B`), else for Codex what `codex_composer` finds — the reader
/// `deliver_mail` already uses (#1339), not a second one. Its `None` (an
/// unfamiliar layout, a dialog) stays `None`: imkr cannot see the line.
fn input_standing(
    own: Option<String>,
    program: Option<&str>,
    screen: &crate::term::Parser,
) -> Option<String> {
    own.or_else(|| {
        let composer = codex_composer(screen).filter(|_| program == Some("codex"))?;
        Some(
            composer
                .strip_prefix('›')
                .unwrap_or(&composer)
                .trim()
                .to_owned(),
        )
    })
}

/// What `Request::Send` does to the pane itself (idea #641): refuse,
/// empty its input line, or type. Apart from `App` so that a test can
/// hand it a real pane and look at what the program in it got.
fn send_into(
    p: &mut Pane,
    text: &str,
    enter: bool,
    guard: bool,
    clear: bool,
) -> Result<SendDone, String> {
    let program = p.program();
    let standing = input_standing(p.input_line(), program.as_deref(), &p.screen());
    if clear {
        if let Some(was) = standing.as_deref().filter(|was| !was.is_empty()) {
            if let Some(why) = clear_hold(was, p.filled(), p.last_typed(), p.came_over()) {
                return Ok(SendDone::Kept(why));
            }
            p.write(clearing_keys(was).as_bytes())
                .map_err(|e| e.to_string())?;
        }
        return Ok(SendDone::Cleared(standing));
    }
    if guard && let Some(why) = send_hold(standing.as_deref(), p.drafting(), p.typed_lately()) {
        return Ok(SendDone::Refused(why));
    }
    type_keys(p, text, enter)?;
    Ok(SendDone::Typed)
}

/// Whether a note is a message between two addresses, which is what the
/// orchestration view is about: not what became of one (#9379), and not one
/// a person sent from a plain terminal, which cannot be answered.
fn exchanged(note: &protocol::MailNote) -> bool {
    matches!(
        note.what,
        protocol::MailWhat::Message | protocol::MailWhat::Status
    ) && note.peer.contains(':')
}

/// How long a message for an agent that fetches its own mail waits before
/// it is typed in after all, in seconds (#9379).
///
/// The hooks come at the end of every turn (`Stop`) and with every prompt
/// the user sends (`UserPromptSubmit`). While the agent works, the end of
/// its turn is bound to come, so the message waits however long that takes
/// and is never typed. Only an agent sitting idle with nobody talking to
/// it fires no hook at all, and that one has to be typed to or it would
/// never hear of the message: this is the grace it gets, long enough for
/// the `Stop` of a turn that has just ended to come through.
const HOOK_WITHIN: u64 = 10;

/// How long after Enter was typed into an agent it has to have started
/// working, before Enter goes again (#9379): a program that was still
/// starting swallows it after a paste, and then the text stands in its
/// input line while the agent sits idle with work it never began.
const ENTER_AGAIN: Duration = Duration::from_secs(2);

/// How often Enter is sent again before giving up and saying so. Once:
/// after a successful one an agent may well still show what was typed (in
/// its transcript now, not its input line), and telling those two apart
/// from outside is guesswork. One Enter fixes what is stuck; more would
/// only be empty lines nobody asked for.
const ENTER_TRIES: u8 = 1;

/// How many rows the status block under Codex's composer may have and
/// still count as one (`codex_composer`): four measured with Codex 0.170
/// at 21x48. More is an unfamiliar layout — imkr then sees no composer.
const CODEX_STATUS_ROWS: usize = 4;

/// Codex redraws the submitted prompt in its conversation, often inside
/// ENTER_LINES. Only the composer at the cursor can hold unsent input.
/// Return None for an unfamiliar layout (including approval dialogs): it
/// must keep the conservative hold, and must never cause an extra Enter.
fn codex_composer(screen: &crate::term::Parser) -> Option<String> {
    let (_, cols) = screen.size();
    let rows: Vec<_> = screen.rows(0, cols).collect();
    let (cursor, column) = screen.cursor_position();
    let cursor = usize::from(cursor);
    let start = rows.iter().rposition(|r| r == "›" || r.starts_with("› "))?;
    // Tooltips are optional. Real Codex 0.166 screens at both 21x48 and
    // 85x230 have only a blank row and the model status below the composer
    // (#1339). Keep recognizing the hint layout, but do not require it.
    let footer = rows[start + 1..]
        .iter()
        .rposition(|r| r.contains("? for shortcuts"))
        .map(|row| row + start + 1);
    // The status block under the composer: every row of it indented and
    // written, a blank row above it. One row in Codex 0.166; in 0.170 a
    // narrow pane wraps model, folder and session title over several
    // rows and adds "← for agents · ⚠ 1 warning" (measured at 21x48 after
    // the first turn, idea #641) — with one row only, imkr saw no
    // composer there, held every message and refused every `send`.
    let status_rows = rows
        .iter()
        .rev()
        .take_while(|row| row.starts_with("  ") && !row.trim().is_empty())
        .count();
    let separator = rows.len().checked_sub(status_rows + 1)?;
    let status_only = (1..=CODEX_STATUS_ROWS).contains(&status_rows)
        && rows[separator].trim().is_empty()
        && screen.bracketed_paste();
    let end = if let Some(footer) = footer {
        (start + 1..footer).find(|&i| rows[i].trim().is_empty())?
    } else if status_only {
        // The penultimate row is the separator, not necessarily the first
        // blank row: a multiline draft may end on an empty cursor row.
        separator
    } else {
        return None;
    };
    if !(start..end).contains(&cursor) {
        return None;
    }
    // Codex paints its empty-composer suggestion dim (verified from a
    // read-only terminal snapshot). A real draft, including a collapsed
    // paste, has non-dim content. Do not depend on the suggestion's words.
    let placeholder = cursor == start
        && column == 2
        && (start..end).all(|row| {
            (if row == start { 2 } else { 0 }..cols).all(|col| {
                screen
                    .cell(row as u16, col)
                    .is_none_or(|cell| cell.contents().trim().is_empty() || cell.dim())
            })
        });
    Some(if placeholder {
        String::new()
    } else {
        rows[start..end].join("\n")
    })
}

fn typed_still_shown(pane: &Pane, text: &str) -> bool {
    if pane.program().as_deref() == Some("codex") {
        let screen = pane.screen();
        return codex_composer(&screen).is_none_or(|input| !input.is_empty());
    }
    pane.shows_tail(text, ENTER_LINES)
}

/// How many lines at the bottom of the screen count as the input line when
/// looking for what was typed in (`Pane::shows_tail`).
const ENTER_LINES: usize = 8;

/// The hook event with which an agent says it took an input line, and so
/// that what was typed there went off (`Pane::prompts`, #9379).
const PROMPT_EVENT: &str = "UserPromptSubmit";

/// How long a pane has to have been quiet before a message is typed into an
/// agent that fetches its own mail (#9379). Reported idle is not enough: an
/// agent between two turns reports idle for a moment while it is in the
/// middle of its work, and typing into it then lands in an input line it
/// has not emptied yet. A parked agent is quiet, a working one never is.
const QUIET_BEFORE_TYPING: Duration = Duration::from_secs(5);

/// How long a message may wait for its agent before imkr says so, in
/// seconds (#1307).
///
/// Not a new deadline for typing it in after all — typing is what lost a
/// message in the first place — but the point at which the sender is told
/// instead of being left with a receipt that promised delivery.
///
/// Ten minutes, and the number is the whole point, so here is the
/// arithmetic. A notice that fires while a message is still on its way
/// teaches whoever reads it to ignore the next one, and then it is worth
/// nothing. So it has to sit above a *healthy* wait. Measured on
/// 03.11.2026 on messages that arrived perfectly well, fetched by the
/// agent's own `Stop` hook at the end of a long turn: 6m33s (393s) and
/// 6m05s (365s). Both are above five minutes — the figure first proposed,
/// from reading "6m33s" as if it were under 300s — so five minutes would
/// have cried wolf over the normal case. Ten minutes clears both measured
/// waits with room for a longer turn, and is still far short of the half
/// hour a bee sat idle that day on a decision that had been given.
///
/// Whoever lowers this: find a healthy turn longer than the number you
/// pick, or the notice stops meaning anything.
const MAIL_OVERDUE: Duration = Duration::from_secs(600);

/// How many lines of a waiting agent's screen the inbox shows.
const INBOX_LINES: usize = 12;

/// How often the sessions here and on other machines are listed again.
const LOCAL_EVERY: Duration = Duration::from_secs(2);
const HOSTS_EVERY: Duration = Duration::from_secs(5);
/// How often panes' frames look up which account their agent runs in.
const ACCOUNTS_EVERY: Duration = Duration::from_secs(10);

/// How often the logins are looked at, see `watch_logins`.
const LOGINS_EVERY: Duration = Duration::from_secs(30 * 60);
/// How often hives saved on other machines are fetched.
const HIVES_EVERY: Duration = Duration::from_secs(60);
/// How often messages from contacts through AI Brain are fetched.
const BRAIN_EVERY: Duration = Duration::from_secs(30);
/// How often the server asks AI Brain which of its events were ticked off
/// in the shared inbox (#536). Its own interval and its own lock, next to
/// the contacts' fetch: the two ask different things and one may be off
/// while the other runs.
const BRAIN_READ_EVERY: Duration = Duration::from_secs(30);
/// How often a server makes sure `imkr web` runs, if switched on.
const WEB_EVERY: Duration = Duration::from_secs(60);

/// Where images are placed, by (image, placement): column, row, columns
/// and rows.
type Placements = HashMap<(u32, u32), (u16, u16, u16, u16)>;

/// An attached client. Rendering goes through a ratatui terminal whose
/// output is sent to the client instead of being written to a tty.
struct Client {
    id: ClientId,
    stream: UnixStream,
    /// Drawn at the shared screen size, `App::screen`, which is never larger
    /// than `size`.
    terminal: Terminal<CrosstermBackend<FrameSink>>,
    /// The size of the client's own terminal.
    size: Rect,
    /// What the client's terminal can do.
    caps: Caps,
    /// The title last sent to the client's terminal window.
    window_title: String,
    /// Images shown on the client now, by (image, placement), with where.
    shown_images: Placements,
    /// Send every image again: the client has none of them.
    resend_images: bool,
    /// The window this client shows, with `own_window_per_client`.
    workspace: u8,
    /// When the user last typed, clicked or pasted here. A resize or focus
    /// change says nothing: every client sends a resize when it attaches,
    /// so a terminal reconnecting on an idle machine looked like the user
    /// (#9900).
    typed_at: Option<Instant>,
}

impl Client {
    /// A terminal of exactly `screen`'s size. It never asks a tty for its
    /// size, the server has none, the client reports it instead.
    fn terminal_for(
        stream: &UnixStream,
        screen: Rect,
    ) -> io::Result<Terminal<CrosstermBackend<FrameSink>>> {
        let sink = FrameSink {
            stream: stream.try_clone()?,
            buf: Vec::new(),
        };
        Terminal::with_options(
            CrosstermBackend::new(sink),
            TerminalOptions {
                viewport: Viewport::Fixed(screen),
            },
        )
    }

    fn send(&mut self, msg: &ServerMsg) -> io::Result<()> {
        msg.write_to(&mut self.stream)
    }
}

/// Collects what ratatui writes and sends it to the client as one
/// `ServerMsg::Output` frame per flush.
struct FrameSink {
    stream: UnixStream,
    buf: Vec<u8>,
}

impl Write for FrameSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        ServerMsg::Output(std::mem::take(&mut self.buf)).write_to(&mut self.stream)
    }
}

pub struct App {
    desktop: crate::desktop::Queue,
    panes: HashMap<PaneId, Pane>,
    /// The active workspace.
    ws: Workspace,
    /// The number of the active workspace.
    workspace: u8,
    /// The other workspaces. Their panes keep running, they are just not
    /// drawn.
    hidden: BTreeMap<u8, Workspace>,
    next_id: PaneId,
    /// The screen all attached clients share: as large as the smallest of
    /// them, like in tmux.
    screen: Rect,
    /// Where the panes are drawn, i.e. the screen minus the status bar.
    body: Rect,
    /// The attached clients. They all show the same and type into it.
    clients: Vec<Client>,
    /// How many clients are attached, for drawing: `render` takes them out
    /// of `clients` while it draws.
    attached: usize,
    /// The machine the active client sits at, if not this one, with its
    /// sessions: kept for drawing like `attached`.
    origin: Option<protocol::Origin>,
    /// The client whose input is handled now: it is the one detached by
    /// `Ctrl+B d`, sent on by a session switch and given the clipboard.
    active: Option<ClientId>,
    /// Every open connection, attached or not, to answer requests on.
    conns: HashMap<ClientId, UnixStream>,
    /// Connections showing a pane elsewhere, see `Request::Tap`.
    taps: HashMap<ClientId, PaneId>,
    /// Those of `taps` that only watch: their size is not the pane's.
    watchers: HashSet<ClientId>,
    /// The machine list (`Mode::NewSessionWhere`) picks where a window
    /// runs, not a session.
    hosting: bool,
    /// Since when agents were idle before an update or restart, seconds
    /// since 1970, by pane, until they are idle again here, for at most
    /// `CARRIED_FOR` (a resumed agent works a little first).
    carried: HashMap<PaneId, u64>,
    carried_until: Option<Instant>,
    /// When `name_accounts` last looked.
    accounts_named: Option<Instant>,
    /// Who each account here was logged in to at the last look, `None`
    /// before the first: `name_accounts` says when it changes under
    /// running agents (a `/login` in one of them changes them all).
    place_logins: Option<HashMap<(String, String), Option<String>>>,
    /// Panes already told about a Claude Code dialog that follows from
    /// their account (`account_dialog`), with which one.
    account_dialogs: HashMap<PaneId, &'static str>,
    /// Logins: held while this imkr is the one watching them on this
    /// machine (`login::take_renewer`), when they were last looked at, and
    /// those already said to be logged out or to end soon.
    renewer: Option<std::fs::File>,
    logins_checked: Option<Instant>,
    dead_logins: HashSet<String>,
    ending_logins: HashSet<String>,
    /// What the terminals showing a pane elsewhere were last told runs in
    /// it, see `tell_taps`.
    told: HashMap<PaneId, Option<(String, AgentState)>>,
    /// `Ctrl+B S` leaves out old sessions, see `is_old_session`; `o` shows them.
    hide_old: bool,
    /// `Ctrl+B S` also lists the archive, `a` toggles it (#506).
    show_archive: bool,
    next_client_id: ClientId,
    /// The server socket, handed to every pane as `IMKR_SOCKET`.
    socket: PathBuf,
    /// What is typed after `/` in a list, which then shows only matches.
    list_query: Option<String>,
    /// The answer typed in the inbox for the agent selected there.
    inbox_answer: String,
    /// Agents' state changes as (seconds since 1970, pane, new state), the
    /// newest last, for the recap. `Done` stands for finishing a turn.
    activity: std::collections::VecDeque<(u64, PaneId, AgentState)>,
    /// Since when no terminal is attached, and since when the last recap
    /// looked.
    away_since: Option<u64>,
    recap_since: Option<u64>,
    /// The menu a right click opened, while `Mode::Context` shows it.
    context: Option<Context>,
    /// The review, kept with its notes while closed until they are sent.
    review: Option<Review>,
    /// The open notepad: whose, and what is selected or being typed.
    notepad: Option<Notepad>,
    /// The agent selected in the inbox. The list changes while it is open,
    /// answers must not go to whichever agent moved into its place.
    inbox_on: Option<InboxId>,
    /// The popups by name, and the one shown, if any, or shown last.
    popups: BTreeMap<String, Popup>,
    popup: Option<String>,
    popup_shown: bool,
    /// Popups fill everything but the bars, toggled with `Ctrl+B z`.
    popup_full: bool,
    /// The plugins, see `plugin`, shared with the thread that runs their
    /// status commands, and the files that are broken.
    plugins: Arc<Mutex<Vec<crate::plugin::Plugin>>>,
    /// This machine's own plugins; `plugins` adds the user's from their
    /// machine when they work here from another.
    own_plugins: Vec<crate::plugin::Plugin>,
    broken_plugins: Vec<crate::plugin::Broken>,
    plugin_status: crate::plugin::Statuses,
    /// Who asks to see or drive this screen, and whether to look or type
    /// (`see`, `drive`), while `Mode::Confirm(Action::AllowScreen)` is up.
    screen_ask: Option<(String, String)>,
    /// The permission on this machine, read every upkeep so the bar can
    /// say that an agent may use this screen and when one just did.
    screen_use: crate::screen::Grant,
    /// Who had this session started, as an address (`laptop:imker/0`),
    /// from `imkr new --by` (#9087). An agent that orchestrates others
    /// opens a session per worker; the mark puts them under it in every
    /// list and survives a restart through `Saved::by`.
    by: Option<String>,
    /// A keeper's session (`imkr keeper`, #9133): marked ⚑ in every list
    /// and first among its machine's sessions; kept through `Saved::keeper`.
    keeper: bool,
    /// This session's id (#10630), kept in its layout: from the layout it
    /// came back from, else new.
    session_id: String,
    /// The agent session and account last written to `sittings` per pane,
    /// so a hook's report writes only when one of them changed (#9352).
    noted: HashMap<PaneId, (String, String)>,
    /// The archive entry `Action::ForgetSession` forgets, by id, when it was
    /// picked in the archive: another of the same name stays.
    confirm_archive: Option<String>,
    /// The new session asked for under a name a session that does not run
    /// has (`Action::ReuseName`): start it anew or bring that one back.
    reuse: Option<Place>,
    /// The panes marked for Alt+1 … Alt+9, in that order.
    marks: Vec<Mark>,
    /// The other sessions, here and elsewhere, kept up to date by a thread.
    places: Arc<Mutex<Places>>,
    /// The hosts from the settings, for that thread.
    watched_hosts: Arc<Mutex<Vec<String>>>,
    /// Panes moved to another session: its socket and their id there, to
    /// pass on what their agents report to this socket.
    moved: HashMap<PaneId, (PathBuf, PaneId)>,
    /// The shell the session started with when nothing was there to
    /// restore, while it is the only pane. A window moved into a session
    /// started for it takes its place.
    first_shell: Option<PaneId>,
    /// The last agent state seen per pane, and since when it holds.
    agents: HashMap<PaneId, (AgentState, Instant)>,
    /// Agents that finished while the user was not looking, shown as done
    /// until their pane is focused.
    unseen: HashSet<PaneId>,
    /// Agents brought back at boot as their shell only, with the line that
    /// picks each up again: typed when the first client comes (#1357).
    resume_later: BTreeMap<PaneId, (String, String)>,
    /// Which agents a restart at boot could not pick up again, said when
    /// the first client comes.
    resume_note: Option<String>,
    /// Where the sidebar is drawn, if it is shown.
    sidebar: Option<Rect>,
    /// Focus mode: no bars, no sidebar, no borders, only the focused pane.
    focus_mode: bool,
    /// The server socket's listener, handed on by `imkr update`.
    listener: RawFd,
    /// The binary `imkr update` asked to become, once the reply is out.
    upgrade_to: Option<PathBuf>,
    /// Links from the session's old socket names to its socket, so panes
    /// started before a rename still reach it. Removed at the end.
    old_sockets: Vec<PathBuf>,
    /// The focused pane's repository, for the sidebar.
    git: Option<GitState>,
    /// The focused pane's project, for the sidebar.
    files: FileTree,
    /// How many rows the sidebar is scrolled down.
    sidebar_scroll: usize,
    /// The focused pane as last seen, and the one before it, for `Ctrl+B ;`.
    current_focus: Option<PaneId>,
    last_focus: Option<PaneId>,
    /// Where the layout is saved to survive a restart, see `persist`.
    state_path: Option<PathBuf>,
    /// The Omarchy theme in use when the theme was last applied.
    followed: Option<theme::Stamp>,
    /// What was saved last, to write only when something changed.
    last_saved: String,
    last_save_at: Instant,
    /// What the hooks last saw: each pane's state, program and window, and
    /// the window shown. `None` until the first look, which runs none.
    hook_seen: Option<(HookPanes, u8)>,
    /// When each pane's history was last kept for after a restart.
    scrollback_at: HashMap<PaneId, Instant>,
    last_scrollback_at: Instant,
    events: Sender<AppEvent>,
    title: String,
    config: Config,
    /// Shown in the settings menu: where the config was saved, or why it
    /// could not be loaded or saved.
    config_note: Option<String>,
    mode: Mode,
    drag: Option<Drag>,
    /// The divider being dragged, see `Layout::divider_at`.
    divider: Vec<bool>,
    selection: Option<Selection>,
    copy: Option<CopyCursor>,
    /// The jump being typed, see `Jump`.
    jump: Option<Jump>,
    /// A short message for the control bar, e.g. what was copied. Cleared by
    /// the next key.
    flash: Option<String>,
    /// What `draw_banner` shows, since when.
    banner: Option<(String, crate::config::BannerAt, Instant)>,
    /// The session or hive a confirmed `Action` is about, by name: a list
    /// index could point elsewhere by the time `y` is pressed.
    confirm_target: Option<String>,
    /// What a confirmation lists, e.g. the sessions switching hives ends.
    confirm_list: Vec<String>,
    /// The session named last, while its template is chosen.
    new_session: Option<Place>,
    /// Whether the new session's list offers a keeper, see `choose_template`.
    offer_keeper: bool,
    /// Messages for agents that are busy, asking something or being
    /// written to, handed over once the agent can take them.
    mailbox: Vec<protocol::Mail>,
    /// When each pane last got a message, so the next one waits a little.
    mail_sent: HashMap<PaneId, Instant>,
    /// Panes Enter was typed into and the program has yet to take it:
    /// pane, when, the text that went in and how often Enter went again
    /// (`check_entered`, #9379).
    entered: Vec<Entered>,
    /// What the session's keeper (`by`) was told about each agent pane
    /// stopping (`tell_keeper`, #1538).
    keeper_told: HashMap<PaneId, KeeperTold>,
    /// Who messaged whom, newest last, for the orchestration view.
    mail_log: Vec<protocol::MailNote>,
    /// Bees' stops that went to the board instead of into their keeper's
    /// conversation and that it has not been told of yet (#10254).
    pings: Vec<protocol::Ping>,
    /// The keeper folder's mirror in AI Brain (#583): running now, when the
    /// folder was last looked at and last sent, and what it looked like.
    mirror_running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    mirror_checked: Option<Instant>,
    mirror_sent: Option<Instant>,
    mirror_print: u64,
    /// Counts the notes in `mail_log` up, so that `imkr mail --follow`
    /// knows what it has shown (#9379).
    mail_seq: u64,
    /// Which messages the log already says wait, by their note, so that
    /// each one is said once and not with every tick.
    mail_held: HashSet<u64>,
    /// Messages it has already been said are overdue, so it is said once
    /// per message (#1307).
    mail_told: HashSet<u64>,
    prompt: Option<Prompt>,
    /// The accounts new shells start with, by agent, see `account`.
    accounts: BTreeMap<String, String>,
    /// Agents ending to start again in another account: the command to
    /// type once the shell is back in front, and since when it waits.
    switching: HashMap<PaneId, Switch>,
    /// Panes whose agent was just restarted in another account, with that
    /// account and when the command was typed: `check_resumed` watches
    /// them so a failed resume is never silent (#1305).
    resumed: HashMap<PaneId, (String, String, Instant)>,
    /// Agents waiting for the account they start in (`Mode::AgentAccount`).
    agent_start: Option<AgentStart>,
    /// The template's agents of another kind, asked for after `agent_start`.
    waiting_agents: Option<AgentStart>,
    /// When an agent's used up account was last noticed, so that the
    /// message still on its screen does not count again.
    used_up_seen: HashMap<PaneId, Instant>,
    /// Agents waiting for a decision about their account until the usage
    /// of the others is measured, see `decide_accounts`.
    account_choices: Vec<AccountChoice>,
    /// Since when a measurement of the accounts runs in a thread; it
    /// writes `usage::cached`, it does not answer here.
    measuring_usage: Option<Instant>,
    /// When `check_near_limit` last looked, and what it last said per pane
    /// (account, outcome), so that it says each thing once (#9899).
    near_limit_at: Option<Instant>,
    near_limit_said: HashMap<PaneId, String>,
    /// The directories listed on other machines for the directory prompt,
    /// by machine and directory; `None` while ssh is still asking.
    dir_lists: DirLists,
    /// The directory chosen with the arrows under the directory prompt.
    dir_pick: Option<usize>,
    picker: Option<Picker>,
    /// The last copy mode search and its direction, for n and N.
    search: Option<(String, bool)>,
    /// When and where the left button went down last, to spot double clicks.
    last_click: Option<(Instant, Position)>,
    quit: bool,
    /// The layout just before its last pane went, for `last`: a session
    /// whose last shell exited has no panes left to save when it ends.
    final_layout: Option<Saved>,
    /// When a terminal attached here last gave a key or click: pushes
    /// wait while the user is at it (`push::Push::quiet`).
    user_at: Option<Instant>,
    /// When each pane last pushed each kind: a state that flickers pushes
    /// once (`PUSH_AGAIN`).
    pushed: HashMap<(PaneId, String), Instant>,
}

impl App {
    /// Starts with one pane and runs until the last pane is closed or the
    /// server is told to shut down.
    pub fn run(
        events: Sender<AppEvent>,
        rx: &Receiver<AppEvent>,
        socket: PathBuf,
        listener: RawFd,
        handover: Option<Handover>,
    ) -> Result<()> {
        let (config, config_error) = Config::load();
        let config_note = config_error
            .as_ref()
            .map(|e| format!("config ignored: {e}"))
            .or_else(|| config.hook_problems());
        if let Some(e) = &config_error {
            eprintln!("config: {e}");
        }
        let body = screen_layout(DEFAULT_SCREEN, &config.bars, &config.spacing).body;

        let mut app = App {
            desktop: Default::default(),
            panes: HashMap::new(),
            ws: Workspace::empty(),
            workspace: 1,
            hidden: BTreeMap::new(),
            next_id: 0,
            screen: DEFAULT_SCREEN,
            body,
            clients: Vec::new(),
            attached: 0,
            origin: None,
            active: None,
            taps: HashMap::new(),
            watchers: HashSet::new(),
            hosting: false,
            carried: HashMap::new(),
            carried_until: None,
            accounts_named: None,
            place_logins: None,
            account_dialogs: HashMap::new(),
            renewer: None,
            logins_checked: None,
            dead_logins: HashSet::new(),
            ending_logins: HashSet::new(),
            told: HashMap::new(),
            hide_old: true,
            show_archive: false,
            conns: HashMap::new(),
            next_client_id: 0,
            socket,
            moved: HashMap::new(),
            places: Arc::default(),
            marks: load_marks(),
            list_query: None,
            inbox_answer: String::new(),
            review: None,
            notepad: None,
            context: None,
            activity: Default::default(),
            away_since: None,
            recap_since: None,
            inbox_on: None,
            popups: BTreeMap::new(),
            popup: None,
            popup_shown: false,
            popup_full: false,
            plugins: Arc::default(),
            own_plugins: Vec::new(),
            broken_plugins: Vec::new(),
            plugin_status: Arc::default(),
            screen_ask: None,
            screen_use: crate::screen::Grant::default(),
            by: None,
            keeper: false,
            session_id: persist::new_session_id(),
            noted: HashMap::new(),
            confirm_archive: None,
            reuse: None,
            watched_hosts: Arc::default(),
            first_shell: None,
            agents: HashMap::new(),
            unseen: HashSet::new(),
            resume_later: BTreeMap::new(),
            resume_note: None,
            sidebar: None,
            focus_mode: false,
            listener,
            upgrade_to: None,
            old_sockets: Vec::new(),
            git: None,
            files: FileTree::default(),
            sidebar_scroll: 0,
            current_focus: None,
            last_focus: None,
            state_path: persist::path().ok(),
            followed: None,
            last_saved: String::new(),
            last_save_at: Instant::now(),
            scrollback_at: HashMap::new(),
            hook_seen: None,
            last_scrollback_at: Instant::now(),
            events,
            title: shell_name(),
            config,
            config_note,
            mode: Mode::Normal,
            drag: None,
            divider: Vec::new(),
            selection: None,
            copy: None,
            jump: None,
            flash: None,
            banner: None,
            confirm_target: None,
            confirm_list: Vec::new(),
            new_session: None,
            offer_keeper: false,
            mailbox: Vec::new(),
            mail_sent: HashMap::new(),
            entered: Vec::new(),
            keeper_told: HashMap::new(),
            mail_seq: 0,
            mail_held: HashSet::new(),
            mail_told: HashSet::new(),
            mail_log: Vec::new(),
            pings: Vec::new(),
            mirror_running: Default::default(),
            mirror_checked: None,
            mirror_sent: None,
            mirror_print: 0,
            prompt: None,
            dir_lists: Arc::default(),
            accounts: BTreeMap::new(),
            switching: HashMap::new(),
            resumed: HashMap::new(),
            agent_start: None,
            waiting_agents: None,
            used_up_seen: HashMap::new(),
            account_choices: Vec::new(),
            measuring_usage: None,
            near_limit_at: None,
            near_limit_said: HashMap::new(),
            dir_pick: None,
            picker: None,
            search: None,
            last_click: None,
            quit: false,
            final_layout: None,
            user_at: None,
            pushed: HashMap::new(),
        };
        app.apply_theme();
        app.sync_boot();
        app.load_plugins();
        crate::plugin::watch_statuses(Arc::clone(&app.plugins), Arc::clone(&app.plugin_status));
        *app.watched_hosts.lock_ok() = app.config.hosts.clone();
        watch_places(Arc::clone(&app.places), Arc::clone(&app.watched_hosts));
        match handover {
            Some(handover) => app.adopt(handover),
            None => app.restore(),
        }
        if app.panes.is_empty() {
            app.start_fresh()?;
        }
        app.event_loop(rx);
        if app.config.notifications == Notifications::System {
            crate::desktop::send_before_exit(app.desktop.finish(Instant::now()));
        }
        for mut client in app.clients.drain(..) {
            let _ = client.send(&ServerMsg::Exited);
        }
        for link in &app.old_sockets {
            let _ = std::fs::remove_file(link);
        }
        // Ended on purpose: kept in the save file `last` instead, from where
        // `imkr restore` brings it back. A session whose last shell exited
        // keeps the layout it had just before.
        // Stopped with the machine: the saved layout stays as it was before
        // the shells died, and the next server brings it back.
        if crate::server::stopped() {
            return Ok(());
        }
        app.save_scrollback(true);
        let layout = if app.panes.is_empty() {
            app.final_layout.take()
        } else {
            Some(app.saved())
        };
        if let Some(layout) = layout
            && let Err(e) = persist::keep_in_last(&protocol::session_name(), layout)
        {
            eprintln!("could not keep the session in the last save: {e:#}");
        }
        // The session was ended on purpose, there is nothing to bring back.
        if let Some(path) = &app.state_path {
            persist::remove(path);
        }
        Ok(())
    }

    /// One shell in workspace 1.
    fn start_fresh(&mut self) -> Result<()> {
        // History of a session by this name before is no one's now.
        if let Some(path) = &self.state_path {
            persist::prune_scrollback(path, &[]);
        }
        let inner = pane_inner(self.body);
        let first = Pane::spawn(
            Spawn {
                id: 0,
                rows: inner.height,
                cols: inner.width,
                cwd: None,
                command: &[],
                socket: &self.socket,
                accounts: &self.accounts,
            },
            self.events.clone(),
        )?;
        self.panes.insert(0, first);
        self.ws = Workspace::new(0);
        self.workspace = 1;
        self.hidden.clear();
        self.next_id = 1;
        self.first_shell = Some(0);
        Ok(())
    }

    /// Brings back the layout saved before the server last died: every
    /// workspace, split and floating pane, each shell in its old directory,
    /// agents with their resume command typed in.
    fn restore(&mut self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        let saved = match persist::load(&path) {
            Ok(Some(saved)) => saved,
            Ok(None) => return,
            Err(e) => {
                eprintln!("not restoring the session: {e:#}");
                return;
            }
        };
        self.carry_idle(&saved);
        self.accounts = saved.accounts.clone();
        self.by = saved.by.clone();
        self.keeper = saved.keeper;
        if let Some(id) = &saved.id {
            self.session_id = id.clone();
        }

        let template = saved.template.clone();
        let resume_commands = self.config.resume_commands();
        // A template's agents ask for their account first, by agent, when
        // more than one is logged in (`ask_agent_account`).
        let ask_for = |command: &str| -> Option<String> {
            template.as_ref()?;
            let tool = command.split_whitespace().next()?;
            if !crate::account::TOOLS.contains(&tool) {
                return None;
            }
            let store = crate::account::Store::here().ok()?;
            let logged_in = store
                .of_tool(tool)
                .iter()
                .filter(|a| store.logged_in(a))
                .count();
            (logged_in > 1).then(|| tool.to_owned())
        };
        let mut asking: BTreeMap<String, Vec<(PaneId, String)>> = BTreeMap::new();
        let mut lost: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut workspaces = saved.workspaces;
        for ws in workspaces.values_mut() {
            for (id, rect) in ws.rects(self.body) {
                let mut spec = saved.panes.get(&id).cloned().unwrap_or_default();
                spec.command = spec
                    .command
                    .map(|c| self.config.expand_agents(&c, &imkr_path()));
                let cwd = spec.cwd.as_deref().map(crate::template::home_dir);
                let inner = pane_inner(rect);
                let before = persist::read_scrollback(&path, id)
                    .filter(|text| !text.trim().is_empty())
                    .map(|text| restored_history(&text))
                    .unwrap_or_default();
                let spawned = Pane::spawn_after(
                    Spawn {
                        id,
                        rows: inner.height,
                        cols: inner.width,
                        cwd: cwd.as_deref(),
                        command: &[],
                        socket: &self.socket,
                        accounts: &spec.accounts,
                    },
                    &before,
                    self.events.clone(),
                );
                match spawned {
                    Ok(mut pane) => {
                        pane.notes = spec.notes.clone();
                        let resume = match self.config.resume {
                            config::Resume::Off => None,
                            _ => spec.resume_command(&resume_commands),
                        };
                        // An agent that cannot be picked up again is said,
                        // not dropped without a word (#1357): Codex had no
                        // session id before its hooks, and came back as a
                        // bare shell every time.
                        if resume.is_none()
                            && self.config.resume != config::Resume::Off
                            && let Some(agent) = &spec.agent
                        {
                            lost.push(format!("{agent} in pane {id}"));
                        }
                        // Brought back at boot, nobody is there to watch an
                        // agent start: shells only (#9619), and the agents
                        // when the first client comes (#1357). Dropped here,
                        // the next save knew only the shell and they were
                        // gone for good.
                        let resume = match (resume, &spec.agent) {
                            (Some(line), Some(agent)) if crate::boot::at_boot() => {
                                self.resume_later.insert(id, (agent.clone(), line));
                                None
                            }
                            (resume, _) => resume,
                        };
                        // A template's command always starts; a resume only
                        // with the user's Enter when they asked for that.
                        if resume.is_none()
                            && let Some(command) = &spec.command
                            && let Some(tool) = ask_for(command)
                        {
                            asking.entry(tool).or_default().push((id, command.clone()));
                        } else if let Some(command) = resume.clone().or(spec.command.clone()) {
                            let enter =
                                resume.is_none() || self.config.resume == config::Resume::Auto;
                            let line = if enter {
                                format!("{command}\r")
                            } else {
                                command
                            };
                            let _ = pane.write(line.as_bytes());
                        }
                        pane.session = spec.session.clone();
                        pane.name = spec.name.clone();
                        self.panes.insert(id, pane);
                    }
                    Err(e) => {
                        eprintln!("could not restore pane {id}: {e:#}");
                        failed.push(format!("pane {id} did not start: {e:#}"));
                        ws.remove(id);
                    }
                }
            }
        }
        let kept: Vec<PaneId> = self.panes.keys().copied().collect();
        persist::prune_scrollback(&path, &kept);
        // Said where it is seen, not only in the log: a session whose panes
        // could not start came up as a bare shell, or as nothing at all.
        let failed = (!failed.is_empty()).then(|| failed.join(" — "));
        if !self.install(workspaces, saved.active) {
            self.flash = failed;
            return;
        }
        let mut asking = asking.into_iter().map(|(tool, panes)| AgentStart {
            tools: vec![tool],
            panes,
            keeper: None,
        });
        if let Some(first) = asking.next() {
            self.waiting_agents = asking.next();
            self.ask_agent_account(first);
        }
        let count = self.panes.len();
        let panes = if count == 1 { "pane" } else { "panes" };
        let mut flash = match template {
            Some(template) => format!("started {count} {panes} from template {template}"),
            None => format!("restored {count} {panes} from before the restart"),
        };
        if let Some(failed) = failed {
            flash = format!("{flash} — {failed}");
        }
        if let Some(note) = not_resumed(&lost) {
            eprintln!("{note}");
            flash = format!("{flash} — {note}");
            if crate::boot::at_boot() {
                self.resume_note = Some(note);
            }
        }
        self.flash = Some(flash);
    }

    /// Starts the agents that came back at boot without them (#1357), now
    /// that someone is there to see them: only into panes whose shell
    /// still stands in front, and with the user's Enter where `resume` is
    /// `ask`.
    fn resume_left_over(&mut self) {
        let waiting = std::mem::take(&mut self.resume_later);
        let mut started = 0;
        for (id, (_, line)) in waiting {
            let Some(pane) = self.panes.get_mut(&id) else {
                continue;
            };
            if !pane.shell_in_front() {
                continue;
            }
            let line = if self.config.resume == config::Resume::Auto {
                format!("{line}\r")
            } else {
                line
            };
            if pane.write(line.as_bytes()).is_ok() {
                started += 1;
            }
        }
        let note = self.resume_note.take();
        let started = (started > 0).then(|| {
            let agents = if started == 1 { "agent" } else { "agents" };
            format!("{started} {agents} from before the restart picked up again")
        });
        let said: Vec<String> = started.into_iter().chain(note).collect();
        if !said.is_empty() {
            self.flash = Some(said.join(" — "));
        }
    }

    /// Shows `active` of `workspaces`, or the first if it is gone, and
    /// keeps the others hidden. False when no workspace has panes.
    fn install(&mut self, mut workspaces: BTreeMap<u8, Workspace>, active: u8) -> bool {
        workspaces.retain(|_, ws| !ws.is_empty());
        self.next_id = self.panes.keys().max().map_or(0, |id| id + 1);
        let active = if workspaces.contains_key(&active) {
            Some(active)
        } else {
            workspaces.keys().next().copied()
        };
        let Some(active) = active else {
            return false;
        };
        self.ws = workspaces.remove(&active).expect("checked above");
        self.workspace = active;
        self.hidden = workspaces;
        true
    }

    /// How long this session's agents have been quiet, in seconds: 0 while
    /// one works or waits, `None` without agents.
    fn quiet_for(&self) -> Option<u64> {
        let mut quiet: Option<u64> = None;
        for (state, since) in self.agents.values() {
            let secs = match state {
                AgentState::Working | AgentState::Blocked => 0,
                _ => since.elapsed().as_secs(),
            };
            quiet = Some(quiet.map_or(secs, |q| q.min(secs)));
        }
        quiet
    }

    /// Keeps since when the agents of `saved` were idle, see `carried`.
    fn carry_idle(&mut self, saved: &Saved) {
        self.carried = saved
            .panes
            .iter()
            .filter_map(|(&id, pane)| Some((id, pane.idle_since?)))
            .collect();
        self.carried_until = Some(Instant::now() + CARRIED_FOR);
    }

    /// Takes over from the server before `imkr update`: its panes with
    /// their processes and screens, its layout and its attached client.
    fn adopt(&mut self, handover: Handover) {
        self.screen = Rect::new(0, 0, handover.screen.0, handover.screen.1);
        self.focus_mode = handover.focus_mode;
        self.unseen.extend(handover.unseen.iter().copied());
        self.resume_later.extend(handover.resume_later.clone());
        self.resume_note = handover.resume_note.clone();
        self.mail_log.extend(handover.mail_log.iter().cloned());
        self.pings.extend(handover.pings.iter().cloned());
        self.mailbox.extend(handover.mail.iter().cloned());
        self.mail_seq = self
            .mail_log
            .iter()
            .map(|n| n.seq)
            .chain(self.mailbox.iter().map(|m| m.seq))
            .max()
            .unwrap_or(0)
            .max(self.mail_seq);
        // A server from before knew only pane and text; those get a note
        // and a number here, so the message pane can follow them (#9379).
        if handover.mail.is_empty() {
            for (pane, text) in &handover.mailbox {
                self.post_mail(*pane, "", text, text.clone());
            }
        }
        let saved = handover.saved;
        self.carry_idle(&saved);
        self.accounts = saved.accounts.clone();
        self.by = saved.by.clone();
        self.keeper = saved.keeper;
        if let Some(id) = &saved.id {
            self.session_id = id.clone();
        }
        let mut handed = handover.panes;
        let mut workspaces = saved.workspaces;
        for ws in workspaces.values_mut() {
            for id in ws.panes() {
                let spec = saved.panes.get(&id).cloned().unwrap_or_default();
                match handed
                    .remove(&id)
                    .map(|p| Pane::adopt(id, &p, self.events.clone()))
                {
                    Some(Ok(mut pane)) => {
                        pane.session = spec.session;
                        pane.name = spec.name;
                        pane.accounts = spec.accounts;
                        pane.notes = spec.notes;
                        self.panes.insert(id, pane);
                    }
                    Some(Err(e)) => {
                        eprintln!("update: could not take over pane {id}: {e:#}");
                        ws.remove(id);
                    }
                    None => ws.remove(id),
                }
            }
        }
        for (name, id, title) in handover.popups {
            let Some(rest) = handed.remove(&id) else {
                continue;
            };
            match Pane::adopt(id, &rest, self.events.clone()) {
                Ok(pane) => {
                    self.panes.insert(id, pane);
                    self.popups.insert(name, Popup { pane: id, title });
                }
                Err(e) => eprintln!("update: could not take over popup {name}: {e:#}"),
            }
        }
        self.popup_full = handover.popup_full;
        if let Some((name, shown)) = handover.popup
            && self.popups.contains_key(&name)
        {
            self.popup = Some(name);
            self.popup_shown = shown;
        }
        // A pane without a place in the layout ends like a closed one.
        for (id, rest) in handed {
            if let Ok(pane) = Pane::adopt(id, &rest, self.events.clone()) {
                drop(pane);
            }
        }
        if !self.install(workspaces, saved.active) {
            return;
        }
        (_, self.body, self.sidebar) = self.areas(self.screen);
        let mut clients = handover.clients;
        // A server from before several clients hands over just one.
        if clients.is_empty()
            && let Some(fd) = handover.client
        {
            clients.push(upgrade::HandoverClient {
                fd,
                size: handover.screen,
                caps: handover.caps,
                workspace: 0,
            });
        }
        for handed in clients {
            let _ = upgrade::set_cloexec(handed.fd, true);
            // SAFETY: the server before handed this connection over.
            let stream = unsafe { UnixStream::from_raw_fd(handed.fd) };
            let id = self.next_client_id;
            if let Err(e) = self.connect(stream).and_then(|()| self.attach(id, false)) {
                eprintln!("update: could not keep a client: {e:#}");
                continue;
            }
            if let Some(client) = self.clients.iter_mut().find(|c| c.id == id) {
                client.caps = handed.caps;
                client.size = Rect::new(0, 0, handed.size.0, handed.size.1);
                if handed.workspace != 0 {
                    client.workspace = handed.workspace;
                }
            }
        }
        // Drawn afresh: the new terminal state knows nothing of what the
        // clients show.
        self.fit_screen(true);
        self.flash = Some(format!(
            "updated to imkr {}, {} panes kept",
            env!("CARGO_PKG_VERSION"),
            self.panes.len()
        ));
    }

    /// Becomes the binary at `exe` with the session kept, see `upgrade`.
    /// Returns only if that fails.
    fn upgrade(&mut self, exe: &std::path::Path) {
        let mut panes = BTreeMap::new();
        for (&id, pane) in &self.panes {
            let Some(handed) = pane.handover() else {
                self.flash = Some(format!("update: pane {id} cannot be handed over"));
                return;
            };
            panes.insert(id, handed);
        }
        let clients: Vec<_> = self
            .clients
            .iter()
            .map(|c| upgrade::HandoverClient {
                fd: c.stream.as_raw_fd(),
                size: (c.size.width, c.size.height),
                caps: c.caps.clone(),
                workspace: c.workspace,
            })
            .collect();
        let handover = Handover {
            listener: self.listener,
            client: clients.first().map(|c| c.fd),
            screen: (self.screen.width, self.screen.height),
            caps: clients.first().map(|c| c.caps.clone()).unwrap_or_default(),
            clients,
            popups: self
                .popups
                .iter()
                .map(|(name, p)| (name.clone(), p.pane, p.title.clone()))
                .collect(),
            popup: self.popup.clone().map(|name| (name, self.popup_shown)),
            popup_full: self.popup_full,
            focus_mode: self.focus_mode,
            unseen: self.unseen.iter().copied().collect(),
            resume_later: self.resume_later.clone(),
            resume_note: self.resume_note.clone(),
            mailbox: self
                .mailbox
                .iter()
                .map(|m| (m.pane, m.text.clone()))
                .collect(),
            mail: self.mailbox.clone(),
            mail_log: self.mail_log.clone(),
            pings: self.pings.clone(),
            saved: self.saved(),
            panes,
        };
        let e = upgrade::exec(exe, &self.socket, &handover);
        eprintln!("update failed: {e:#}");
        self.flash = Some(format!("update failed: {e:#}"));
    }

    /// The layout as `persist` saves it.
    fn saved(&self) -> Saved {
        let mut workspaces = self.hidden.clone();
        workspaces.insert(self.workspace, self.ws.clone());
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        let panes = self
            .panes
            .iter()
            .filter(|(id, _)| !popups.contains(id))
            .map(|(&id, pane)| {
                let argv = pane.foreground_argv();
                let saved = SavedPane {
                    cwd: pane.cwd(),
                    // One waiting to be picked up again is still there.
                    agent: agent::agent_name(&argv)
                        .or_else(|| self.resume_later.get(&id).map(|(a, _)| a.clone())),
                    session: pane.session.clone(),
                    name: pane.name.clone(),
                    command: hosted_command(&argv),
                    idle_since: self
                        .agents
                        .get(&id)
                        .filter(|(state, _)| *state == AgentState::Idle)
                        .map(|(_, since)| unix_now().saturating_sub(since.elapsed().as_secs())),
                    accounts: pane.accounts.clone(),
                    notes: pane.notes.clone(),
                };
                (id, saved)
            })
            .collect();
        let mut saved = Saved::new(self.workspace, workspaces, panes);
        saved.accounts = self.accounts.clone();
        saved.by = self.by.clone();
        saved.keeper = self.keeper;
        saved.id = Some(self.session_id.clone());
        saved
    }

    /// Saves the layout when it changed, at most once a second.
    fn save_state(&mut self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        // Its panes are dying with it, a layout without them is not worth keeping.
        if crate::server::stopped() {
            return;
        }
        if self.last_save_at.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_save_at = Instant::now();

        let Ok(json) = persist::to_json(&self.saved()) else {
            return;
        };
        if json == self.last_saved {
            return;
        }
        match persist::write(&path, &json) {
            Ok(()) => self.last_saved = json,
            Err(e) => eprintln!("could not save the session: {e:#}"),
        }
    }

    /// Keeps the history of every pane that wrote something since the last
    /// time, every `SCROLLBACK_EVERY` or `now`, for `restore`. Files of
    /// panes gone are left: at a shutdown the shells may die before the
    /// server, `restore` drops what it does not need.
    fn save_scrollback(&mut self, now: bool) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        if !now && self.last_scrollback_at.elapsed() < SCROLLBACK_EVERY {
            return;
        }
        self.last_scrollback_at = Instant::now();
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        for (&id, pane) in &self.panes {
            let written = self.scrollback_at.get(&id);
            if popups.contains(&id) || written.is_some_and(|&at| at >= pane.last_output()) {
                continue;
            }
            match persist::write_scrollback(&path, id, &pane.read(Some(SCROLLBACK_KEPT))) {
                Ok(()) => {
                    self.scrollback_at.insert(id, Instant::now());
                }
                Err(e) => eprintln!("could not keep the history of pane {id}: {e:#}"),
            }
        }
    }

    fn event_loop(&mut self, rx: &Receiver<AppEvent>) {
        let mut last_upkeep: Option<Instant> = None;
        while !self.quit && !crate::server::stopped() {
            (_, self.body, self.sidebar) = self.areas(self.screen);
            self.sync_sizes();
            // What looks at agents, git and files, at most every UPKEEP:
            // a burst of output would run it a thousand times a second.
            if last_upkeep.is_none_or(|at| at.elapsed() >= UPKEEP) {
                last_upkeep = Some(Instant::now());
                self.update_agents();
                self.check_hooks();
                self.refresh_git();
                self.refresh_files();
                self.follow_omarchy();
                self.pass_on_alerts();
                if self.config.notifications == Notifications::System {
                    crate::desktop::send(self.desktop.drain(Instant::now()));
                } else {
                    self.desktop.discard_pending();
                }
                self.screen_use = crate::screen::grant();
                if *self.watched_hosts.lock_ok() != self.config.hosts {
                    *self.watched_hosts.lock_ok() = self.config.hosts.clone();
                }
                self.save_state();
                self.save_scrollback(false);
            }
            self.track_focus();
            self.sync_graphics();
            self.scroll_sidebar_to_selection();
            if self.config.renumber_windows {
                self.renumber_windows();
            }
            self.render();
            let rendered = Instant::now();

            // Block for the next event, then take everything else that is
            // already queued, so a burst of output costs one redraw.
            let event = match self.mode {
                Mode::Repeat(until, _) => {
                    match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        Ok(event) => event,
                        Err(RecvTimeoutError::Timeout) => {
                            self.mode = Mode::Normal;
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                // Wake up now and then to notice agents going quiet.
                _ => match rx.recv_timeout(TICK) {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => {
                        last_upkeep = None;
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            };
            let mut input = is_input(&event);
            self.handle(event);
            // Output alone waits for the rest of the frame, so programs that
            // print fast are drawn at FRAME, not at every read; what the
            // user does is drawn right away.
            loop {
                let next = if input {
                    rx.try_recv().map_err(|_| ())
                } else {
                    let left = FRAME.saturating_sub(rendered.elapsed());
                    rx.recv_timeout(left).map_err(|_| ())
                };
                let Ok(event) = next else { break };
                input |= is_input(&event);
                self.handle(event);
            }
            if input {
                last_upkeep = None;
            }
            if let Some(exe) = self.upgrade_to.take() {
                self.upgrade(&exe);
            }
        }
    }

    /// Gives every pty the size of the area inside its pane's border.
    fn sync_sizes(&mut self) {
        if let Some(id) = self.shown_popup() {
            let inner = pane_inner(self.popup_rect());
            if let Some(pane) = self.panes.get_mut(&id) {
                let _ = pane.resize(inner.height, inner.width);
            }
        }
        for (id, rect) in self.rects_of(&self.ws) {
            let inner = self.inner(rect);
            if let Some(pane) = self.panes.get_mut(&id).filter(|p| !p.tapped())
                && let Err(e) = pane.resize(inner.height, inner.width)
            {
                eprintln!("failed to resize pane {id}: {e:#}");
            }
        }
    }

    /// Draws the screen for every attached client. A client that cannot be
    /// written to anymore is dropped.
    fn render(&mut self) {
        if self.clients.is_empty() {
            return;
        }
        // Asked before taking the clients out, which makes them look detached.
        let graphics = self.graphics_enabled();
        self.attached = self.clients.len();
        self.origin = self.newest_origin();
        self.merge_plugins();
        let mut clients = std::mem::take(&mut self.clients);
        let resend = clients.iter().any(|c| c.caps.graphics && c.resend_images);
        let (data, _) = self.image_state(graphics, resend);
        let before = clients.len();
        // The active client last, so its window is the one shown after.
        let back = self.workspace;
        clients.sort_by_key(|c| Some(c.id) == self.active);
        clients.retain_mut(|client| {
            client.workspace = self.view(client.workspace);
            if client.terminal.draw(|frame| self.draw(frame)).is_err() {
                return false;
            }
            if graphics && client.caps.graphics {
                let wanted = self.image_places(graphics);
                let mut images = data.clone();
                placements(&mut images, &client.shown_images, &wanted);
                client.shown_images = wanted;
                client.resend_images = false;
                if !images.is_empty() && client.send(&ServerMsg::Output(images)).is_err() {
                    return false;
                }
            }
            // The terminal window's title names the workspace and the pane.
            let title = self.window_title_text();
            if title != client.window_title {
                let clean: String = title.chars().filter(|c| !c.is_control()).collect();
                let osc = format!("\x1b]2;{clean}\x07").into_bytes();
                if client.send(&ServerMsg::Output(osc)).is_err() {
                    return false;
                }
                client.window_title = title;
            }
            true
        });
        self.view(back);
        let lost = clients.len() < before;
        self.clients = clients;
        if lost {
            self.fit_screen(false);
        }
    }

    /// Shows window `n` for drawing or handling a client's input, when
    /// each client has its own; the window shown then. A window gone
    /// since leaves the current one.
    fn view(&mut self, n: u8) -> u8 {
        if self.config.own_window_per_client && n != self.workspace && self.hidden.contains_key(&n)
        {
            self.show(n);
        }
        self.workspace
    }

    /// After handling anything: the client typing now sees what it made
    /// the current window, others keep theirs.
    fn follow_active(&mut self) {
        let n = self.workspace;
        let all = !self.config.own_window_per_client;
        let active = self.active;
        for client in &mut self.clients {
            if all || Some(client.id) == active {
                client.workspace = n;
            }
        }
    }

    fn handle(&mut self, event: AppEvent) {
        let result = match event {
            AppEvent::PtyOutput => Ok(()),
            AppEvent::PtyExited(id) => {
                self.close(id);
                Ok(())
            }
            AppEvent::Clipboard(sequence) => {
                self.send_active(&sequence);
                self.flash = Some("copied to the clipboard".into());
                Ok(())
            }
            AppEvent::ClientConnected(stream) => self.connect(stream),
            AppEvent::ClientMsg(_, ClientMsg::KillServer) => {
                self.quit = true;
                Ok(())
            }
            AppEvent::ClientMsg(id, ClientMsg::Attach { alone }) => self.attach(id, alone),
            AppEvent::ClientMsg(id, ClientMsg::Caps(caps)) => {
                if let Some(text) = caps.banner.clone() {
                    self.banner = Some((text, caps.banner_at, Instant::now()));
                }
                if let Some(client) = self.client_mut(id) {
                    // Images the client does not know yet go out again.
                    client.resend_images |= caps.graphics && !client.caps.graphics;
                    client.caps = caps;
                }
                Ok(())
            }
            AppEvent::ClientMsg(id, ClientMsg::Request(Request::Tap { pane, watch, size })) => {
                self.tap(id, pane, watch, size)
            }
            AppEvent::ClientMsg(id, ClientMsg::Input(bytes)) => {
                if let Some(pane) = self.taps.get(&id).and_then(|p| self.panes.get_mut(p)) {
                    pane.note_input();
                    pane.note_typed(&bytes);
                    pane.write(&bytes)
                } else {
                    Ok(())
                }
            }
            AppEvent::ClientMsg(id, ClientMsg::Event(Event::Resize(cols, rows)))
                if self.taps.contains_key(&id) =>
            {
                let watching = self.watchers.contains(&id);
                match self.taps.get(&id).and_then(|p| self.panes.get_mut(p)) {
                    Some(pane) if !watching => pane.resize(rows, cols),
                    _ => Ok(()),
                }
            }
            AppEvent::ClientMsg(id, ClientMsg::Request(request)) => {
                let reply = self.request(request);
                match self.conns.get_mut(&id) {
                    Some(stream) => ServerMsg::Reply(reply).write_to(stream).map_err(Into::into),
                    None => Ok(()),
                }
            }
            AppEvent::ClientMsg(id, ClientMsg::Event(event)) if self.client_mut(id).is_some() => {
                self.active = Some(id);
                if matches!(event, Event::Key(_) | Event::Mouse(_) | Event::Paste(_)) {
                    let now = Instant::now();
                    self.user_at = Some(now);
                    if let Some(client) = self.client_mut(id) {
                        client.typed_at = Some(now);
                    }
                }
                if let Some(n) = self.client_mut(id).map(|c| c.workspace) {
                    self.view(n);
                }
                self.handle_event(event)
            }
            AppEvent::ClientMsg(..) => Ok(()),
            AppEvent::MoveIn(id, window) => {
                let reply = window.and_then(|(window, fds)| self.move_in(window, fds));
                match self.conns.get_mut(&id) {
                    Some(stream) => ServerMsg::Reply(reply).write_to(stream).map_err(Into::into),
                    None => Ok(()),
                }
            }
            AppEvent::ClientGone(id) => {
                self.conns.remove(&id);
                if let Some(pane) = self.taps.remove(&id).and_then(|p| self.panes.get(&p)) {
                    pane.untap(id);
                }
                self.watchers.remove(&id);
                if self.take_client(id).is_some() {
                    self.fit_screen(false);
                }
                Ok(())
            }
        };
        if let Err(e) = result {
            eprintln!("{e:#}");
        }
        self.follow_active();
    }

    /// Tells the terminals showing a pane elsewhere which agent runs in it
    /// and its state, when that changed, so the agent shows there as one.
    fn tell_taps(&mut self, seen: &HashMap<PaneId, (AgentState, Instant)>) {
        self.told
            .retain(|id, _| self.panes.get(id).is_some_and(Pane::tapped));
        for (&id, pane) in &self.panes {
            if !pane.tapped() {
                continue;
            }
            let now = seen
                .get(&id)
                .map(|&(state, _)| (pane.program().unwrap_or_else(|| "agent".into()), state));
            if self.told.get(&id) == Some(&now) {
                continue;
            }
            let agent = now
                .as_ref()
                .map(|(name, state)| (name.as_str(), state.name()));
            pane.tell_taps(&crate::links::remote_state(agent));
            self.told.insert(id, now);
        }
    }

    /// Shows pane `pane` on connection `id`, see `Request::Tap`.
    fn tap(
        &mut self,
        id: ClientId,
        pane: PaneId,
        watch: bool,
        size: Option<(u16, u16)>,
    ) -> Result<()> {
        let Some(stream) = self.conns.get_mut(&id) else {
            return Ok(());
        };
        let Some(shown) = self.panes.get_mut(&pane) else {
            return ServerMsg::Reply(Err(format!("no pane {pane}")))
                .write_to(stream)
                .map_err(Into::into);
        };
        if let Some((rows, cols)) = size.filter(|_| !watch) {
            shown.resize(rows, cols)?;
        }
        let (rows, cols) = shown.size();
        let reply = serde_json::json!({ "pane": pane, "rows": rows, "cols": cols });
        ServerMsg::Reply(Ok(reply)).write_to(stream)?;
        let mut stream = stream.try_clone()?;
        let (screen, output) = shown.tap(id, watch);
        self.taps.insert(id, pane);
        if watch {
            self.watchers.insert(id);
        }
        // The new terminal learns what runs in it with the next look.
        self.told.remove(&pane);
        thread::Builder::new()
            .name(format!("tap-{id}"))
            .spawn(move || {
                let mut send = |bytes| ServerMsg::Output(bytes).write_to(&mut stream);
                if send(screen).is_err() {
                    return;
                }
                for bytes in output {
                    if bytes.is_empty() {
                        // The pane ended: so does the window showing it.
                        let _ = ServerMsg::Exited.write_to(&mut stream);
                        break;
                    }
                    if send(bytes).is_err() {
                        return;
                    }
                }
                // Ended, or cut off for falling behind: the other side
                // connects again for a fresh screen.
                let _ = stream.shutdown(std::net::Shutdown::Both);
            })?;
        Ok(())
    }

    /// Starts reading from a new connection. It only shows the session once
    /// it sends `ClientMsg::Attach`, so scripts can make requests without
    /// taking the screen from the attached client.
    fn connect(&mut self, stream: UnixStream) -> Result<()> {
        let id = self.next_client_id;
        self.next_client_id += 1;

        let mut reader = stream.try_clone()?;
        let events = self.events.clone();
        thread::Builder::new()
            .name(format!("client-{id}"))
            .spawn(move || {
                while let Ok(Some(msg)) = ClientMsg::read_from(&mut reader) {
                    let event = match msg {
                        // The descriptors come right after the frame and
                        // must be taken off the socket before reading on.
                        ClientMsg::Move(json) => {
                            AppEvent::MoveIn(id, receive_window(&reader, &json))
                        }
                        msg => AppEvent::ClientMsg(id, msg),
                    };
                    if events.send(event).is_err() {
                        return;
                    }
                }
                let _ = events.send(AppEvent::ClientGone(id));
            })?;
        self.conns.insert(id, stream);
        Ok(())
    }

    /// Attaches connection `id`, next to the clients attached already, or
    /// in their place with `alone`. Its size comes with its first resize.
    fn attach(&mut self, id: ClientId, alone: bool) -> Result<()> {
        if self.client_mut(id).is_some() {
            return Ok(());
        }
        let Some(stream) = self.conns.get(&id) else {
            return Ok(());
        };
        let stream = stream.try_clone()?;
        if alone {
            let others: Vec<ClientId> = self.clients.iter().map(|c| c.id).collect();
            for other in others {
                self.detach(other);
            }
        }
        // A template's agents waiting for their account still ask.
        if self.clients.is_empty() && self.agent_start.is_none() {
            self.mode = Mode::Normal;
        }
        let terminal = Client::terminal_for(&stream, self.screen)?;
        self.clients.push(Client {
            id,
            stream,
            terminal,
            size: self.screen,
            caps: Caps::default(),
            window_title: String::new(),
            shown_images: HashMap::new(),
            resend_images: true,
            workspace: self.workspace,
            typed_at: None,
        });
        self.run_hooks("attach", Vec::new());
        if self.clients.len() == 1 && (!self.resume_later.is_empty() || self.resume_note.is_some())
        {
            self.resume_left_over();
        }
        // Back after a while: what the agents did meanwhile.
        if self.clients.len() == 1
            && let Some(since) = self.away_since.take()
            && unix_now().saturating_sub(since) >= 60
        {
            self.recap_since = Some(since);
            if !self.recap_items(since).0.is_empty() {
                self.mode = Mode::Recap(since, 0);
            }
        }
        Ok(())
    }

    /// Detaches client `id`; the others stay.
    fn detach(&mut self, id: ClientId) {
        if let Some(mut client) = self.take_client(id) {
            let _ = client.send(&ServerMsg::Detached);
            self.fit_screen(false);
            self.run_hooks("detach", Vec::new());
        }
    }

    /// Runs the hooks of what changed since the last look: agent states,
    /// panes opened and closed, the window shown.
    fn check_hooks(&mut self) {
        let plugin_hooks = self
            .plugins
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.from.is_none() && !p.hooks.is_empty());
        if self.config.hooks.is_empty() && !plugin_hooks {
            self.hook_seen = None;
            return;
        }
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        let now: HookPanes = self
            .panes
            .iter()
            .filter(|(id, _)| !popups.contains(id))
            .map(|(&id, pane)| {
                let state = self.shown_state(id).map(AgentState::name).unwrap_or("");
                let program = pane
                    .name
                    .clone()
                    .or_else(|| pane.program())
                    .unwrap_or_default();
                (
                    id,
                    (
                        state.to_owned(),
                        program,
                        self.workspace_of(id).unwrap_or(0),
                    ),
                )
            })
            .collect();
        let Some((seen, window)) = self.hook_seen.replace((now.clone(), self.workspace)) else {
            return;
        };
        let pane_env = |id: PaneId, (state, program, window): &(String, String, u8)| {
            vec![
                ("IMKR_HOOK_PANE", id.to_string()),
                ("IMKR_HOOK_PROGRAM", program.clone()),
                ("IMKR_HOOK_STATE", state.clone()),
                ("IMKR_HOOK_WINDOW", window.to_string()),
            ]
        };
        for (&id, info) in &now {
            match seen.get(&id) {
                None => self.run_hooks("pane-opened", pane_env(id, info)),
                Some(was) if was.0 != info.0 && !info.0.is_empty() => {
                    self.run_hooks(&info.0, pane_env(id, info));
                }
                Some(_) => {}
            }
        }
        for (&id, info) in &seen {
            if !now.contains_key(&id) {
                self.run_hooks("pane-closed", pane_env(id, info));
            }
        }
        if window != self.workspace {
            let env = vec![("IMKR_HOOK_WINDOW", self.workspace.to_string())];
            self.run_hooks("window", env);
        }
    }

    /// Starts the hooks `on` `event` in the background, unseen, with `env`.
    fn run_hooks(&self, event: &str, env: Vec<(&str, String)>) {
        use std::os::unix::process::CommandExt;
        let plugins = self.plugins.lock_ok().clone();
        let from_plugins = plugins
            .iter()
            .filter(|p| p.from.is_none())
            .flat_map(|p| p.hooks.iter());
        for hook in self
            .config
            .hooks
            .iter()
            .chain(from_plugins)
            .filter(|hook| hook.on == event)
        {
            let mut command = std::process::Command::new("sh");
            command
                .arg("-c")
                .arg(&hook.run)
                .env("IMKR_EVENT", event)
                .env("IMKR_SESSION", protocol::session_name())
                .env("IMKR_SOCKET", &self.socket)
                .envs(env.iter().map(|(k, v)| (*k, v)))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .process_group(0);
            match command.spawn() {
                Ok(mut child) => {
                    thread::spawn(move || child.wait());
                }
                Err(e) => eprintln!("hook {:?} on {event}: {e}", hook.run),
            }
        }
    }

    /// Detaches the client whose input is handled now.
    fn detach_active(&mut self) {
        if let Some(id) = self.active {
            self.detach(id);
        }
    }

    /// Detaches every client but the one whose input is handled now, like
    /// `imkr attach -d` from inside: the session shows at this terminal's size
    /// again instead of the smallest one's. The others' sessions keep running.
    fn detach_others(&mut self) {
        let others: Vec<ClientId> = self
            .clients
            .iter()
            .map(|c| c.id)
            .filter(|&id| Some(id) != self.active)
            .collect();
        for &id in &others {
            self.detach(id);
        }
        self.flash = Some(match others.len() {
            0 => "no other terminal attached".to_string(),
            1 => "detached 1 other terminal, this one sets the size".to_string(),
            n => format!("detached {n} other terminals, this one sets the size"),
        });
    }

    fn client_mut(&mut self, id: ClientId) -> Option<&mut Client> {
        self.clients.iter_mut().find(|c| c.id == id)
    }

    fn take_client(&mut self, id: ClientId) -> Option<Client> {
        let i = self.clients.iter().position(|c| c.id == id)?;
        let client = self.clients.remove(i);
        if self.clients.is_empty() {
            self.away_since = Some(unix_now());
        }
        Some(client)
    }

    /// The agents that did something since `since`, waiting ones first:
    /// each with its panes and what it did when, as `13:02 ● · 13:20 ✦`.
    fn recap_items(&self, since: u64) -> (Vec<PaneId>, Vec<menu::MenuItem>) {
        let mut panes: Vec<PaneId> = Vec::new();
        for &(at, id, _) in &self.activity {
            if at >= since && !panes.contains(&id) && self.panes.contains_key(&id) {
                panes.push(id);
            }
        }
        panes.sort_by_key(|id| self.shown_state(*id).map(sidebar::urgency));
        let items = panes
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let state = self.shown_state(id);
                let program = self.pane_who(id).unwrap_or_default();
                let window = self.window_name_of(id).unwrap_or_default();
                let n = self.workspace_of(id).unwrap_or(0);
                let what: Vec<String> = self
                    .activity
                    .iter()
                    .filter(|&&(at, pane, _)| pane == id && at >= since)
                    .map(|&(at, _, state)| {
                        let time = protocol::chrono_like(at).unwrap_or_default();
                        format!("{time} {}", state.symbol())
                    })
                    .collect();
                // The last few, the line has room for no more.
                let what = what[what.len().saturating_sub(6)..].join(" · ");
                menu::MenuItem {
                    key: list_key_char(i),
                    title: format!(
                        "{} {n} {window} › {program}",
                        state.map_or(" ", AgentState::symbol)
                    ),
                    hint: what,
                    danger: state == Some(AgentState::Blocked),
                    apart: false,
                    color: state.and_then(|s| sidebar::state_style(s).fg),
                    group: None,
                    marks: Vec::new(),
                }
            })
            .collect();
        (panes, items)
    }

    /// Enter or a digit goes to that agent.
    fn recap_key(&mut self, key: KeyEvent, since: u64, selected: usize) {
        let (panes, _) = self.recap_items(since);
        let count = panes.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Recap(since, (selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Recap(since, (selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        if let Some(&id) = panes.get(pick) {
            self.reveal(id);
        }
    }

    /// Opens the recap of what happened since the last time away, if
    /// anything did.
    fn open_recap(&mut self) {
        let Some(since) = self.recap_since.or(self.away_since) else {
            self.flash = Some("no time away yet to look back on".into());
            return;
        };
        if self.recap_items(since).0.is_empty() {
            self.flash = Some("no agent did anything while you were away".into());
            return;
        }
        self.mode = Mode::Recap(since, 0);
    }

    /// Sends `bytes` to every attached client, e.g. a bell.
    fn broadcast(&mut self, bytes: &[u8]) {
        for client in &mut self.clients {
            let _ = client.send(&ServerMsg::Output(bytes.to_vec()));
        }
    }

    /// Sends `bytes` to the client whose input is handled now, or to all if
    /// that one is gone.
    /// Has the user's terminal open `url`, on the machine it runs on.
    fn open_link(&mut self, url: String) {
        let active = self.active;
        let Some(client) = self.clients.iter_mut().find(|c| Some(c.id) == active) else {
            return;
        };
        if !client.caps.open {
            self.flash = Some("this terminal's imkr cannot open links yet, reattach".into());
            return;
        }
        let _ = client.send(&ServerMsg::Open(url.clone()));
        self.flash = Some(format!("opening {url}"));
    }

    fn send_active(&mut self, bytes: &[u8]) {
        let active = self.active;
        match self.clients.iter_mut().find(|c| Some(c.id) == active) {
            Some(client) => {
                let _ = client.send(&ServerMsg::Output(bytes.to_vec()));
            }
            None => self.broadcast(bytes),
        }
    }

    /// Makes the shared screen as large as the smallest client and redraws
    /// every client whose screen changed, or all with `all`. Clients larger
    /// than the screen get the rest filled with dots, as in tmux.
    fn fit_screen(&mut self, all: bool) {
        let Some(width) = self.clients.iter().map(|c| c.size.width).min() else {
            return;
        };
        let height = self
            .clients
            .iter()
            .map(|c| c.size.height)
            .min()
            .unwrap_or(0);
        let screen = Rect::new(0, 0, width, height);
        let changed = screen != self.screen;
        self.screen = screen;
        for client in &mut self.clients {
            if !all && !changed && client.terminal.get_frame().area() == screen {
                continue;
            }
            let mut out = b"\x1b[H\x1b[2J".to_vec();
            out.extend_from_slice(&outside(client.size, screen));
            // Rebuilt rather than resized: resizing makes ratatui ask the tty
            // for its size. A new terminal draws everything again.
            let rebuilt = client
                .send(&ServerMsg::Output(out))
                .and_then(|()| Client::terminal_for(&client.stream, screen));
            match rebuilt {
                Ok(terminal) => {
                    client.terminal = terminal;
                    client.shown_images.clear();
                    client.resend_images = true;
                }
                Err(e) => eprintln!("client {}: {e:#}", client.id),
            }
        }
    }

    fn handle_event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Key(key) => self.handle_key(key),
            Event::Paste(text) => self.paste(&text),
            Event::Resize(cols, rows) => self.resize_screen(cols, rows),
            Event::Mouse(event) => self.mouse(event),
            _ => Ok(()),
        }
    }

    /// Answers a request from `imkr status`, `list`, `send` or `new`.
    fn request(&mut self, request: Request) -> Reply {
        match request {
            // Needs the connection, see `handle`.
            Request::Tap { .. } => Err("a tap is asked for on its own connection".into()),
            Request::Status {
                pane,
                state,
                session,
                transcript,
                reason,
                event,
                prompt,
            } => {
                // An agent in a pane that moved on still reports here.
                if let Some((socket, there)) = self.moved.get(&pane).cloned() {
                    let request = Request::Status {
                        pane: there,
                        state,
                        session,
                        transcript,
                        reason,
                        event,
                        prompt,
                    };
                    thread::spawn(move || crate::client::request_at(&socket, request));
                    return Ok(serde_json::json!({ "pane": pane, "moved": true }));
                }
                let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
                p.reported = state;
                p.failure = reason;
                // The agent took an input line: the only proof that what
                // was typed there really went off (#9379). What it took is
                // kept with it, because the count alone proved to be
                // forgeable (#1307).
                if event.as_deref() == Some(PROMPT_EVENT) {
                    p.note_prompt(prompt);
                }
                if session.is_some() {
                    p.session = session;
                }
                if transcript.is_some() {
                    p.transcript = transcript;
                }
                // It reported after a hand-over: the agent is there and
                // running its hooks, so the copy kept for it can go
                // (#1313). The hand-over's own report came before its
                // `TakeMail`, so this one is a later one.
                if handed_done(state) {
                    p.handed.clear();
                }
                if state.is_none() {
                    p.transcript = None;
                    p.meta = None;
                    // Its session ended (`SessionEnd`): whatever starts here
                    // next has to prove its own hook again, else messages
                    // would wait for a hook that never comes (#9379).
                    p.takes_mail = false;
                    // What the old session took proves nothing about what
                    // is typed to the new one (#1307).
                    p.submitted.clear();
                }
                if state.is_none() {
                    // Its session ended before it acted on what its hook
                    // fetched: that mail goes back and is said out loud
                    // (#1313).
                    self.give_back_mail(pane, "its agent's session ended first");
                }
                self.note_sitting(pane);
                Ok(serde_json::json!({ "pane": pane }))
            }
            Request::Notify { text, title, pane } => {
                let title = match (title, pane) {
                    (Some(title), _) => title,
                    (None, Some(id)) => self.pane_who(id).unwrap_or_else(|| "imkr".into()),
                    (None, None) => "imkr".into(),
                };
                self.flash = Some(format!("{title}: {text}"));
                self.send_notification(&title, &text);
                Ok(serde_json::json!({ "notified": true }))
            }
            Request::List => Ok(self.list()),
            Request::Rename { target, name } => self.rename(target, name),
            Request::Note { pane, text } => {
                let id = pane.unwrap_or(self.ws.focus);
                let pane = self.panes.get_mut(&id).ok_or(format!("no pane {id}"))?;
                if let Some(text) = text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()) {
                    pane.notes.push(crate::persist::Note { text, sent: false });
                }
                Ok(serde_json::json!({ "pane": id, "notes": pane.notes }))
            }
            Request::Popup {
                name,
                title,
                command,
                cwd,
            } => {
                self.toggle_popup(&name, title, &command, cwd.as_deref())
                    .map_err(|e| format!("{e:#}"))?;
                Ok(serde_json::json!({ "popup": name, "shown": self.popup_shown }))
            }
            Request::Places => {
                let hosts: Vec<protocol::HostInfo> = self
                    .places
                    .lock()
                    .unwrap()
                    .hosts
                    .iter()
                    .filter_map(|(host, sessions)| {
                        Some(protocol::HostInfo {
                            host: host.clone(),
                            sessions: sessions.as_ref().ok()?.clone(),
                        })
                    })
                    .collect();
                serde_json::to_value(hosts).map_err(|e| e.to_string())
            }
            Request::Operator => {
                if self.clients.is_empty() {
                    return Err("nobody is attached to this session".into());
                }
                // The client the user last typed into, not the active one:
                // that is also whichever attached or resized last (#9900).
                let typed = self
                    .clients
                    .iter()
                    .filter_map(|c| Some((c.typed_at?, c)))
                    .max_by_key(|&(at, _)| at);
                let (origin, idle) = match typed {
                    Some((at, c)) => (c.caps.origin.clone(), Some(at.elapsed().as_secs())),
                    None => (self.newest_origin(), None),
                };
                // A client on this machine tells no origin: the user sits here.
                Ok(serde_json::json!({
                    "machine": origin
                        .as_ref()
                        .map_or_else(protocol::machine_name, |o| o.host.clone()),
                    "via": origin.as_ref().and_then(|o| o.via.clone()),
                    "here": origin.is_none(),
                    "idle": idle,
                }))
            }
            Request::OpenSessions => {
                self.open_sessions();
                Ok(serde_json::json!({}))
            }
            Request::NewWindow => {
                self.run_command(Command::NewWorkspace)
                    .map_err(|e| format!("{e:#}"))?;
                Ok(serde_json::json!({}))
            }
            Request::Reveal { pane } => {
                self.reveal(pane);
                Ok(serde_json::json!({ "pane": pane }))
            }
            Request::Seen { pane } => {
                // Somebody ticked the line off in AI Brain's inbox (#536).
                // `was` so the caller can tell "cleared" from "there was
                // nothing": only the first says the ✦ really went.
                let was = self.unseen.remove(&pane);
                Ok(serde_json::json!({ "pane": pane, "was": was }))
            }
            Request::Flash { text } => {
                self.flash = Some(text);
                Ok(serde_json::json!({}))
            }
            Request::ScreenAsk { who, what } => Ok(self.screen_ask(&who, &what)),
            Request::PasteImage { data, ending } => self.paste_image(&data, &ending),
            Request::UseAccount { tool, name, pane } => {
                let store = crate::account::Store::here().map_err(|e| format!("{e:#}"))?;
                let account = store
                    .find(&tool, &name)
                    .ok_or(format!("no {tool} account {name}, see `imkr account`"))?;
                if !store.logged_in(&account) {
                    return Err(format!(
                        "{tool} account {name} is not logged in: `imkr account login {tool}:{name}`"
                    ));
                }
                match pane {
                    // For the session no entry means the default, so
                    // `standard` is kept when another one is the default.
                    None if name == store.default_of(&tool) => {
                        self.accounts.remove(&tool);
                        Ok(serde_json::json!({ "tool": tool, "account": name }))
                    }
                    None => {
                        self.accounts.insert(tool.clone(), name.clone());
                        Ok(serde_json::json!({ "tool": tool, "account": name }))
                    }
                    Some(id) => self.switch_account(id, &account, Throw::Never, None, None, None),
                }
            }
            Request::SwitchAccount {
                tool,
                name,
                pane,
                brief,
                dir,
                source_session,
            } => {
                let store = crate::account::Store::here().map_err(|e| format!("{e:#}"))?;
                let account = store
                    .find(&tool, &name)
                    .ok_or(format!("no {tool} account {name}, see `imkr account`"))?;
                if !store.logged_in(&account) {
                    return Err(format!(
                        "{tool} account {name} is not logged in: `imkr account login {tool}:{name}`"
                    ));
                }
                self.switch_account(
                    pane,
                    &account,
                    Throw::Never,
                    brief.as_deref(),
                    dir.as_deref(),
                    source_session.as_deref(),
                )
            }
            Request::ReloadConfig => {
                self.reload_config();
                Ok(serde_json::json!({}))
            }
            Request::ReloadPlugins => {
                self.load_plugins();
                Ok(serde_json::json!({ "plugins": self.own_plugins.len() }))
            }
            Request::Keeper { mark } => {
                if self.keeper && !mark {
                    crate::brain::keeper_ended(&protocol::session_name());
                }
                self.keeper = mark;
                Ok(serde_json::json!({ "keeper": mark }))
            }
            Request::Go { target } => {
                self.switch_session(target);
                Ok(serde_json::json!({}))
            }
            Request::MoveWindow { workspace, to } => {
                self.move_window(workspace.unwrap_or(self.workspace), &to)
            }
            Request::Message { to, text, from } => {
                let pane = self.addressee(&to)?;
                // As written, line breaks and all, for a report that is filed.
                let written = text.clone();
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if let Some(seq) = self.board_message(pane, &from, &text) {
                    return Ok(serde_json::json!({
                        "pane": pane,
                        "queued": false,
                        "why": null,
                        "seq": seq,
                        "agent": self.agent_now(pane).is_some(),
                        "board": true,
                    }));
                }
                // Anything else from a bee is news of its own: what it said
                // before is no longer what it waits with.
                self.pings
                    .retain(|p| !crate::cli::same_address(&p.from, &from));
                // An address can be answered; the user in a terminal is no pane.
                let header = if from.contains(':') {
                    format!("[imkr message from {from}, answer with: imkr msg {from} <text>]")
                } else {
                    format!("[imkr message from {from}]")
                };
                // A bee's long report to its keeper: the conversation gets its
                // beginning and where the rest lies (#658). The user writing
                // from a terminal has no address and always goes in full.
                let body = if self.keeper
                    && from.contains(':')
                    && !self.config.keeper_reports_in_chat
                    && text.chars().count() > REPORT_IN_FULL
                {
                    match file_report(&protocol::session_name(), &from, &written) {
                        Ok(path) => report_line(&text, &path),
                        Err(_) => text.clone(),
                    }
                } else {
                    text.clone()
                };
                self.post_mail(pane, &from, &text, format!("{header} {body}"));
                let seq = self.mail_seq;
                self.deliver_mail();
                let queued = self.mailbox.iter().any(|m| m.pane == pane);
                let why = queued.then(|| self.mail_why(pane)).flatten();
                // Typed into an agent is not arrived: only the agent's own
                // word proves that, and `imkr msg --confirm` waits for it
                // (#1307). A pane without an agent — a shell — takes its
                // Enter and needs no proof.
                let agent = self.agent_now(pane).is_some();
                Ok(serde_json::json!({
                    "pane": pane,
                    "queued": queued,
                    "why": why,
                    "seq": seq,
                    "agent": agent,
                }))
            }
            Request::Sent { pane, to, text } => {
                if !self.panes.contains_key(&pane) {
                    return Err(format!("no pane {pane}"));
                }
                self.note_mail(pane, &to, true, &text);
                Ok(serde_json::json!({}))
            }
            Request::TakeMail { pane, digest } => self.take_mail(pane, digest),
            Request::Overdue {
                pane,
                to,
                text,
                why,
            } => {
                if !self.panes.contains_key(&pane) {
                    return Err(format!("no pane {pane}"));
                }
                self.note_what(
                    pane,
                    &to,
                    true,
                    &text,
                    protocol::MailWhat::Overdue,
                    Some(&why),
                );
                let what = format!("your message to {to} has not arrived: {why}");
                self.flash = Some(format!("✉ {what}"));
                self.notify(pane, "blocked", &what);
                Ok(serde_json::json!({ "pane": pane }))
            }
            Request::Mail { who } => {
                let pane = who.as_deref().map(|who| self.addressee(who)).transpose()?;
                self.mail_state(pane)
            }
            Request::Read { pane, lines } => {
                let p = self.panes.get(&pane).ok_or(format!("no pane {pane}"))?;
                // `input`: what stands unsent in its input line, `null`
                // where imkr cannot see one (idea #641). `imkr send --clear`
                // reads it back to know the line is empty.
                Ok(serde_json::json!({
                    "pane": pane,
                    "text": p.read(lines),
                    "input": p.input_line(),
                }))
            }
            Request::Send {
                pane,
                text,
                enter,
                guard,
                clear,
                no_rights,
                from,
            } => self.send_keys(pane, &text, enter, guard, clear, no_rights, from),
            Request::Keys { pane, keys, from } => self.send_named_keys(pane, &keys, from),
            Request::New {
                command,
                float,
                workspace,
                cwd,
                fresh,
                by,
                ratio,
                above,
                below,
            } => {
                // Who asked for the session, not for the pane: given, it
                // marks this session from now on (#9087).
                self.take_by(by);
                let axis = if above || below {
                    Axis::Column
                } else {
                    Axis::Row
                };
                self.new_pane(&command, float, workspace, cwd, fresh, (axis, ratio, above))
            }
            Request::Worktree {
                name,
                command,
                cwd,
                fresh,
                by,
            } => {
                self.take_by(by);
                self.worktree_window(&name, &command, cwd, fresh)
            }
            Request::Layout { name, save } => self
                .layout(&name, save)
                .map(|()| serde_json::json!({ "layout": name, "window": self.workspace })),
            Request::LastCommand { pane } => self
                .panes
                .get(&pane)
                .map(Pane::last_command)
                .ok_or(format!("no pane {pane}")),
            Request::Explain { pane } => self
                .panes
                .get(&pane)
                .map(Pane::explain)
                .ok_or(format!("no pane {pane}")),
            Request::Kill { pane } => {
                if !self.panes.contains_key(&pane) {
                    return Err(format!("no pane {pane}"));
                }
                let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
                if self.panes.keys().filter(|id| !popups.contains(id)).count() < 2 {
                    return Err("the last pane is not closed this way".into());
                }
                self.close(pane);
                Ok(serde_json::json!({ "pane": pane, "closed": true }))
            }
            Request::Snapshot => serde_json::to_value(self.saved()).map_err(|e| e.to_string()),
            Request::RenameSession { name } => {
                self.rename_session(&name)?;
                Ok(serde_json::json!({ "session": name }))
            }
            Request::Upgrade { exe } => {
                if !exe.is_file() {
                    return Err(format!("{} does not exist", exe.display()));
                }
                self.upgrade_to = Some(exe);
                Ok(serde_json::json!({ "panes": self.panes.len() }))
            }
        }
    }

    /// Every pane with its workspace, program, state and directory.
    fn list(&self) -> serde_json::Value {
        let mut panes = Vec::new();
        let mut all: Vec<(u8, &Workspace)> = self.hidden.iter().map(|(n, ws)| (*n, ws)).collect();
        all.push((self.workspace, &self.ws));
        all.sort_by_key(|(n, _)| *n);
        for (n, ws) in all {
            for (id, _) in ws.rects(self.body) {
                let Some(pane) = self.panes.get(&id) else {
                    continue;
                };
                panes.push(serde_json::json!({
                    "pane": id,
                    "workspace": n,
                    "floating": ws.is_floating(id),
                    "focused": n == self.workspace && id == self.ws.focus,
                    "program": pane.program(),
                    "state": self.shown_state(id).map(AgentState::name),
                    "since": self.agents.get(&id).map(|(_, since)| since.elapsed().as_secs()),
                    "cwd": pane.cwd(),
                    "session": pane.session,
                    "name": pane.name,
                    "workspace_name": ws.name,
                    // The session's, repeated per pane like its window's
                    // name: the reply is a list of panes, and this is how
                    // `client::local_sessions` reads session-wide things.
                    "by": self.by,
                    "keeper": self.keeper,
                    "meta": pane.meta().map(agent::Meta::label),
                    "title": Some(pane.title()).filter(|t| !t.is_empty()),
                    "account": pane.account(),
                    "tail": matches!(
                        self.shown_state(id),
                        Some(AgentState::Blocked | AgentState::Done | AgentState::Failed)
                    )
                    .then(|| agent::tail(pane.screen().screen(), INBOX_LINES)),
                }));
            }
        }
        serde_json::Value::Array(panes)
    }

    /// `Request::Send`: types into pane `pane`, refuses to, or empties its
    /// input line, and notes which for `imkr mail` (idea #641).
    ///
    /// The refusal is the default of `imkr send` (`guard`), not something
    /// to remember: "look into the pane before you send" is a procedure,
    /// and a procedure that needs discipline is no lock. On 19.11.2026 a
    /// sentence nobody owned up to stood unsent in a bee's input line, the
    /// opposite of what its keeper had decided; the keeper's next `send`
    /// would have sent it along. It was harmless by luck — had it been
    /// `/exit` or `git push --force`, the keeper's own message would have
    /// set it off.
    #[allow(clippy::too_many_arguments)]
    fn send_keys(
        &mut self,
        pane: PaneId,
        text: &str,
        enter: bool,
        guard: bool,
        clear: bool,
        no_rights: bool,
        from: Option<String>,
    ) -> Reply {
        let from = from.unwrap_or_else(|| UNKNOWN_SENDER.to_owned());
        let rights = match self.panes.get(&pane) {
            Some(p) if no_rights => crate::agent::asks_for_rights(&p.screen()),
            Some(_) => None,
            None => return Err(format!("no pane {pane}")),
        };
        if let Some(rights) = rights {
            let why = format!(
                "pane {pane} asks for rights ({rights}): that is the user's to answer, \
                 nothing was typed, also not with --append. `imkr read --pane {pane}` shows it"
            );
            self.note_what(
                pane,
                &from,
                false,
                text,
                protocol::MailWhat::Refused,
                Some(&why),
            );
            return Err(why);
        }
        let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
        let done = send_into(p, text, enter, guard, clear)?;
        if let Some(note) = send_note(&done, &from, text, enter) {
            self.note_what(
                pane,
                &note.peer,
                false,
                &note.text,
                note.what,
                note.why.as_deref(),
            );
        }
        match done {
            SendDone::Cleared(Some(input)) => {
                Ok(serde_json::json!({ "pane": pane, "input": input }))
            }
            SendDone::Cleared(None) => Err(format!(
                "imkr cannot see the input line of pane {pane}, so it cleared nothing"
            )),
            SendDone::Refused(why) => Err(format!(
                "pane {pane}: {why}, so nothing was typed — the Enter could have sent \
                 it along. `imkr read --pane {pane}` shows the pane; `--append` types \
                 anyway, `--clear` throws away a line imkr typed in itself"
            )),
            SendDone::Kept(why) => Err(format!(
                "pane {pane}: {why}. Whoever typed it can delete it in the pane"
            )),
            SendDone::Typed => {
                if enter {
                    // Nobody's message: there is no delivery to confirm.
                    self.watch_enter(pane, text, 0, "");
                }
                Ok(serde_json::json!({ "pane": pane, "guarded": guard }))
            }
        }
    }

    /// Types the named `keys` into `pane` (`imkr send --key`, #648), or
    /// none of them: an unknown name, or a pane that asks for rights,
    /// refuses the lot. Logged like `send`, refusals too.
    fn send_named_keys(&mut self, pane: PaneId, keys: &[String], from: Option<String>) -> Reply {
        let from = from.unwrap_or_else(|| UNKNOWN_SENDER.to_owned());
        let p = self.panes.get(&pane).ok_or(format!("no pane {pane}"))?;
        if keys.is_empty() {
            return Err("no key given".into());
        }
        let shown = keys
            .iter()
            .map(|k| format!("[{k}]"))
            .collect::<Vec<_>>()
            .join(" ");
        let refused = match keys.iter().find(|k| crate::keys::named(k, false).is_none()) {
            Some(unknown) => Some(format!(
                "{unknown:?} is no key imkr types: {}",
                crate::keys::NAMED.join(", ")
            )),
            None => crate::agent::asks_for_rights(&p.screen()).map(|rights| {
                format!(
                    "pane {pane} asks for rights ({rights}): that is the user's to answer, \
                     no key was typed. `imkr read --pane {pane}` shows it"
                )
            }),
        };
        if let Some(why) = refused {
            self.note_what(
                pane,
                &from,
                false,
                &shown,
                protocol::MailWhat::Refused,
                Some(&why),
            );
            return Err(why);
        }
        let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
        p.note_input();
        for key in keys {
            let app_cursor = p.screen().screen().application_cursor();
            let bytes = crate::keys::named(key, app_cursor).unwrap_or_default();
            p.write(&bytes).map_err(|e| e.to_string())?;
            // Each its own write, so a program reads each as a key.
            thread::sleep(Duration::from_millis(20));
        }
        self.note_what(pane, &from, false, &shown, protocol::MailWhat::Send, None);
        Ok(serde_json::json!({ "pane": pane, "keys": keys }))
    }

    /// Types `text` into pane `pane`, then Enter if `enter`, as a paste if
    /// it has several lines or goes to Codex, if the program takes pastes
    /// (`type_keys`).
    fn type_into(&mut self, pane: PaneId, text: &str, enter: bool) -> Result<(), String> {
        let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
        type_keys(p, text, enter)?;
        if enter {
            // Nobody's message: there is no delivery to confirm.
            self.watch_enter(pane, text, 0, "");
        }
        Ok(())
    }

    /// Watches whether the Enter just typed into `pane` was taken: a
    /// program that is still starting swallows the Enter after a paste, and
    /// then the text stands in its input line while the agent sits idle
    /// with work it never began (seen with `imkr spawn`, #9379).
    fn watch_enter(&mut self, pane: PaneId, text: &str, seq: u64, from: &str) {
        // Only agents: a shell always takes its Enter, and for it an
        // "it is not working" would mean nothing.
        if self.agent_now(pane).is_none() {
            return;
        }
        let prompts = self.panes.get(&pane).map_or(0, |p| p.prompts);
        self.entered.retain(|e| e.pane != pane);
        self.entered.push(Entered {
            pane,
            at: Instant::now(),
            since: Instant::now(),
            seq,
            from: from.to_owned(),
            told: false,
            text: text.to_owned(),
            tries: 0,
            prompts,
            began: false,
        });
    }

    /// Sends Enter again where the program did not take it (`watch_enter`,
    /// `enter_again`). Never into a pane the user has touched since: there
    /// an Enter would send what they are writing, which is the very thing
    /// this change is about.
    fn check_entered(&mut self) {
        // What is true of each pane first: the closure below cannot ask
        // while it holds `entered`. Panes that are gone are left out.
        let now: Vec<(PaneId, bool, bool, bool, bool, bool)> = self
            .entered
            .iter()
            .filter_map(|e| {
                let pane = self.panes.get(&e.pane)?;
                Some((
                    e.pane,
                    matches!(
                        pane.reported,
                        Some(AgentState::Working | AgentState::Blocked)
                    ),
                    // Codex has no submit hook. Never retry Enter from a
                    // historical screen match or an unfamiliar dialog.
                    pane.program().as_deref() == Some("codex")
                        || pane.last_typed().is_some_and(|typed| typed > e.at),
                    typed_still_shown(pane, &e.text),
                    self.took_input(pane, e),
                    pane.takes_mail || pane.says_prompts(),
                ))
            })
            .collect();
        let mut again = Vec::new();
        let mut confirmed = Vec::new();
        let mut late = Vec::new();
        self.entered.retain_mut(|e| {
            let Some(&(_, working, typed_since, shown, took, proves)) =
                now.iter().find(|(pane, ..)| *pane == e.pane)
            else {
                return false;
            };
            // Looked at every tick, not only after the wait: a turn can be
            // over again before anybody looks.
            e.began |= working;
            // The agent has it: nothing more to watch here.
            if took {
                if e.seq != 0 {
                    confirmed.push((e.pane, e.seq));
                }
                return false;
            }
            // Gone from the screen: nothing is standing in an input line,
            // so nothing is stuck and nothing is in the way of the next
            // message either. For an agent that hands over what it takes
            // that says nothing at all, though. Claude Code shows a long
            // message as "[Pasted text #1 +N lines]", so the very messages
            // that carry decisions are never on the screen to read back —
            // while its hook does hand over the whole text (measured
            // against 2.1.238: a 4094-character prompt, placeholder
            // nowhere in it). The screen cannot settle this; the agent
            // can. Keep watching those until it says it took it, or until
            // it is overdue (#1307).
            if !shown && !proves {
                return false;
            }
            // Said once, and only about a real message.
            if !e.told && e.since.elapsed() >= MAIL_OVERDUE {
                e.told = true;
                if e.seq != 0 {
                    late.push((e.pane, e.seq, e.from.clone(), e.text.clone()));
                }
            }
            // Nothing left to wait for: it was said, and there is nothing
            // standing in an input line that the next message must avoid.
            if e.told && !shown {
                return false;
            }
            if e.at.elapsed() < ENTER_AGAIN {
                return true;
            }
            // Kept even once the tries are used up: as long as it stands in
            // the input line, the next message must not be typed on top of
            // it (`unsent_typed`).
            if e.tries >= ENTER_TRIES || !enter_again(took, typed_since, shown) {
                return true;
            }
            e.tries += 1;
            e.at = Instant::now();
            again.push(e.pane);
            true
        });
        for pane in again {
            if let Some(p) = self.panes.get_mut(&pane) {
                let _ = p.write(b"\r");
            }
            // Said as exactly what is known: the agent reported no turn.
            // Whether it took the Enter after all is not something imkr can
            // read off a screen, and an agent without hooks reports nothing
            // either way.
            self.flash = Some(format!(
                "⏎ pane {pane} reported no turn after what was typed in: Enter sent again"
            ));
        }
        for (pane, seq) in confirmed {
            self.note_became(pane, protocol::MailWhat::Confirmed, None, seq);
        }
        for (pane, seq, from, text) in late {
            self.say_overdue(
                pane,
                seq,
                "it was typed in but its agent never took it",
                &from,
                &text,
            );
        }
    }

    /// Says that a message for pane `pane` has not arrived: a note against
    /// it in the log (so `imkr mail` and `Ctrl+B O` show it), a flash, and
    /// the same notification blocked and done already use — never a message
    /// of its own, which would queue behind the very message it is about
    /// (#1307).
    fn say_overdue(&mut self, pane: PaneId, seq: u64, why: &str, from: &str, text: &str) {
        // The mail log survives an update; mail_told does not (#1408). A
        // message the log already calls overdue was told about before the
        // update: the note, the flash, the push and the sender's notice
        // would all go out a second time after every `imkr update`.
        if !crate::desktop::delivery_warning_is_new(&self.mail_log, pane, seq) {
            return;
        }
        self.note_became(pane, protocol::MailWhat::Overdue, Some(why), seq);
        let who = self
            .pane_who(pane)
            .unwrap_or_else(|| format!("pane {pane}"));
        let what = format!("a message for {who} has not arrived: {why}");
        self.flash = Some(format!("✉ {what}"));
        // As `blocked`, on purpose: that is the kind a push config already
        // has switched on for "a human is needed here", and a decision that
        // never arrived needs one exactly that way. A kind of its own would
        // reach nobody until everyone edited their config — silence is the
        // very thing this notice exists to end.
        self.notify_with_desktop(pane, "blocked", &what, false);
        if self.config.notifications == Notifications::System {
            let identity = format!("overdue:{seq}:{}", self.mail_seq);
            self.notify_desktop_identified(pane, "delivery", why, &identity);
        }
        // The sender gets the message's own text back, not this notice: on
        // their side the notice is about what they sent.
        self.tell_sender(pane, from, text, why);
    }

    /// Tells the session a message came from that it has not arrived
    /// (#1307), and tells the sender too, and
    /// over machines is the normal case here, not the exception: three
    /// keepers on three machines may talk to each other all day, and a notice that only lands locally reaches nobody in
    /// exactly the situation it is for.
    ///
    /// It is a `Request`, never a message: a message would queue behind the
    /// one it is about. In a thread, because the far end is ssh — and
    /// whatever happens there, the local note already stands, which is what
    /// `imkr mail <address>` and `--confirm` read.
    ///
    /// Errors are swallowed on purpose, and that covers the version skew as
    /// well: an older server cannot parse a `Request` variant it does not
    /// know, and an older imkr over ssh has no `overdue` command. Both just
    /// fail, and the notice is then only where it always is — in the log of
    /// the session that did not get the message. A notice must never be the
    /// thing that breaks.
    fn tell_sender(&self, pane: PaneId, from: &str, text: &str, why: &str) {
        // Nobody to tell: a person in a plain terminal, or `review`/`notes`.
        let Some((machine, session, sender)) = sender_place(from) else {
            return;
        };
        let to = format!(
            "{}:{}/{pane}",
            protocol::machine_name(),
            protocol::session_name()
        );
        let (text, why) = (text.to_owned(), why.to_owned());
        thread::spawn(move || match machine {
            None => {
                let Ok(socket) = protocol::session_socket(&session) else {
                    return;
                };
                let _ = crate::client::request_at(
                    &socket,
                    Request::Overdue {
                        pane: sender,
                        to,
                        text,
                        why,
                    },
                );
            }
            Some(machine) => {
                let pane = sender.to_string();
                let args = ["-s", &session, "overdue", &pane, "--to", &to, "--why", &why];
                let _ = crate::client::remote_output(&machine, &args, &text);
            }
        });
    }

    /// The pane a message `to` means: its number, or the one pane with that
    /// name or program.
    fn addressee(&self, to: &str) -> Result<PaneId, String> {
        if let Ok(id) = to.parse::<PaneId>() {
            return self
                .panes
                .contains_key(&id)
                .then_some(id)
                .ok_or(format!("no pane {id}"));
        }
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        let wanted = to.to_lowercase();
        let mut found: Vec<PaneId> = self
            .panes
            .iter()
            .filter(|(id, _)| !popups.contains(id))
            .filter(|(_, pane)| {
                pane.name.as_deref().map(str::to_lowercase).as_deref() == Some(wanted.as_str())
                    || pane.program().map(|p| p.to_lowercase()).as_deref() == Some(wanted.as_str())
            })
            .map(|(&id, _)| id)
            .collect();
        found.sort_unstable();
        match found.as_slice() {
            [id] => Ok(*id),
            [] => Err(format!("no pane named {to}, see `imkr agents`")),
            many => Err(format!(
                "{} panes are {to} ({}), name one with its number",
                many.len(),
                many.iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Puts a message for pane `pane` into the mailbox and notes it:
    /// `from` is the sender's address (or what put it there, `review`,
    /// `notes`), `log` what the log shows, `text` what the agent gets.
    fn post_mail(&mut self, pane: PaneId, from: &str, log: &str, text: String) {
        let seq = self.note_mail(pane, from, false, log);
        self.mailbox.push(protocol::Mail {
            seq,
            pane,
            from: from.to_owned(),
            text,
            at: crate::persist::now(),
        });
    }

    /// Notes a message pane `pane` sent to or got from `peer`, for the
    /// orchestration view and the message pane; the newest `MAIL_LOG` stay.
    /// Returns its number, which says what became of it later.
    fn note_mail(&mut self, pane: PaneId, peer: &str, sent: bool, text: &str) -> u64 {
        self.note_what(pane, peer, sent, text, protocol::MailWhat::Message, None)
    }

    /// Notes what became of a message for pane `pane` (held, typed in,
    /// fetched by its hook), for the message pane (`imkr mail`, #9379).
    fn note_became(&mut self, pane: PaneId, what: protocol::MailWhat, why: Option<&str>, seq: u64) {
        self.note_what(pane, "", false, "", what, why);
        // Its own number counts on, so `imkr mail --follow` shows it; the
        // message it is about is named beside it.
        if let Some(note) = self.mail_log.last_mut() {
            note.about = Some(seq);
        }
    }

    fn note_what(
        &mut self,
        pane: PaneId,
        peer: &str,
        sent: bool,
        text: &str,
        what: protocol::MailWhat,
        why: Option<&str>,
    ) -> u64 {
        let text: String = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(200)
            .collect();
        self.mail_seq += 1;
        self.mail_log.push(protocol::MailNote {
            at: crate::persist::now(),
            seq: self.mail_seq,
            pane,
            peer: peer.to_owned(),
            sent,
            text,
            what,
            about: None,
            why: why.map(str::to_owned),
        });
        let over = self.mail_log.len().saturating_sub(MAIL_LOG);
        self.mail_log.drain(..over);
        self.mail_seq
    }

    /// Why a message for pane `id` waits: it cannot be typed in
    /// (`mail_hold`), or its agent's own hook comes for it (#9379).
    fn mail_why(&self, id: PaneId) -> Option<&'static str> {
        self.mail_waits_for(id)
            .or_else(|| self.fetches_mail(id).then_some("its own hook fetches it"))
    }

    /// Whether pane `id` holds its messages for its own hook (`take_mail`).
    /// Not with the shell back in front: the agent that fetched them is
    /// gone, and Codex sends no `SessionEnd` to say so (#1358).
    fn fetches_mail(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .is_some_and(|p| fetches_mail(p.takes_mail, &p.foreground_argv()))
    }

    /// Whether something imkr typed into pane `id` is still standing in its
    /// input line, unsent (#9379). Until it is gone, nothing else goes in.
    fn unsent_typed(&self, id: PaneId) -> bool {
        let Some(pane) = self.panes.get(&id) else {
            return false;
        };
        // The composer itself protects Codex drafts and collapsed pastes,
        // even after a server handover (Entered is not transferred).
        if pane.program().as_deref() == Some("codex") {
            return codex_composer(&pane.screen()).is_none_or(|input| !input.is_empty());
        }
        self.typed_unconfirmed(id)
    }

    /// Whether a message imkr typed into pane `id` still stands there and
    /// the agent has not taken it (`entered`). Unlike `unsent_typed` not
    /// the Codex composer: a draft of the user's there keeps imkr from
    /// typing, but not the hook from fetching (`take_mail`).
    fn typed_unconfirmed(&self, id: PaneId) -> bool {
        let Some(pane) = self.panes.get(&id) else {
            return false;
        };
        self.entered
            .iter()
            .filter(|e| e.pane == id)
            .any(|e| !self.took_input(pane, e) && typed_still_shown(pane, &e.text))
    }

    /// Whether the agent in `pane` has taken what was typed in for
    /// `entered`. Its own `UserPromptSubmit` is the proof, where it sends
    /// one; an agent without hooks can only be taken at its word that it
    /// started working.
    fn took_input(&self, pane: &Pane, entered: &Entered) -> bool {
        // Where the agent hands over what it took, that decides: the count
        // alone said "taken" for a continuation the agent wrote itself
        // (#1307). Codex does that through its hooks too (#9532).
        if pane.says_prompts() {
            return prompt_took(&pane.submitted, entered.prompts, &entered.text);
        }
        if pane.takes_mail {
            return pane.prompts > entered.prompts;
        }
        entered.began
    }

    /// Why a message for pane `id` cannot be typed in right now, if it
    /// cannot, see `mail_hold`.
    fn mail_waits_for(&self, id: PaneId) -> Option<&'static str> {
        let pane = self.panes.get(&id)?;
        let program = pane.program();
        // An agent whose hook fetches its mail gets it at the end of its
        // turn: working is no reason to hold it (#1358).
        let queues = program.as_deref().is_some_and(agent::queues_input) || self.fetches_mail(id);
        // Codex may run without hooks: a redraw can start a turn between
        // ticks. Do not type into it based on the previous tick's cached Idle.
        let state = if program.as_deref() == Some("codex") {
            pane.agent_state()
        } else {
            self.agent_now(id)
        };
        if let Some(why) = shell_hold(&pane.foreground_argv()) {
            return Some(why);
        }
        let standing = input_standing(pane.input_line(), program.as_deref(), &pane.screen());
        mail_hold(
            self.switching.contains_key(&id) || self.resumed.contains_key(&id),
            drafting_seen(standing.as_deref(), pane.drafting(), pane.typed_lately()),
            self.unsent_typed(id),
            state,
            queues,
        )
    }

    /// The agent state to go by when handing messages over. Right after a
    /// restart or update no tick has looked at the agents yet: ask the pane
    /// rather than take "not looked at" for "no agent", which typed into a
    /// question waiting there.
    fn agent_now(&self, id: PaneId) -> Option<AgentState> {
        self.shown_state(id)
            .or_else(|| self.panes.get(&id).and_then(|pane| pane.agent_state()))
    }

    /// Hands the messages waiting for pane `pane` to its agent's own hook
    /// (`Request::TakeMail`, #9379): it puts them in front of the agent
    /// itself, so nothing is typed into its input line. They are gone from
    /// the mailbox after, which is what makes it exactly once, and the pane
    /// counts as one that fetches its mail from now on.
    fn take_mail(&mut self, pane: PaneId, digest: bool) -> Reply {
        if !self.panes.contains_key(&pane) {
            return Err(format!("no pane {pane}"));
        }
        // A message imkr typed in stands unsent: what the hook takes now
        // would reach the agent before it (#1307, #1538). They wait their
        // turn; the agent's `UserPromptSubmit` for the typed one confirms
        // it, and the same hook call fetches them right behind it.
        if self.typed_unconfirmed(pane) {
            return Ok(serde_json::json!({ "pane": pane, "messages": [] }));
        }
        let mut taken = Vec::new();
        let mut rest = Vec::new();
        for mail in std::mem::take(&mut self.mailbox) {
            if mail.pane == pane {
                taken.push(mail);
            } else {
                rest.push(mail);
            }
        }
        self.mailbox = rest;
        if let Some(p) = self.panes.get_mut(&pane) {
            p.takes_mail = true;
            // The mailbox is no longer the only copy — this is, until the
            // agent shows it survived the hand-over (#1313).
            p.handed.extend(taken.iter().cloned());
        }
        for mail in &taken {
            self.mail_held.remove(&mail.seq);
            self.note_became(pane, protocol::MailWhat::Taken, None, mail.seq);
        }
        if !taken.is_empty() {
            self.flash = Some(format!(
                "✉ {} message(s) for pane {pane} went to its agent, nothing typed",
                taken.len()
            ));
        }
        let mut messages: Vec<String> = taken.iter().map(|m| m.text.clone()).collect();
        if digest && let Some(line) = self.take_digest(pane, Duration::ZERO) {
            messages.push(line);
        }
        Ok(serde_json::json!({
            "pane": pane,
            "messages": messages,
        }))
    }

    /// Puts a bee's done or waiting on its keeper's board instead of into
    /// its conversation (#10254): a note in the message pane and a ping
    /// the keeper is told of in one line later. `None` for a message that
    /// goes in as before — blocked, failed, anything a bee writes itself,
    /// or every one with `keeper_pings_in_chat`.
    fn board_message(&mut self, pane: PaneId, from: &str, text: &str) -> Option<u64> {
        if self.config.keeper_pings_in_chat {
            return None;
        }
        let (bee, word) = board_ping(text)?;
        let seq = self.note_what(pane, from, false, text, protocol::MailWhat::Status, None);
        self.pings
            .retain(|p| !crate::cli::same_address(&p.from, from));
        // Done and wrote to the keeper itself: the keeper has its word.
        if word != "wrote" {
            self.pings.push(protocol::Ping {
                pane,
                from: from.to_owned(),
                bee,
                word: word.to_owned(),
                at: crate::persist::now(),
            });
        }
        Some(seq)
    }

    /// The one line about the bees on pane `pane`'s board that have stood
    /// there at least `after`, taking them off; `None` when there are none.
    fn take_digest(&mut self, pane: PaneId, after: Duration) -> Option<String> {
        let now = crate::persist::now();
        let due =
            |p: &protocol::Ping| p.pane == pane && now.saturating_sub(p.at) >= after.as_secs();
        let mut ready: Vec<&protocol::Ping> = self.pings.iter().filter(|p| due(p)).collect();
        if ready.is_empty() {
            return None;
        }
        ready.sort_by_key(|p| p.at);
        let line = digest_line(&ready);
        self.pings.retain(|p| p.pane != pane);
        Some(line)
    }

    /// Mirrors this keeper's folder into AI Brain (#583): looked at once a
    /// minute, sent when it changed, and every ten minutes regardless, so AI
    /// Brain sees the keeper is alive. Only in a keeper session, only with a
    /// harness; the sending runs in the background.
    fn mirror_keeper(&mut self) {
        if !self.keeper
            || self
                .mirror_checked
                .is_some_and(|at| at.elapsed() < MIRROR_LOOK)
        {
            return;
        }
        self.mirror_checked = Some(Instant::now());
        let name = protocol::session_name();
        let Ok(folder) = crate::keeper::dir(&name) else {
            return;
        };
        if !folder.is_dir() {
            return;
        }
        let print = crate::brain::folder_fingerprint(&folder);
        let due = self
            .mirror_sent
            .is_none_or(|at| at.elapsed() >= MIRROR_ALIVE);
        if print == self.mirror_print && !due {
            return;
        }
        if self
            .mirror_running
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        self.mirror_print = print;
        self.mirror_sent = Some(Instant::now());
        crate::brain::mirror_keeper(&name, &folder, self.mirror_running.clone());
    }

    /// Tells a resting keeper of the bees that stand done on its board
    /// (#10254), once `keeper_digest_after` has passed for the oldest: one
    /// message for all of them, delivered like any other. A keeper at work
    /// hears of them with its next prompt (`take_mail` with `digest`) or
    /// when it rests.
    fn digest_pings(&mut self) {
        let mut panes: Vec<PaneId> = self.pings.iter().map(|p| p.pane).collect();
        panes.sort_unstable();
        panes.dedup();
        for pane in panes {
            if !self.panes.contains_key(&pane) {
                self.pings.retain(|p| p.pane != pane);
                continue;
            }
            if self.agent_now(pane) == Some(AgentState::Working) {
                continue;
            }
            let now = crate::persist::now();
            let oldest = self
                .pings
                .iter()
                .filter(|p| p.pane == pane)
                .map(|p| p.at)
                .min()
                .unwrap_or(now);
            if now.saturating_sub(oldest) < self.config.keeper_digest_after.max(1) {
                continue;
            }
            if let Some(line) = self.take_digest(pane, Duration::ZERO) {
                self.post_mail(pane, DIGEST_FROM, &line, line.clone());
            }
        }
    }

    /// Puts mail handed to pane `id` back in the mailbox, because whatever
    /// it was handed to is being ended on purpose (#1313).
    ///
    /// `take_mail` is exactly-once by design — it takes the message out of
    /// the mailbox. That is right while the agent lives, and wrong the
    /// moment somebody kills it: the fetched message was then in no
    /// context yet and in no mailbox either. So it goes back, at the
    /// front, where it belongs by age.
    ///
    /// Out loud, with a note of its own, never quietly: a keeper who sees
    /// the same message twice at a bee has to be able to tell that imkr
    /// sent it again, not that they did.
    fn give_back_mail(&mut self, id: PaneId, why: &str) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let back = std::mem::take(&mut pane.handed);
        if back.is_empty() {
            return;
        }
        for mail in &back {
            self.note_became(id, protocol::MailWhat::Again, Some(why), mail.seq);
        }
        self.flash = Some(format!(
            "✉ {} message(s) for pane {id} go again: {why}",
            back.len()
        ));
        // Older than anything already waiting, so in front of it.
        self.mailbox.splice(0..0, back);
    }

    /// The message log, for `Ctrl+B O` and `imkr mail`: the notes, and what
    /// still waits with the reason it does.
    fn mail_state(&self, only: Option<PaneId>) -> Reply {
        if let Some(pane) = only
            && !self.panes.contains_key(&pane)
        {
            return Err(format!("no pane {pane}"));
        }
        let notes: Vec<&protocol::MailNote> = self
            .mail_log
            .iter()
            .filter(|n| only.is_none_or(|p| n.pane == p))
            .collect();
        let waiting: Vec<serde_json::Value> = self
            .mailbox
            .iter()
            .filter(|m| only.is_none_or(|p| m.pane == p))
            .map(|m| {
                serde_json::json!({
                    "seq": m.seq,
                    "pane": m.pane,
                    "from": m.from,
                    "text": m.text,
                    "at": m.at,
                    "why": self.mail_why(m.pane),
                })
            })
            .collect();
        Ok(serde_json::json!({
            "session": protocol::session_name(),
            "machine": protocol::machine_name(),
            "notes": notes,
            "waiting": waiting,
        }))
    }

    /// Types waiting messages into their panes: right away into a pane
    /// without an agent, into an agent once it is idle or done. Never while
    /// it works, never into a question, which is the user's to answer, and
    /// never into a line the user began and has not sent yet (#9379).
    fn deliver_mail(&mut self) {
        let mail = std::mem::take(&mut self.mailbox);
        let now = crate::persist::now();
        for mail in mail {
            let id = mail.pane;
            if !self.panes.contains_key(&id) {
                continue;
            }
            let waits = self.mail_waits_for(id);
            // One at a time: after a message the agent gets a few seconds to
            // start on it, and older messages for it go first.
            let settling = self
                .mail_sent
                .get(&id)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(3));
            // An agent whose hook fetches its mail gets it that way, not
            // typed: its input line stays the user's. While it works, the
            // `Stop` at the end of its turn is bound to come, however long
            // that takes. Idle it fires nothing, so after `HOOK_WITHIN`
            // typing takes over — else nobody would ever reach it.
            //
            // Reported idle alone is not enough: between two turns an agent
            // reports idle for a moment while it is in the middle of its
            // work. It has to be quiet as well (#9379).
            let busy = self.agent_now(id) == Some(AgentState::Working)
                || self
                    .panes
                    .get(&id)
                    .is_some_and(|p| p.last_output().elapsed() < QUIET_BEFORE_TYPING);
            let hooked = waits_for_hook(self.fetches_mail(id), busy, now.saturating_sub(mail.at));
            if waits.is_some() || settling || hooked || self.mailbox.iter().any(|m| m.pane == id) {
                if let Some(why) = waits
                    && self.mail_held.insert(mail.seq)
                {
                    self.note_became(id, protocol::MailWhat::Held, Some(why), mail.seq);
                    self.flash = Some(format!("✉ message for pane {id} waits: {why}"));
                }
                // Waiting is fine, waiting in silence is not: past
                // `MAIL_OVERDUE` the sender is told rather than left with a
                // receipt that promised delivery (#1307). It keeps waiting
                // — the agent's own hook does fetch it, just late — and it
                // is never typed in after all.
                let seq = mail.seq;
                let late = now.saturating_sub(mail.at) >= MAIL_OVERDUE.as_secs();
                self.mailbox.push(mail);
                if late && self.mail_told.insert(seq) {
                    let why = waits.unwrap_or("its agent has not come for it");
                    let (from, text) = self
                        .mailbox
                        .iter()
                        .find(|m| m.seq == seq)
                        .map(|m| (m.from.clone(), m.text.clone()))
                        .unwrap_or_default();
                    self.say_overdue(id, seq, why, &from, &text);
                }
                continue;
            }
            let Some(pane) = self.panes.get_mut(&id) else {
                continue;
            };
            let mut bytes = Vec::new();
            if pane.screen().screen().bracketed_paste() {
                bytes.extend_from_slice(b"\x1b[200~");
                bytes.extend_from_slice(mail.text.as_bytes());
                bytes.extend_from_slice(b"\x1b[201~");
            } else {
                bytes.extend_from_slice(mail.text.as_bytes());
            }
            if pane.write(&bytes).is_err() {
                continue;
            }
            thread::sleep(Duration::from_millis(20));
            let _ = pane.write(b"\r");
            self.watch_enter(id, &mail.text, mail.seq, &mail.from);
            self.mail_sent.insert(id, Instant::now());
            self.mail_held.remove(&mail.seq);
            self.note_became(id, protocol::MailWhat::Typed, None, mail.seq);
            self.flash = Some(format!("✉ message for pane {id} delivered"));
        }
        self.mail_sent
            .retain(|_, at| at.elapsed() < Duration::from_secs(3));
        let waiting: HashSet<u64> = self.mailbox.iter().map(|m| m.seq).collect();
        self.mail_held.retain(|seq| waiting.contains(seq));
        self.mail_told.retain(|seq| waiting.contains(seq));
    }

    /// Starts `command` in a new pane: floating or split off the focused one,
    /// in workspace `n` or the active one. Hidden workspaces stay hidden.
    /// A right click: a window tab's menu, or a pane's, unless the program
    /// in it uses the mouse itself (Shift+right click opens it anyway).
    fn open_context(&mut self, event: MouseEvent) -> Result<()> {
        let pos = Position::new(event.column, event.row);
        let (title, items): (String, Vec<(char, &'static str, Command)>) =
            if let Some(n) = self.tab_at(pos).filter(|&n| n > 0) {
                self.switch_workspace(n);
                (
                    format!(" Window {n} "),
                    vec![
                        ('r', "rename", Command::RenameWorkspace),
                        ('l', "layout…", Command::Layouts),
                        ('m', "move to session…", Command::MoveWorkspace),
                        ('c', "new window", Command::NewWorkspace),
                        ('t', "new window in a worktree…", Command::WorktreeWindow),
                        ('h', "new window on another machine…", Command::HostedWindow),
                    ],
                )
            } else if let Some((id, rect)) = self.pane_at(pos) {
                let inner = self.inner(rect);
                if self.forward_mouse(id, event, inner)? {
                    return Ok(());
                }
                self.ws.focus(id);
                (
                    format!(" Pane {id} "),
                    vec![
                        ('%', "split side by side", Command::SplitRow),
                        ('"', "split stacked", Command::SplitColumn),
                        ('z', "zoom", Command::Zoom),
                        ('f', "float / tile", Command::ToggleFloat),
                        ('r', "rename", Command::RenamePane),
                        ('>', "move to window…", Command::Open(Menu::PaneTo)),
                        ('!', "make it a popup", Command::BreakPopup),
                        ('x', "close", Command::ClosePane),
                    ],
                )
            } else {
                return Ok(());
            };
        let width = items
            .iter()
            .map(|(_, label, _)| label.chars().count())
            .max()
            .unwrap_or(0) as u16
            + 8;
        let height = items.len() as u16 + 2;
        let screen = self.screen;
        let area = Rect {
            x: pos.x.min(screen.width.saturating_sub(width)),
            y: pos.y.min(screen.height.saturating_sub(height)),
            width: width.min(screen.width),
            height: height.min(screen.height),
        };
        self.context = Some(Context { area, title, items });
        self.mode = Mode::Context(0);
        Ok(())
    }

    /// Runs the context menu's item `i` and closes it.
    fn run_context(&mut self, i: usize) -> Result<()> {
        let command = self
            .context
            .take()
            .and_then(|c| c.items.get(i).map(|item| item.2));
        self.mode = Mode::Normal;
        match command {
            Some(Command::Open(menu)) => {
                self.mode = Mode::Prefix(menu);
                Ok(())
            }
            Some(command) => self.run_command(command),
            None => Ok(()),
        }
    }

    fn context_key(&mut self, key: KeyEvent, selected: usize) -> Result<()> {
        let count = self.context.as_ref().map_or(1, |c| c.items.len().max(1));
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.context = None;
                self.mode = Mode::Normal;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Context((selected + count - 1) % count)
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Context((selected + 1) % count)
            }
            KeyCode::Enter => return self.run_context(selected),
            KeyCode::Char(c) => {
                let found = self
                    .context
                    .as_ref()
                    .and_then(|ctx| ctx.items.iter().position(|item| item.0 == c));
                if let Some(i) = found {
                    return self.run_context(i);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A click on an item runs it, anywhere else closes the menu.
    fn context_mouse(&mut self, event: MouseEvent) -> Result<()> {
        let pos = Position::new(event.column, event.row);
        let Some(area) = self.context.as_ref().map(|c| c.area) else {
            self.mode = Mode::Normal;
            return Ok(());
        };
        let inside = area.contains(pos) && pos.y > area.y && pos.y + 1 < area.bottom();
        match event.kind {
            MouseEventKind::Moved | MouseEventKind::Drag(_) if inside => {
                self.mode = Mode::Context(usize::from(pos.y - area.y - 1));
            }
            MouseEventKind::Down(MouseButton::Left) if inside => {
                return self.run_context(usize::from(pos.y - area.y - 1));
            }
            MouseEventKind::Down(_) => {
                self.context = None;
                self.mode = Mode::Normal;
            }
            _ => {}
        }
        Ok(())
    }

    fn draw_context(&self, frame: &mut Frame, selected: usize) {
        let Some(context) = &self.context else {
            return;
        };
        let t = theme::current();
        let lines: Vec<Line> = context
            .items
            .iter()
            .enumerate()
            .map(|(i, (key, label, command))| {
                let mut style = if *command == Command::ClosePane {
                    Style::new().fg(t.danger)
                } else {
                    Style::new()
                };
                if i == selected {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                Line::from(vec![
                    Span::styled(format!(" {key}  "), Style::new().fg(t.accent)),
                    Span::styled(
                        format!(
                            "{label:<w$} ",
                            w = usize::from(context.area.width.saturating_sub(7))
                        ),
                        style,
                    ),
                ])
            })
            .collect();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(t.accent))
            .title(context.title.clone());
        frame.render_widget(Clear, context.area);
        frame.render_widget(Paragraph::new(lines).block(block), context.area);
    }

    /// The layouts for this window: the presets, then the saved ones.
    fn layout_items(&self) -> (Vec<String>, Vec<menu::MenuItem>) {
        let n = self.ws.layout.panes().len();
        let mut names = Vec::new();
        let mut items = Vec::new();
        for (name, what) in crate::shapes::PRESETS {
            names.push((*name).to_owned());
            items.push((name.to_string(), (*what).to_owned(), None));
        }
        for (name, shape) in crate::shapes::saved() {
            let places = shape.panes();
            let hint = if places == n {
                format!("saved, {places} panes")
            } else {
                format!("saved, {places} panes, this window has {n}")
            };
            names.push(name.clone());
            items.push((name, hint, Some("saved".to_owned())));
        }
        let items = items
            .into_iter()
            .enumerate()
            .map(|(i, (title, hint, group))| menu::MenuItem {
                key: list_key_char(i),
                title,
                hint,
                danger: false,
                apart: false,
                color: None,
                group,
                marks: Vec::new(),
            })
            .collect();
        (names, items)
    }

    fn layouts_key(&mut self, key: KeyEvent, selected: usize) {
        let (names, _) = self.layout_items();
        let count = names.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Layouts((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Layouts((selected + 1) % count);
                return;
            }
            KeyCode::Char('s') => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::SaveLayout,
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
                return;
            }
            KeyCode::Char('x') => {
                if let Some(name) = names.get(selected) {
                    self.flash = Some(match crate::shapes::remove(name) {
                        Ok(true) => format!("layout {name} removed"),
                        Ok(false) => "only saved layouts can be removed".into(),
                        Err(e) => format!("{e:#}"),
                    });
                }
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        if let Some(name) = names.get(pick).cloned()
            && let Err(e) = self.layout(&name, false)
        {
            self.flash = Some(e);
        }
    }

    /// Gives the active window the layout `name`, or saves its own as
    /// `name` with `save`. Its panes take the places in order, places left
    /// get a new shell, panes left over go after the last; floating ones
    /// stay as they are.
    fn layout(&mut self, name: &str, save: bool) -> Result<(), String> {
        if name.is_empty() {
            return Err("a layout needs a name".into());
        }
        if save {
            let shape = crate::shapes::Shape::of(&self.ws.layout)
                .ok_or("this window has no tiled panes")?;
            crate::shapes::save(name, shape).map_err(|e| format!("{e:#}"))?;
            self.flash = Some(format!("layout {name} saved"));
            return Ok(());
        }
        let n = self.ws.layout.panes().len().max(1);
        let (shape, even) = crate::shapes::named(name, n).ok_or(format!("no layout {name}"))?;
        let focus = self.ws.focus;
        for _ in n..shape.panes() {
            self.new_pane(
                &[],
                false,
                Some(self.workspace),
                None,
                false,
                (Axis::Row, None, false),
            )?;
        }
        let panes = self.ws.layout.panes();
        let layout = shape.build(&panes, even).ok_or("no panes to lay out")?;
        self.ws.layout = layout;
        self.ws.zoomed = None;
        if self.ws.contains(focus) {
            self.ws.focus(focus);
        }
        self.flash = Some(format!("layout {name}"));
        Ok(())
    }

    /// Opens the review of the focused pane's repository: its diff read
    /// anew, the notes not sent yet kept.
    fn open_review(&mut self) {
        let target = self.ws.focus;
        let Some(root) = self.git.as_ref().map(|git| git.root.clone()) else {
            self.flash = Some("the focused pane is in no git repository".into());
            return;
        };
        let lines = match crate::review::diff(&root) {
            Ok(lines) => lines,
            Err(e) => {
                self.flash = Some(format!("no diff: {e:#}"));
                return;
            }
        };
        if lines.is_empty() {
            self.flash = Some("no changes to review".into());
            return;
        }
        let notes = match self.review.take() {
            Some(old) if old.root == root => old.notes,
            _ => Vec::new(),
        };
        // The first changed line.
        let cursor = lines
            .iter()
            .position(|l| {
                matches!(
                    l.kind,
                    crate::review::Kind::Added | crate::review::Kind::Removed
                )
            })
            .unwrap_or(0);
        self.review = Some(Review {
            target,
            root,
            lines,
            cursor,
            scroll: 0,
            notes,
        });
        self.mode = Mode::Review;
    }

    /// Moves through the diff, notes lines, sends the notes.
    fn review_key(&mut self, key: KeyEvent) {
        use crate::review::Kind;
        let page = usize::from(self.body.height.saturating_sub(4)).max(1);
        let Some(review) = &mut self.review else {
            self.mode = Mode::Normal;
            return;
        };
        let last = review.lines.len().saturating_sub(1);
        let file_starts = |review: &Review| -> Vec<usize> {
            review
                .lines
                .iter()
                .enumerate()
                .filter(|(_, l)| l.kind == Kind::File)
                .map(|(i, _)| i)
                .collect()
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Down | KeyCode::Char('j') => review.cursor = (review.cursor + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => review.cursor = review.cursor.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => {
                review.cursor = (review.cursor + page).min(last)
            }
            KeyCode::PageUp => review.cursor = review.cursor.saturating_sub(page),
            KeyCode::Char('g') | KeyCode::Home => review.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => review.cursor = last,
            KeyCode::Char('n') => {
                if let Some(&next) = file_starts(review).iter().find(|&&i| i > review.cursor) {
                    review.cursor = next;
                }
            }
            KeyCode::Char('p') => {
                if let Some(&prev) = file_starts(review)
                    .iter()
                    .rev()
                    .find(|&&i| i < review.cursor)
                {
                    review.cursor = prev;
                }
            }
            KeyCode::Char('c') | KeyCode::Enter => {
                let text = review
                    .lines
                    .get(review.cursor)
                    .and_then(|line| review.notes.iter().find(|n| n.is_on(line)))
                    .map(|n| n.text.clone())
                    .unwrap_or_default();
                self.prompt = Some(Prompt {
                    purpose: PromptFor::ReviewNote,
                    text,
                });
                self.mode = Mode::Prompt;
            }
            KeyCode::Char('x') => {
                if let Some(line) = review.lines.get(review.cursor) {
                    review.notes.retain(|n| !n.is_on(line));
                }
            }
            KeyCode::Char('s') => {
                if review.notes.is_empty() {
                    self.flash = Some("no notes yet: c notes the line".into());
                    return;
                }
                let (target, count) = (review.target, review.notes.len());
                let text = crate::review::prompt(&review.notes);
                if !self.panes.contains_key(&target) {
                    self.flash = Some(format!("pane {target} is gone, the notes stay"));
                    return;
                }
                self.post_mail(target, "review", &text.clone(), text);
                self.review = None;
                self.mode = Mode::Normal;
                let notes = if count == 1 { "note" } else { "notes" };
                self.flash = Some(format!(
                    "{count} {notes} for pane {target}, typed in once it is idle"
                ));
            }
            _ => {}
        }
        // Keep the cursor in view.
        if let Some(review) = &mut self.review {
            if review.cursor < review.scroll {
                review.scroll = review.cursor;
            } else if review.cursor >= review.scroll + page {
                review.scroll = review.cursor + 1 - page;
            }
        }
    }

    /// Opens the focused pane's notepad: what to tell its agent later,
    /// written down without disturbing it.
    fn open_notes(&mut self) {
        let pane = self.ws.focus;
        if !self.panes.contains_key(&pane) {
            return;
        }
        self.notepad = Some(Notepad {
            pane,
            selected: None,
            input: String::new(),
        });
        self.mode = Mode::Notes;
    }

    /// Typing adds a note; with one picked (↑↓) Enter hands it to the
    /// pane's agent, `y` copies it, `e` takes it back into the line, `x`
    /// removes it.
    fn notes_key(&mut self, key: KeyEvent) {
        let Some(pad) = &mut self.notepad else {
            self.mode = Mode::Normal;
            return;
        };
        let Some(pane) = self.panes.get_mut(&pad.pane) else {
            self.notepad = None;
            self.mode = Mode::Normal;
            return;
        };
        let count = pane.notes.len();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match (pad.selected, key.code) {
            // Closing keeps what was typed: nothing written down is lost.
            (_, KeyCode::Esc) => {
                let text = pad.input.trim().to_owned();
                if !text.is_empty() {
                    pane.notes.push(crate::persist::Note { text, sent: false });
                    self.flash = Some("the line is kept as a note".into());
                }
                self.notepad = None;
                self.mode = Mode::Normal;
            }
            (None, KeyCode::Up) if count > 0 => pad.selected = Some(count - 1),
            (None, KeyCode::Enter) => {
                let text = pad.input.trim().to_owned();
                if !text.is_empty() {
                    pane.notes.push(crate::persist::Note { text, sent: false });
                    pad.input.clear();
                }
            }
            (None, KeyCode::Backspace) => {
                pad.input.pop();
            }
            (None, KeyCode::Char(c)) if !ctrl => pad.input.push(c),
            (Some(i), KeyCode::Up | KeyCode::Char('k')) => pad.selected = Some(i.saturating_sub(1)),
            (Some(i), KeyCode::Down | KeyCode::Char('j')) => {
                pad.selected = (i + 1 < count).then_some(i + 1);
            }
            (Some(i), KeyCode::Enter) => {
                let (id, text) = (pad.pane, pane.notes[i].text.clone());
                pane.notes[i].sent = true;
                self.post_mail(id, "notes", &text.clone(), text);
                self.flash = Some(format!(
                    "note for pane {id}, typed in once its agent is idle"
                ));
            }
            (Some(i), KeyCode::Char('y')) => {
                let text = pane.notes[i].text.clone();
                self.send_active(&clipboard::osc52(&text));
                self.flash = Some("note copied".into());
            }
            (Some(i), KeyCode::Char('e')) => {
                pad.input = pane.notes.remove(i).text;
                pad.selected = None;
            }
            (Some(i), KeyCode::Char('x') | KeyCode::Delete) => {
                pane.notes.remove(i);
                pad.selected = if pane.notes.is_empty() {
                    None
                } else {
                    Some(i.min(pane.notes.len() - 1))
                };
            }
            // Typing while a note is picked starts a new one.
            (Some(_), KeyCode::Char(c)) if !ctrl => {
                pad.selected = None;
                pad.input.push(c);
            }
            _ => {}
        }
    }

    /// The notepad at the bottom of its pane: the notes, sent ones struck
    /// through, the picked one marked, and the line being typed.
    fn draw_notes(&self, frame: &mut Frame, body: Rect) {
        let Some(pad) = &self.notepad else {
            return;
        };
        let Some(pane) = self.panes.get(&pad.pane) else {
            return;
        };
        let t = theme::current();
        let area = self
            .ws
            .rects(self.body)
            .into_iter()
            .find(|(id, _)| *id == pad.pane)
            .map_or(body, |(_, rect)| rect);
        // Rows the notes take at `width` once long ones wrap, plus the
        // line to type in and the frame.
        let wanted = |width: u16| -> u16 {
            let inner = usize::from(width.saturating_sub(2)).max(1);
            let rows: usize = pane
                .notes
                .iter()
                .map(|n| (n.text.chars().count() + 2).div_ceil(inner).max(1))
                .sum();
            (rows + 3).min(usize::from(u16::MAX)) as u16
        };
        let rect = match self.config.notes_at {
            // Along the right side, full height: the agent's output stays
            // in view on the left.
            config::NotesAt::Right => {
                let width = (area.width * 2 / 5).clamp(30.min(area.width), area.width);
                Rect {
                    x: area.x + area.width - width,
                    y: area.y,
                    width,
                    height: area.height,
                }
            }
            config::NotesAt::Middle => {
                let width = (area.width * 3 / 5).clamp(40.min(area.width), area.width);
                let height = wanted(width)
                    .clamp(5, (area.height * 3 / 5).max(5))
                    .min(area.height);
                Rect {
                    x: area.x + (area.width - width) / 2,
                    y: area.y + (area.height - height) / 2,
                    width,
                    height,
                }
            }
            config::NotesAt::Bottom => {
                let height = wanted(area.width)
                    .clamp(4, (area.height / 2).max(4))
                    .min(area.height);
                Rect {
                    x: area.x,
                    y: area.y + area.height - height,
                    width: area.width,
                    height,
                }
            }
        };
        let open = pane.notes.iter().filter(|n| !n.sent).count();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(t.warning))
            .title(format!(" ✎ notes · pane {} · {open} open ", pad.pane));
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let rows = usize::from(inner.height.saturating_sub(1));
        // The picked note stays in view; else the newest ones.
        let last = pad.selected.unwrap_or(pane.notes.len().saturating_sub(1));
        let first = (last + 1).saturating_sub(rows);
        let mut lines: Vec<Line> = pane
            .notes
            .iter()
            .enumerate()
            .skip(first)
            .take(rows)
            .map(|(i, note)| {
                let mut style = if note.sent {
                    Style::new()
                        .fg(t.subtle)
                        .add_modifier(Modifier::CROSSED_OUT)
                } else {
                    Style::new()
                };
                if pad.selected == Some(i) {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                Line::from(vec![
                    Span::styled("• ", Style::new().fg(t.warning)),
                    Span::styled(note.text.clone(), style),
                ])
            })
            .collect();
        lines.push(Line::from(vec![
            Span::styled("› ", Style::new().fg(t.accent)),
            Span::raw(pad.input.clone()),
            Span::styled(
                if pad.selected.is_none() { "▏" } else { "" },
                Style::new().fg(t.accent),
            ),
        ]));
        frame.render_widget(
            Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false }),
            inner,
        );
    }

    /// The diff over the panes: changed lines in the theme's colours, the
    /// cursor line marked, notes under their lines.
    fn draw_review(&self, frame: &mut Frame, body: Rect) {
        use crate::review::Kind;
        let Some(review) = &self.review else {
            return;
        };
        let t = theme::current();
        let name = review
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let notes = review.notes.len();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(t.accent))
            .title(format!(
                " ⬢ Review {name} · {notes} note{} for pane {} ",
                if notes == 1 { "" } else { "s" },
                review.target
            ));
        let inner = block.inner(body);
        frame.render_widget(Clear, body);
        frame.render_widget(block, body);
        let height = usize::from(inner.height);
        let mut lines: Vec<Line> = Vec::new();
        for (i, line) in review.lines.iter().enumerate().skip(review.scroll) {
            if lines.len() >= height {
                break;
            }
            let mut style = match line.kind {
                Kind::File => Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
                Kind::Hunk => Style::new().fg(t.cyan),
                Kind::Added => Style::new().fg(t.success),
                Kind::Removed => Style::new().fg(t.danger),
                Kind::Meta => Style::new().fg(t.subtle),
                Kind::Context => Style::new(),
            };
            if i == review.cursor {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let number = line
                .number
                .map_or("     ".to_owned(), |n| format!("{n:>5}"));
            lines.push(Line::from(vec![
                Span::styled(format!("{number} "), Style::new().fg(t.subtle)),
                Span::styled(line.text.clone(), style),
            ]));
            for note in review.notes.iter().filter(|n| n.is_on(line)) {
                lines.push(Line::styled(
                    format!("      ✎ {}", note.text),
                    Style::new().fg(t.warning).add_modifier(Modifier::ITALIC),
                ));
            }
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// Opens window `name` in git worktree `name` of the repository `cwd`
    /// (else the focused pane's directory) is in, running `command`, and
    /// shows it.
    fn worktree_window(
        &mut self,
        name: &str,
        command: &[String],
        cwd: Option<PathBuf>,
        started_for: bool,
    ) -> Reply {
        let from = cwd
            .or_else(|| self.focused_cwd())
            .ok_or("no directory to start from")?;
        let n = self.free_workspace().ok_or("all 9 windows are in use")?;
        let main = crate::worktree::main_root(&from).map_err(|e| format!("{e:#}"))?;
        let setup = crate::worktree::setup_for(&main, &self.config.worktree)
            .map_err(|e| format!("{e:#}"))?;
        let (dir, fresh) =
            crate::worktree::create(&from, name, &setup).map_err(|e| format!("{e:#}"))?;
        // A placeholder is filled in by `new_pane`, unless it is wrapped.
        let account = placeholder_account(command, &self.config.default_agent);
        let mut command = command.to_vec();
        if fresh {
            crate::worktree::prepare(&main, &dir, &setup).map_err(|e| format!("{e:#}"))?;
            if !setup.post_create.is_empty() {
                // Run first, in the window, where its output shows.
                let steps = setup.post_create.join(" && ");
                let then = if command.is_empty() {
                    "exec \"${SHELL:-sh}\"".to_owned()
                } else {
                    "exec \"$@\"".to_owned()
                };
                let script =
                    format!("( {steps} ) || printf '\\nimkr: post_create failed\\n\\n'; {then}");
                let mut wrapped = vec!["sh".to_owned(), "-c".to_owned(), script, "sh".to_owned()];
                wrapped.append(&mut self.agent_argv(&command));
                command = wrapped;
            }
        }
        // A session started for it (`imkr spawn --worktree`): in place of
        // its empty first shell, not in a window beside it.
        let target = if started_for { 0 } else { n };
        let reply = self.new_pane(
            &command,
            false,
            Some(target),
            Some(dir.clone()),
            started_for,
            (Axis::Row, None, false),
        )?;
        let n = reply["workspace"].as_u64().map_or(n, |w| w as u8);
        if let (Some((tool, name)), Some(pane)) = (account, reply["pane"].as_u64())
            && let Some(pane) = self.panes.get_mut(&(pane as PaneId))
        {
            set_account(&mut pane.accounts, &tool, &name);
        }
        self.switch_workspace(n);
        self.ws.name = Some(name.to_owned());
        Ok(serde_json::json!({ "window": n, "dir": dir, "pane": reply["pane"] }))
    }

    /// `command` with a placeholder as its program (`<claude>`, see
    /// `Config::expand_agents`) run through the shell as filled in, its
    /// arguments passed on unchanged.
    fn agent_argv(&self, command: &[String]) -> Vec<String> {
        let Some(first) = command.first() else {
            return Vec::new();
        };
        if !(first.starts_with('<') && first.ends_with('>')) {
            return command.to_vec();
        }
        let filled = self.config.expand_agents(first, &imkr_path());
        if filled == *first {
            return command.to_vec();
        }
        let mut argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            format!("exec {filled} \"$@\""),
            "sh".to_owned(),
        ];
        argv.extend(command[1..].iter().cloned());
        argv
    }

    /// Types `command` into `shell`, the first shell of a session started
    /// for it, in `cwd` (`new_pane`).
    fn type_first(&mut self, shell: PaneId, command: &[String], cwd: Option<PathBuf>) -> Reply {
        let first = &command[0];
        let filled = self.config.expand_agents(first, &imkr_path());
        // A placeholder is shell already; anything else is one word.
        let program = if first.starts_with('<') && first.ends_with('>') && filled != *first {
            filled
        } else {
            crate::client::sh_quote(first)
        };
        let mut line = program;
        for arg in &command[1..] {
            line.push(' ');
            line.push_str(&crate::client::sh_quote(arg));
        }
        let pane = self
            .panes
            .get_mut(&shell)
            .ok_or("the first shell is gone")?;
        if let Some((tool, name)) = placeholder_account(command, &self.config.default_agent) {
            set_account(&mut pane.accounts, &tool, &name);
        }
        // The server usually starts where it was asked to, see
        // `client::start_server`.
        if let Some(cwd) = cwd.filter(|cwd| pane.cwd().as_ref() != Some(cwd)) {
            let dir = crate::client::sh_quote(&cwd.to_string_lossy());
            line = format!("cd -- {dir} && {line}");
        }
        self.type_into(shell, &line, true)?;
        self.first_shell = None;
        Ok(serde_json::json!({ "pane": shell, "workspace": self.workspace }))
    }

    /// Writes down under which account the agent session in `pane` runs,
    /// for the usage ai-brain-harness reports (#9352, `sittings`): when the
    /// session or its account is new to this pane.
    fn note_sitting(&mut self, pane: PaneId) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let (Some(session), Some(tool)) = (p.session.clone(), p.program()) else {
            return;
        };
        if !crate::account::TOOLS.contains(&tool.as_str()) {
            return;
        }
        let name = p
            .accounts
            .get(&tool)
            .cloned()
            .unwrap_or_else(|| crate::account::STANDARD.to_owned());
        let key = (session.clone(), format!("{tool}:{name}"));
        if self.noted.get(&pane) == Some(&key) {
            return;
        }
        self.noted.insert(pane, key);
        let account = crate::account::Store::here()
            .ok()
            .and_then(|store| {
                let found = store.find(&tool, &name)?;
                Some(crate::account::shown(&store, &found))
            })
            .unwrap_or(name)
            .to_lowercase();
        let agent = protocol::session_name();
        let seen = crate::sittings::Seen {
            session: &session,
            tool: &tool,
            account: &account,
            agent: &agent,
            by: self.by.as_deref(),
            keeper: self.keeper,
        };
        let now = crate::sittings::iso(persist::now());
        if let Err(error) =
            crate::sittings::dir().and_then(|dir| crate::sittings::note(&dir, &seen, &now))
        {
            eprintln!("imkr: could not note the session of pane {pane}: {error}");
        }
    }

    /// Marks this session as started for `by` (#9087), when given.
    fn take_by(&mut self, by: Option<String>) {
        if let Some(by) = by.map(|by| by.trim().to_owned()) {
            self.by = Some(by).filter(|by| !by.is_empty());
        }
    }

    fn new_pane(
        &mut self,
        command: &[String],
        float: bool,
        workspace: Option<u8>,
        cwd: Option<PathBuf>,
        fresh: bool,
        (axis, ratio, on_top): (Axis, Option<f32>, bool),
    ) -> Reply {
        // `imkr new --start --window 0` started this server for this very
        // program: it belongs in the first window, not in a second one
        // beside the empty shell a new session comes with (#9068). It is
        // typed into that shell, so it is pane 0 and a shell waits under
        // it: an agent there can be ended and started again in another
        // account (`switch_account`, #9291).
        if let Some(shell) = self
            .first_shell
            .filter(|_| fresh && !float && workspace == Some(0) && self.panes.len() == 1)
            && !command.is_empty()
        {
            return self.type_first(shell, command, cwd);
        }
        let account = placeholder_account(command, &self.config.default_agent);
        let command = &self.agent_argv(command);
        // 0: a window of its own, the first free number.
        let n = match workspace {
            Some(0) => self.free_workspace().ok_or("all 9 windows are in use")?,
            n => n.unwrap_or(self.workspace),
        };
        if !(1..=9).contains(&n) {
            return Err(format!("no window {n}, there are 1 to 9"));
        }
        let cwd = cwd.or_else(|| self.focused_cwd());
        let id = self.next_id;
        self.next_id += 1;

        let body = self.body;
        let ws = if n == self.workspace {
            &mut self.ws
        } else {
            self.hidden.entry(n).or_insert_with(Workspace::empty)
        };
        if float {
            ws.add_float(id, body);
        } else if ws.is_empty() {
            *ws = Workspace::new(id);
        } else {
            let split = ws.focus;
            if ws.is_floating(split) || !ws.split_at(axis, id, ratio.unwrap_or(0.5)) {
                ws.add_float(id, body);
            } else if on_top {
                // `above` (`Request::New`): the new pane takes the upper
                // place, with the share given; `below` leaves it under.
                ws.layout.swap(split, id);
            }
        }
        let rect = ws
            .rects(body)
            .into_iter()
            .find_map(|(pane, rect)| (pane == id).then_some(rect))
            .unwrap_or(body);

        let inner = pane_inner(rect);
        let spawned = Pane::spawn(
            Spawn {
                id,
                rows: inner.height,
                cols: inner.width,
                cwd: cwd.as_deref(),
                command,
                socket: &self.socket,
                accounts: &self.accounts,
            },
            self.events.clone(),
        );
        match spawned {
            Ok(mut pane) => {
                if let Some((tool, name)) = &account {
                    set_account(&mut pane.accounts, tool, name);
                }
                self.panes.insert(id, pane);
                Ok(serde_json::json!({ "pane": id, "workspace": n }))
            }
            Err(e) => {
                let ws = if n == self.workspace {
                    &mut self.ws
                } else {
                    self.hidden.get_mut(&n).expect("inserted above")
                };
                ws.remove(id);
                if n != self.workspace && ws.is_empty() {
                    self.hidden.remove(&n);
                }
                Err(format!("{e:#}"))
            }
        }
    }

    /// Watches the Claude logins of the accounts, see `login`: the one imkr
    /// on this machine holding `renew.lock` says once, every
    /// `LOGINS_EVERY` at most, when a login ends soon or is logged out,
    /// with the command that logs it in again.
    fn watch_logins(&mut self) {
        if self
            .logins_checked
            .is_some_and(|at| at.elapsed() < LOGINS_EVERY)
        {
            return;
        }
        self.logins_checked = Some(Instant::now());
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        if self.renewer.is_none() {
            self.renewer = crate::login::take_renewer(&store);
            if self.renewer.is_none() {
                return;
            }
        }
        let mut said = Vec::new();
        let dead: HashSet<String> = crate::login::dead(&store)
            .into_iter()
            .map(|a| a.name)
            .collect();
        let mut newly: Vec<&String> = dead.difference(&self.dead_logins).collect();
        newly.sort();
        for name in newly {
            said.push((
                format!("Claude account {name} is logged out"),
                format!("imkr account login claude:{name}"),
            ));
        }
        self.dead_logins = dead;
        let ending = crate::login::ending(&store);
        self.ending_logins
            .retain(|name| ending.iter().any(|(a, _)| a.name == *name));
        for (account, ends) in ending {
            if self.ending_logins.insert(account.name.clone()) {
                said.push((
                    format!(
                        "Claude login of {} ends {}",
                        account.name,
                        crate::usage::reset_label(ends, crate::persist::now())
                    ),
                    format!("imkr account login claude:{}", account.name),
                ));
            }
        }
        for (title, how) in said {
            self.flash = Some(format!("{title}: {how}"));
            self.send_notification(&title, &how);
        }
    }

    /// Looks at what every agent is doing. When one starts waiting for the
    /// user where the user is not looking, it rings the bell and says so.
    /// Names, for each pane's frame, the subscription or provider its agent
    /// runs in (`Pane::shown_account`). Read from the accounts' login files,
    /// so at most every `ACCOUNTS_EVERY`, and only for Claude and Codex
    /// running here: a hosted window's agent runs in an account there.
    fn name_accounts(&mut self) {
        if self
            .accounts_named
            .is_some_and(|at| at.elapsed() < ACCOUNTS_EVERY)
        {
            return;
        }
        self.accounts_named = Some(Instant::now());
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        let mut known: HashMap<(String, String), String> = HashMap::new();
        for pane in self.panes.values_mut() {
            let tool = pane.program().filter(|p| {
                crate::account::TOOLS.contains(&p.as_str()) && pane.remote_agent().is_none()
            });
            pane.shown_account = tool.and_then(|tool| {
                let name = pane
                    .accounts
                    .get(&tool)
                    .cloned()
                    .unwrap_or_else(|| crate::account::STANDARD.to_owned());
                if let Some(shown) = known.get(&(tool.clone(), name.clone())) {
                    return Some(shown.clone());
                }
                let account = store.find(&tool, &name)?;
                let shown = crate::account::shown(&store, &account);
                known.insert((tool, name), shown.clone());
                Some(shown)
            });
        }
        self.watch_place_logins(&store);
        self.explain_account_dialogs();
    }

    /// Says when the login of an account changes under the agents running
    /// in it: every agent of one account reads the same login file, so a
    /// `/login` in one of them moves them all to whoever the browser was
    /// signed in as (02.12.2026: a `/login` in the keeper turned the
    /// account acme into department, and every bee in it with it).
    /// imkr cannot stop that — Claude Code writes the file — it says it,
    /// with the panes it hits and the way that moves only one.
    fn watch_place_logins(&mut self, store: &crate::account::Store) {
        let mut now = HashMap::new();
        for tool in crate::account::TOOLS {
            for (account, key) in store.logins(tool) {
                now.insert((account.tool, account.name), key);
            }
        }
        let before = self.place_logins.replace(now.clone());
        let Some(before) = before else {
            return;
        };
        for ((tool, name), was, is) in login_changes(&before, &now) {
            let hit: Vec<PaneId> = self
                .panes
                .iter()
                .filter(|(_, p)| {
                    p.program().as_deref() == Some(tool.as_str())
                        && p.accounts
                            .get(&tool)
                            .map_or(name == crate::account::STANDARD, |n| *n == name)
                })
                .map(|(&id, _)| id)
                .collect();
            let shown = |key: &str| key.split('|').next().unwrap_or(key).to_owned();
            let place = store
                .find(&tool, &name)
                .map(|a| store.label(&a))
                .unwrap_or(name.clone());
            let what = format!(
                "account {place} is {} now, was {} — a /login in one of its agents? {}; \
                 Ctrl+B s c moves one agent to another account",
                shown(&is),
                shown(&was),
                match hit.len() {
                    0 => "no agent of this session runs in it".to_owned(),
                    _ => format!(
                        "every agent in it changed with it, here panes {}",
                        hit.iter()
                            .map(|id| id.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                }
            );
            self.flash = Some(what.clone());
            if let Some(&first) = hit.first() {
                self.notify(first, "account", &what);
            }
        }
    }

    /// Explains the dialogs Claude Code shows because of accounts, where
    /// an agent stops at one: “This session belongs to another account”
    /// (its login changed under it, see `watch_place_logins`) and the
    /// question whether to trust the folder, which each account asks once
    /// for itself — after a switch the agent waits there. Once per pane
    /// and dialog; nothing is answered.
    fn explain_account_dialogs(&mut self) {
        let mut said = Vec::new();
        for (&id, pane) in &self.panes {
            if !pane
                .program()
                .is_some_and(|p| crate::account::TOOLS.contains(&p.as_str()))
            {
                continue;
            }
            let tail = agent::tail(&pane.screen(), 30);
            let Some(dialog) = account_dialog(&tail) else {
                self.account_dialogs.remove(&id);
                continue;
            };
            if self.account_dialogs.get(&id) == Some(&dialog) {
                continue;
            }
            self.account_dialogs.insert(id, dialog);
            let account = pane
                .program()
                .and_then(|tool| pane.accounts.get(&tool).cloned())
                .unwrap_or_else(|| "~/.claude".to_owned());
            said.push((id, account_dialog_text(dialog, id, &account)));
        }
        for (id, what) in said {
            self.flash = Some(what.clone());
            self.notify(id, "account", &what);
        }
    }

    fn update_agents(&mut self) {
        self.finish_switches();
        self.check_resumed();
        self.check_used_up();
        self.check_near_limit();
        for pane in self.panes.values_mut() {
            pane.refresh_meta();
        }
        self.name_accounts();
        self.watch_logins();
        let now = Instant::now();
        if self.carried_until.is_some_and(|until| now > until) {
            self.carried.clear();
            self.carried_until = None;
        }
        let mut seen = HashMap::new();
        for (&id, pane) in &self.panes {
            let Some(state) = pane.agent_state() else {
                continue;
            };
            let since = match self.agents.get(&id) {
                Some(&(old, since)) if old == state => since,
                // Idle before an update or restart: since then.
                _ if state == AgentState::Idle
                    && let Some(at) = self.carried.remove(&id) =>
                {
                    now.checked_sub(Duration::from_secs(unix_now().saturating_sub(at)))
                        .unwrap_or(now)
                }
                _ => now,
            };
            seen.insert(id, (state, since));
        }
        if self.config.notifications == Notifications::System {
            let live: HashSet<_> = self
                .panes
                .keys()
                .map(|&pane| crate::desktop::Source {
                    host: String::new(),
                    session: protocol::session_name(),
                    pane,
                })
                .collect();
            self.desktop.retain_sources("", &live);
            for source in live {
                if !seen.contains_key(&source.pane) {
                    self.desktop.observe(source, "absent", String::new());
                }
            }
        }
        for (&id, &(state, _)) in &seen {
            let was = self.agents.get(&id).map(|(s, _)| *s);
            let kept = match state {
                AgentState::Idle
                    if matches!(was, Some(AgentState::Working | AgentState::Blocked)) =>
                {
                    Some(AgentState::Done)
                }
                AgentState::Working | AgentState::Blocked | AgentState::Failed
                    if was != Some(state) =>
                {
                    Some(state)
                }
                _ => None,
            };
            if kept == Some(AgentState::Done) && self.config.checkpoints {
                self.checkpoint(id);
            }
            if let Some(kept) = kept {
                self.activity.push_back((unix_now(), id, kept));
                if self.activity.len() > 500 {
                    self.activity.pop_front();
                }
            }
            // Nobody looks at anything while detached.
            let in_view = !self.clients.is_empty() && self.ws.contains(id) && self.ws.focus == id;
            if self.config.notifications == Notifications::System {
                let pane = &self.panes[&id];
                let word = match state {
                    AgentState::Blocked => "blocked",
                    AgentState::Failed => "failed",
                    AgentState::Working => "working",
                    _ => "idle",
                };
                let fingerprint = match state {
                    AgentState::Blocked => crate::desktop::question_identity(&agent::tail(
                        pane.screen().screen(),
                        INBOX_LINES,
                    )),
                    AgentState::Failed => pane.failure_reason().to_owned(),
                    _ => String::new(),
                };
                let changed = self.desktop.observe(
                    crate::desktop::Source {
                        host: String::new(),
                        session: protocol::session_name(),
                        pane: id,
                    },
                    word,
                    fingerprint,
                );
                if changed && state == AgentState::Blocked && !in_view {
                    self.notify_desktop(id, "blocked", "needs you");
                }
                if changed && state == AgentState::Failed {
                    let what = format!("stopped: {}", self.panes[&id].failure_reason());
                    self.notify_desktop(id, "failed", &what);
                }
            }
            if state == AgentState::Idle
                && matches!(was, Some(AgentState::Working | AgentState::Blocked))
                && !in_view
            {
                self.unseen.insert(id);
                self.notify(id, "done", "is done");
            }
            if state == AgentState::Blocked && was != Some(AgentState::Blocked) && !in_view {
                self.flash = Some(format!("pane {id} needs you · ^B a"));
                self.broadcast(b"\x07");
                self.notify(id, "blocked", "needs you");
            }
            // Said even in view: it looked busy, and the user waits for it.
            if state == AgentState::Failed && was != Some(AgentState::Failed) {
                let reason = self
                    .panes
                    .get(&id)
                    .map_or_else(|| "error".to_owned(), |p| p.failure_reason().to_owned());
                self.flash = Some(format!("pane {id} stopped: {reason} · ^B a"));
                self.broadcast(b"\x07");
                self.notify(id, "failed", &format!("stopped: {reason}"));
            }
        }
        // Last, after the state messages: a limit makes an agent fail,
        // and "stopped: limit reached" must not cover the line that says
        // which account it goes on in. Also where `Ctrl+B s C` waits for
        // its numbers, with no limit anywhere.
        self.decide_accounts();
        self.unseen.retain(|id| seen.contains_key(id));
        self.tell_taps(&seen);
        self.check_entered();
        self.digest_pings();
        self.mirror_keeper();
        self.deliver_mail();
        self.tell_keeper(&seen);
        if !self.clients.is_empty() {
            self.unseen.remove(&self.ws.focus);
        }
        self.agents = seen;
    }

    /// Tells the keeper of this session (`by`, set by `imkr spawn` and
    /// `new --by`) when one of its agents stops: done, blocked or failed
    /// (#1538). Before, a keeper only learned it when somebody nudged it —
    /// "warum muss ich dich immer erinnern siehst du nicht das die fertig
    /// sind".
    ///
    /// Once per stop (`tells_keeper`), after `STOP_SETTLES`, by the same
    /// way as `imkr msg` (`send_to_keeper`), so it reaches a keeper on
    /// another machine as well and waits in its mailbox like any message.
    /// A pane seen for the first time — a fresh bee, or this server after
    /// an update — only marks where it stands: an idle agent there has
    /// news for nobody.
    fn tell_keeper(&mut self, seen: &HashMap<PaneId, (AgentState, Instant)>) {
        self.keeper_told.retain(|id, _| seen.contains_key(id));
        let Some(by) = self.by.clone().filter(|_| self.config.tell_keeper) else {
            return;
        };
        let session = protocol::session_name();
        let machine = protocol::machine_name();
        let now = Instant::now();
        let mut ids: Vec<PaneId> = seen.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let (state, since) = seen[&id];
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            let program = pane.program().unwrap_or_else(|| "agent".to_owned());
            let from = format!("{program}@{machine}:{session}/{id}");
            // Never to itself: a session that names one of its own panes.
            if crate::cli::same_address(&by, &from) {
                continue;
            }
            let prompts = pane.prompts;
            let told = self.keeper_told.entry(id).or_insert_with(|| KeeperTold {
                word: stop_word(state),
                prompts,
                worked: Duration::ZERO,
                working_from: None,
                turn_from: unix_now(),
                seen_prompts: prompts,
            });
            // A prompt taken: its turn begins now.
            if prompts > told.seen_prompts {
                told.seen_prompts = prompts;
                told.turn_from = unix_now();
            }
            match state {
                AgentState::Working => {
                    let from = *told.working_from.get_or_insert(since);
                    told.worked = told.worked.max(now.duration_since(from));
                }
                _ => told.working_from = None,
            }
            let Some(word) = stop_word(state) else {
                continue;
            };
            if now.duration_since(since) < STOP_SETTLES {
                continue;
            }
            let quiet = matches!(state, AgentState::Idle | AgentState::Done);
            let screen = pane.screen();
            // Its spinner says it works, whatever it reported: no stop.
            if quiet && crate::pane::shows_working(&screen) {
                continue;
            }
            // Stopped with a background job still running, it goes on by
            // itself when the job ends: a stop of its own, not done.
            let jobs = if quiet {
                crate::pane::background_jobs(&screen)
            } else {
                None
            };
            let word = if jobs.is_some() { "waiting" } else { word };
            if !tells_keeper(told, word, true, prompts) {
                continue;
            }
            let turn_from = told.turn_from;
            *told = KeeperTold {
                word: Some(word),
                prompts,
                worked: Duration::ZERO,
                working_from: None,
                turn_from: unix_now(),
                seen_prompts: prompts,
            };
            let wrote = self.mail_log.iter().any(|note| {
                note.pane == id
                    && note.sent
                    && note.what == protocol::MailWhat::Message
                    && note.at >= turn_from
                    && !note.text.starts_with("[imkr] bee ")
                    && crate::cli::same_address(&note.peer, &by)
            });
            let said = match state {
                _ if jobs.is_some() => jobs,
                AgentState::Failed => Some(pane.failure_reason().to_owned()),
                _ => crate::pane::last_said(&screen),
            };
            drop(screen);
            let text = keeper_note(&session, &from, word, said.as_deref(), wrote);
            self.note_mail(id, &by, true, &text);
            send_to_keeper(&by, &from, &text);
        }
    }

    /// Takes a checkpoint of the repository the agent in pane `id` works
    /// in, in the background; outside a repository nothing happens.
    fn checkpoint(&self, id: PaneId) {
        let Some(cwd) = self.panes.get(&id).and_then(|pane| pane.cwd()) else {
            return;
        };
        let name = format!("{}-{id}", protocol::session_name());
        let who = format!(
            "{} › {}",
            self.window_name_of(id).unwrap_or_default(),
            self.pane_who(id).unwrap_or_default()
        );
        let time = protocol::chrono_like(unix_now()).unwrap_or_default();
        let message = format!("imkr: {who}, turn done at {time}");
        thread::spawn(move || {
            if let Err(e) = crate::checkpoint::take(&cwd, &name, &message)
                && !e.to_string().contains("not a git repository")
            {
                eprintln!("checkpoint of pane {id}: {e:#}");
            }
        });
    }

    /// Tells the user outside imkr that the agent in pane `id` `what`,
    /// e.g. "needs you", the way the settings say, and pushes it to the
    /// phone when `[push]` wants `kind` (`blocked`, `failed`, `account`,
    /// `done`).
    fn notify(&mut self, id: PaneId, kind: &str, what: &str) {
        self.notify_with_desktop(id, kind, what, true);
    }

    fn notify_with_desktop(&mut self, id: PaneId, kind: &str, what: &str, emit_system: bool) {
        let Some(who) = self.pane_who(id) else {
            return;
        };
        self.push(id, kind, &who, what);
        let cwd = self.panes.get(&id).and_then(|pane| pane.cwd());
        let place = match (self.workspace_of(id), cwd) {
            (Some(n), Some(cwd)) => format!("window {n} · {}", tilde(&cwd)),
            (Some(n), None) => format!("window {n}"),
            _ => String::new(),
        };
        if self.config.notifications == Notifications::System {
            if emit_system {
                self.notify_desktop(id, kind, what);
            }
        } else {
            self.send_notification(&format!("{who} {what}"), &place);
        }
    }

    fn notify_desktop(&mut self, id: PaneId, kind: &str, what: &str) {
        self.notify_desktop_identified(id, kind, what, what);
    }

    fn notify_desktop_identified(&mut self, id: PaneId, kind: &str, what: &str, identity: &str) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (title, body) = crate::desktop::event(
            kind,
            what,
            pane.program().as_deref(),
            pane.name.as_deref(),
            self.window_name_of(id).as_deref(),
            &protocol::session_name(),
            id,
        );
        self.desktop.submit(
            crate::desktop::Alert {
                source: crate::desktop::Source {
                    host: String::new(),
                    session: protocol::session_name(),
                    pane: id,
                },
                kind: kind.into(),
                detail: identity.into(),
                title,
                body,
            },
            Instant::now(),
        );
    }

    /// An agent asks to see or drive this machine's screen, with
    /// `computer_use = "ask"` (#9074). The question goes in front of
    /// whoever is attached, and a notification goes out as well: the
    /// agent waits ninety seconds, and the user may be looking elsewhere.
    ///
    /// The answer does not travel back over this connection — the asking
    /// command is another process, and it reads `screen::Grant`.
    fn screen_ask(&mut self, who: &str, what: &str) -> serde_json::Value {
        let doing = if what == "drive" {
            "see and drive"
        } else {
            "see"
        };
        self.screen_ask = Some((who.to_owned(), what.to_owned()));
        self.mode = Mode::Confirm(Action::AllowScreen);
        self.flash = Some(format!("{who} wants to {doing} this screen — y allows it"));
        self.send_notification(
            &format!("{who} wants to {doing} this screen"),
            &format!(
                "imkr on {} · y allows it for {} minutes",
                protocol::machine_name(),
                crate::screen::GRANT_FOR.as_secs() / 60
            ),
        );
        serde_json::json!({ "asked": self.attached, "session": protocol::session_name() })
    }

    /// `y` on that question: half an hour for whoever asked.
    fn allow_screen(&mut self) {
        let who = self
            .screen_ask
            .take()
            .map(|(who, _)| who)
            .unwrap_or_default();
        self.flash = Some(match crate::screen::allow(&who) {
            Ok(grant) => {
                self.screen_use = grant;
                format!(
                    "{who} may use this screen for {} minutes",
                    crate::screen::GRANT_FOR.as_secs() / 60
                )
            }
            Err(e) => format!("not allowed: {e:#}"),
        });
    }

    /// `Ctrl+B s e`: off → ask → on and back to off, saved right away
    /// (#9095). The same step the settings menu takes, so there is one
    /// order of the three values (`ComputerUse::ALL`).
    ///
    /// **It writes the config file, and the file is the whole config.**
    /// `computer_use` is one of `settings::LOCAL_KEYS` and never travels
    /// to another machine, but saving here is no different from the
    /// settings menu or `Ctrl+B b`: what imkr parsed, it writes back.
    /// Keys it does not know and comments are not kept — that is older
    /// than this key and the same for every switch in imkr.
    fn step_computer_use(&mut self) {
        self.config.computer_use = crate::config::step_in(
            &crate::screen::ComputerUse::ALL,
            &self.config.computer_use,
            true,
        );
        let word = self.config.computer_use.word();
        let note = match self.config.computer_use {
            crate::screen::ComputerUse::Off => "nobody sees or drives this screen",
            crate::screen::ComputerUse::Ask => "imkr asks here first, E allows it now",
            crate::screen::ComputerUse::On => "agents may see and drive this screen",
        };
        self.flash = Some(match self.config.save() {
            Ok(_) => format!("agents may use this screen: {word} — {note}"),
            Err(e) => format!("agents may use this screen: {word} (not saved: {e:#})"),
        });
    }

    /// `Ctrl+B s E`: the permission `imkr screen allow` gives, from here —
    /// and the way back when one holds. The answer belongs to whoever
    /// sits at this machine, and that is who pressed the key.
    ///
    /// With the setting off it gives nothing: `cli::permit` turns agents
    /// away before it ever looks at the permission, so a half-hour grant
    /// would say yes on the bar and no to every agent.
    fn allow_screen_now(&mut self) {
        if self.config.computer_use == crate::screen::ComputerUse::Off {
            self.flash =
                Some("agents may not use this screen at all — e steps that to ask".to_owned());
            return;
        }
        let holds = crate::screen::grant().allowed();
        self.flash = Some(if holds {
            match crate::screen::refuse("the user here") {
                Ok(()) => "the screen stays yours".to_owned(),
                Err(e) => format!("not taken back: {e:#}"),
            }
        } else {
            match crate::screen::allow("the user here") {
                Ok(grant) => format!(
                    "agents may use this screen for {} minutes",
                    grant.left().unwrap_or_default().as_secs() / 60
                ),
                Err(e) => format!("not allowed: {e:#}"),
            }
        });
        self.screen_use = crate::screen::grant();
        self.screen_ask = None;
    }

    /// Any other key: a no, said right away so nobody waits for it.
    fn refuse_screen(&mut self) {
        let who = self
            .screen_ask
            .take()
            .map(|(who, _)| who)
            .unwrap_or_default();
        let _ = crate::screen::refuse(&who);
        self.screen_use = crate::screen::grant();
        self.flash = Some("the screen stays yours".to_owned());
    }

    /// Pushes what happened in pane `id` to the phone, see `push`, and
    /// puts it in AI Brain's shared inbox, see `brain` (#536).
    ///
    /// **Two ways out of one gate.** They hold each other's event back
    /// against flicker (`PUSH_AGAIN`), because it is one event. What they
    /// do not share is `quiet`: while the user types here, the phone stays
    /// silent — they are looking at it. The inbox is a list and not an
    /// interruption, and leaving out what happened while somebody worked
    /// would leave out exactly the lines they go through afterwards.
    fn push(&mut self, id: PaneId, kind: &str, who: &str, what: &str) {
        let to_brain = self.config.brain_inbox && crate::brain::connected();
        if !self.config.push.wants(kind) && !to_brain {
            return;
        }
        let key = (id, kind.to_owned());
        if self
            .pushed
            .get(&key)
            .is_some_and(|at| at.elapsed() < PUSH_AGAIN)
        {
            return;
        }
        let quiet = Duration::from_secs(self.config.push.quiet);
        let typing =
            !self.clients.is_empty() && self.user_at.is_some_and(|at| at.elapsed() < quiet);
        let to_phone = self.config.push.wants(kind) && !typing;
        if !to_phone && !to_brain {
            return;
        }
        self.pushed.retain(|_, at| at.elapsed() < PUSH_AGAIN);
        self.pushed.insert(key, Instant::now());
        let push = &self.config.push;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let screen = if matches!(kind, "blocked" | "failed") {
            agent::tail(pane.screen().screen(), INBOX_LINES)
        } else {
            String::new()
        };
        let link = push
            .link
            .clone()
            .unwrap_or_else(|| match &self.config.web_listen {
                Some(listen) if self.config.web => format!("http://{listen}"),
                _ => String::new(),
            });
        let event = crate::push::Event {
            kind: kind.to_owned(),
            machine: protocol::machine_name(),
            session: protocol::session_name(),
            pane: id as u64,
            window: self.workspace_of(id).unwrap_or(0),
            agent: who.to_owned(),
            text: what.to_owned(),
            task: pane.title(),
            screen,
            link,
        };
        if to_brain {
            // The same event, told differently: the phone gets machine and
            // session in the title because a notification is one line, the
            // inbox keeps them as fields and shows them under the line.
            crate::brain::report(crate::brain::Note {
                kind: event.kind.clone(),
                machine: event.machine.clone(),
                session: event.session.clone(),
                pane: id,
                window: event.window,
                agent: event.agent.clone(),
                title: format!("{who} {what}"),
                text: event.message(),
                link: event.link.clone(),
            });
        }
        if to_phone {
            crate::push::send(push, event);
        }
    }

    /// The name pane `id` goes by in notifications: its name, else its
    /// program.
    fn pane_who(&self, id: PaneId) -> Option<String> {
        let pane = self.panes.get(&id)?;
        Some(
            pane.name
                .clone()
                .or_else(|| pane.program())
                .unwrap_or_else(|| "agent".into()),
        )
    }

    /// Sends a notification with `title` and `body` the way the settings
    /// say: through `notify-send`, as OSC 9 to the terminal, or not at all.
    fn send_notification(&mut self, title: &str, body: &str) {
        match self.config.notifications {
            Notifications::Off => {}
            Notifications::Terminal => {
                let text = match body {
                    "" => format!("imkr: {title}"),
                    body => format!("imkr: {title} · {body}"),
                };
                let text: String = text.chars().filter(|c| !c.is_control()).collect();
                self.broadcast(format!("\x1b]9;{text}\x07").as_bytes());
            }
            Notifications::System => {
                let spawned = std::process::Command::new("notify-send")
                    .args(["--app-name=imkr", title, body])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                // Reaped on a thread of its own, so the loop never waits.
                if let Ok(mut child) = spawned {
                    thread::spawn(move || child.wait());
                }
            }
        }
    }

    /// The state to show for pane `id`: done while an idle agent has not
    /// been looked at.
    fn shown_state(&self, id: PaneId) -> Option<AgentState> {
        let (state, _) = self.agents.get(&id)?;
        if *state == AgentState::Idle && self.unseen.contains(&id) {
            Some(AgentState::Done)
        } else {
            Some(*state)
        }
    }

    /// The name of the window pane `id` is in, else the name of its
    /// directory, which is what the sidebar calls a window without one.
    fn window_name_of(&self, id: PaneId) -> Option<String> {
        let n = self.workspace_of(id)?;
        let ws = self.workspace_ref(n)?;
        ws.name.clone().or_else(|| {
            let cwd = self.panes.get(&ws.focus)?.cwd()?;
            Some(cwd.file_name()?.to_string_lossy().into_owned())
        })
    }

    /// The number of the workspace that contains pane `id`.
    /// This session's agent dots: each agent's state and window.
    fn own_dots(&self) -> Vec<(AgentState, Option<u8>)> {
        let mut dots: Vec<(AgentState, Option<u8>)> = self
            .panes
            .keys()
            .filter_map(|&id| Some((self.shown_state(id)?, self.workspace_of(id))))
            .collect();
        protocol::sort_dots(&mut dots);
        dots
    }

    fn workspace_of(&self, id: PaneId) -> Option<u8> {
        if self.ws.contains(id) {
            return Some(self.workspace);
        }
        self.hidden
            .iter()
            .find_map(|(n, ws)| ws.contains(id).then_some(*n))
    }

    /// Shows pane `id`, switching to its workspace if needed.
    fn reveal(&mut self, id: PaneId) {
        if !self.ws.contains(id) {
            let Some(n) = self.workspace_of(id) else {
                return;
            };
            self.show(n);
        }
        self.ws.focus(id);
    }

    /// What the sidebar shows.
    fn sidebar_data(&self) -> sidebar::Data {
        let dir_name = |id: PaneId| {
            self.panes
                .get(&id)
                .and_then(Pane::cwd)
                .and_then(|cwd| cwd.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default()
        };
        let workspaces = self
            .workspaces()
            .into_iter()
            .map(|n| {
                let ws = if n == self.workspace {
                    &self.ws
                } else {
                    &self.hidden[&n]
                };
                let states: Vec<AgentState> = ws
                    .panes()
                    .iter()
                    .filter_map(|id| self.shown_state(*id))
                    .collect();
                sidebar::WorkspaceRow {
                    number: n,
                    name: ws.name.clone().unwrap_or_else(|| dir_name(ws.focus)),
                    active: n == self.workspace,
                    state: states.iter().copied().min_by_key(|s| sidebar::urgency(*s)),
                    agents: states.len(),
                }
            })
            .collect();

        let now = Instant::now();
        let mut agents: Vec<sidebar::AgentRow> = self
            .agents
            .iter()
            .filter_map(|(&id, &(_, since))| {
                let pane = self.panes.get(&id)?;
                Some(sidebar::AgentRow {
                    pane: id,
                    program: pane
                        .name
                        .clone()
                        .or_else(|| pane.program())
                        .unwrap_or_default(),
                    workspace: self.workspace_of(id)?,
                    dir: self.window_name_of(id).unwrap_or_else(|| dir_name(id)),
                    state: self.shown_state(id)?,
                    since: now - since,
                    focused: id == self.ws.focus,
                    meta: pane.meta_label(),
                    title: pane.title(),
                })
            })
            .collect();
        // Those that need the user first, and among them the longest waiting.
        agents.sort_by_key(|a| {
            (
                sidebar::urgency(a.state),
                std::cmp::Reverse(a.since),
                a.pane,
            )
        });

        let branch = self.focused_cwd().and_then(|cwd| sidebar::git_branch(&cwd));
        // Taken apart from the rest: `machine_label` below takes the lock.
        let phones = self
            .places
            .lock()
            .unwrap()
            .web
            .iter()
            .map(|seen| (seen.device.clone(), seen.viewing.clone()))
            .collect();
        let keepers = self.keeper_places(&self.places.lock_ok().clone());
        sidebar::Data {
            phones,
            workspaces,
            sessions: self.session_rows(),
            other_agents: self
                .other_agents()
                .into_iter()
                .enumerate()
                .filter_map(|(index, (place, agent))| {
                    Some(sidebar::OtherAgentRow {
                        keeper: keepers.contains(&place),
                        machine: self.machine_label(place.host.as_deref()),
                        session: place.name,
                        index,
                        program: agent.program,
                        workspace: agent.workspace,
                        dir: agent.dir,
                        state: AgentState::from_name(&agent.state)?,
                        since: Duration::from_secs(agent.since),
                        title: agent.title,
                    })
                })
                .collect(),
            here: self.machine_label(None),
            session: protocol::session_name(),
            keeper: self.keeper,
            popups: self.popup_rows(),
            agents,
            branch,
            changes: self
                .git
                .as_ref()
                .map(|g| g.changes.clone())
                .unwrap_or_default(),
            files: self.file_rows(),
        }
    }

    /// The sessions for the sidebar: those here, this one with its own
    /// agents, then every other machine's. Only running ones: those that
    /// stopped or were closed are in `Ctrl+B S`.
    fn session_rows(&self) -> Vec<sidebar::SessionRow> {
        let current = protocol::session_name();
        let places = self.places.lock_ok().clone();
        let mut here = places.local.clone();
        let states: Vec<AgentState> = self
            .panes
            .keys()
            .filter_map(|id| self.shown_state(*id))
            .collect();
        let mut own = protocol::SessionInfo {
            name: current.clone(),
            keeper: self.keeper,
            ..Default::default()
        };
        for state in states {
            *own.agents.entry(state.name().to_owned()).or_default() += 1;
        }
        here.push(own);
        // What runs first, keepers on top (#9133), then what can come back.
        here.sort_by(|a, b| {
            (a.dormant.is_some(), !a.keeper, &a.name).cmp(&(
                b.dormant.is_some(),
                !b.keeper,
                &b.name,
            ))
        });
        let row = |host: Option<String>, info: &protocol::SessionInfo| sidebar::SessionRow {
            current: host.is_none() && info.name == current,
            machine: self.machine_label(host.as_deref()),
            dots: if host.is_none() && info.name == current {
                self.own_dots()
            } else {
                info.dots()
            },
            // The address as it stands; the label and the indent come
            // once the whole list is in (`tree_order`).
            by: Some(info.by.clone()).filter(|by| !by.is_empty()),
            depth: 0,
            elsewhere: None,
            host,
            name: info.name.clone(),
            problem: None,
            offline: false,
            dormant: info.dormant.is_some(),
            keeper: info.keeper,
            questions: info.questions,
        };
        let mut rows: Vec<sidebar::SessionRow> = here.iter().map(|info| row(None, info)).collect();
        if let Some(origin) = self.origin.clone() {
            let mut infos = origin_infos(&origin);
            infos.sort_by_key(|info| !info.keeper);
            for info in infos {
                rows.push(row(Some(origin.host.clone()), &info));
            }
        }
        for (host, sessions) in &self.known_hosts() {
            match sessions {
                // Nothing runs there: said so, not shown as a session.
                Ok(sessions) if !sessions.iter().any(protocol::SessionInfo::runs) => {
                    rows.push(sidebar::SessionRow {
                        host: Some(host.clone()),
                        machine: self.machine_label(Some(host)),
                        name: String::new(),
                        current: false,
                        dots: Vec::new(),
                        problem: Some("no session yet".into()),
                        offline: false,
                        dormant: false,
                        by: None,
                        depth: 0,
                        elsewhere: None,
                        keeper: false,
                        questions: 0,
                    });
                }
                Ok(sessions) => {
                    let mut sessions: Vec<&protocol::SessionInfo> = sessions.iter().collect();
                    sessions.sort_by_key(|info| !info.keeper);
                    rows.extend(
                        sessions
                            .into_iter()
                            .map(|info| row(Some(host.clone()), info)),
                    );
                }
                Err(e) => {
                    rows.push(sidebar::SessionRow {
                        host: Some(host.clone()),
                        machine: self.machine_label(Some(host)),
                        name: String::new(),
                        current: false,
                        dots: Vec::new(),
                        problem: Some(short_problem(e)),
                        offline: true,
                        dormant: false,
                        by: None,
                        depth: 0,
                        elsewhere: None,
                        keeper: false,
                        questions: 0,
                    });
                    // What ran there when it last answered, greyed out.
                    let seen = places.last_seen.get(host).cloned().unwrap_or_default();
                    for name in seen {
                        rows.push(sidebar::SessionRow {
                            host: Some(host.clone()),
                            machine: self.machine_label(Some(host)),
                            name,
                            current: false,
                            dots: Vec::new(),
                            problem: None,
                            offline: true,
                            dormant: false,
                            by: None,
                            depth: 0,
                            elsewhere: None,
                            keeper: false,
                            questions: 0,
                        });
                    }
                }
            }
        }
        rows.retain(|row| !row.dormant);
        // Every session that was started for another, right under it;
        // the own session's mark comes from this server, not the poll.
        if let Some(mine) = rows
            .iter_mut()
            .find(|row| row.current && row.host.is_none())
        {
            mine.by = self.by.clone();
        }
        let bosses = self.boss_map(rows.iter().filter_map(|row| row.by.as_deref()));
        let running = |by: &str| matches!(bosses.get(by), Some(Boss::Running(_)));
        let ordered = tree_order(
            rows,
            |row| (row.host.clone(), row.name.clone()),
            |row| {
                let by = row.by.as_deref()?;
                // An orchestrator whose pane is gone keeps no worker
                // under it: the session is on its own, and says so.
                running(by).then_some(())?;
                let place = self.by_place(by, row.host.as_deref())?;
                Some((place.host, place.name))
            },
        );
        // A worker from another machine sits in its orchestrator's group
        // and names its own machine in the line (#9621).
        let roots = root_hosts(&ordered, |row| row.host.clone());
        ordered
            .into_iter()
            .zip(roots)
            .map(|((mut row, depth), root)| {
                row.depth = depth;
                if row.host != root {
                    row.elsewhere = Some(self.machine_word(row.host.as_deref()));
                    row.machine = self.machine_label(root.as_deref());
                }
                // Under its orchestrator the arrow says it; otherwise the
                // line underneath names it, and says when it is gone.
                row.by = match (depth, row.by.take()) {
                    (0, Some(by)) => {
                        let boss = bosses.get(&by).cloned().unwrap_or(Boss::Unknown);
                        Some(Self::by_label(&by, &boss))
                    }
                    _ => None,
                };
                row
            })
            .collect()
    }

    /// This machine's name as the user knows it: the name their client
    /// reached it by, else its hostname.
    fn own_name(&self) -> String {
        self.origin
            .as_ref()
            .and_then(|o| o.via.clone())
            .unwrap_or_else(protocol::hostname)
    }

    /// The machines where nothing runs to go to, with why: those that
    /// answer with no running session, those that do not answer, and those
    /// of the register not reached yet. Each is a place to start one.
    fn empty_hosts(&self) -> Vec<(String, String)> {
        let known = self.known_hosts();
        let unreached = self.places.lock_ok().unreached.clone();
        let origin = self.origin.as_ref().map(|o| o.host.clone());
        empty_hosts(&known, &unreached, origin.as_deref())
    }

    /// Every other machine with its sessions: those this server asks
    /// itself, then those only the client's own machine knows. Neither
    /// this machine nor the client's.
    fn known_hosts(
        &self,
    ) -> Vec<(
        String,
        std::result::Result<Vec<protocol::SessionInfo>, String>,
    )> {
        let mut hosts = self.places.lock_ok().hosts.clone();
        if let Some(origin) = &self.origin {
            // The machine the user sits at shows as ⌂ already; listed here
            // as well (hosts both ways), its sessions came twice.
            hosts.retain(|(host, _)| *host != origin.host);
            let here = protocol::machine_name();
            for info in &origin.hosts {
                let known = hosts.iter().any(|(h, _)| *h == info.host);
                let itself = info.host == here || origin.via.as_deref() == Some(&info.host);
                if !known && !itself && info.host != origin.host {
                    hosts.push((info.host.clone(), Ok(info.sessions.clone())));
                }
            }
        }
        hosts
    }

    /// Tells about agents on other machines the way it tells about its own:
    /// the bar, a bell when one waits, and a notification.
    fn pass_on_alerts(&mut self) {
        if self.config.notifications == Notifications::System {
            let hosts = self.places.lock_ok().hosts.clone();
            for (host, sessions) in &hosts {
                if !crate::desktop::remote_owner(host) {
                    continue;
                }
                if let Ok(sessions) = sessions {
                    let live = sessions
                        .iter()
                        .flat_map(|session| {
                            session
                                .agent_panes
                                .iter()
                                .map(|agent| crate::desktop::Source {
                                    host: host.clone(),
                                    session: session.name.clone(),
                                    pane: agent.pane,
                                })
                        })
                        .collect();
                    self.desktop.retain_sources(host, &live);
                }
                for session in sessions.iter().flatten() {
                    for agent in &session.agent_panes {
                        let fingerprint = if matches!(agent.state.as_str(), "blocked" | "failed") {
                            crate::desktop::question_identity(&agent.tail)
                        } else {
                            String::new()
                        };
                        let source = crate::desktop::Source {
                            host: host.clone(),
                            session: session.name.clone(),
                            pane: agent.pane,
                        };
                        let first = !self.desktop.knows(&source);
                        let changed = self.desktop.observe(source, &agent.state, fingerprint);
                        // A takeover must not lose a question/error the old owner
                        // collected but died before sending. Reannounce active
                        // incidents once; never replay old completions.
                        if (first || changed)
                            && matches!(agent.state.as_str(), "blocked" | "failed")
                        {
                            let what = if agent.state == "blocked" {
                                "needs you"
                            } else {
                                "stopped with an error"
                            };
                            self.desktop.submit(
                                crate::desktop::remote_alert(
                                    host,
                                    &session.name,
                                    agent,
                                    &agent.state,
                                    what,
                                ),
                                Instant::now(),
                            );
                        }
                    }
                }
            }
        }
        let alerts = std::mem::take(&mut self.places.lock_ok().alerts);
        for RemoteAlert {
            host,
            title,
            body,
            desktop,
        } in alerts
        {
            if title.ends_with("needs you") {
                self.broadcast(b"\x07");
            }
            self.flash = Some(format!("{title} · {body}"));
            if self.config.notifications == Notifications::System {
                if crate::desktop::remote_owner(&host) {
                    self.desktop.submit(desktop, Instant::now());
                }
            } else {
                self.send_notification(&title, &body);
            }
        }
    }

    /// The agents of the other sessions, here and elsewhere: grouped by
    /// session, those that need the user first.
    fn other_agents(&self) -> Vec<(Place, protocol::AgentInfo)> {
        let local = self.places.lock_ok().local.clone();
        let hosts = self.known_hosts();
        let mut groups: Vec<(Option<String>, &protocol::SessionInfo)> =
            local.iter().map(|s| (None, s)).collect();
        // The machine the user sits at, as their client last told.
        let origin = self.origin.clone();
        if let Some(origin) = &origin {
            for session in &origin.infos {
                groups.push((Some(origin.host.clone()), session));
            }
        }
        for (host, sessions) in &hosts {
            for session in sessions.iter().flatten() {
                groups.push((Some(host.clone()), session));
            }
        }
        // Agents shown here in a window of their own are this session's.
        let hosted: Vec<(String, String, PaneId)> = self
            .panes
            .values()
            .filter_map(|pane| hosted_target(&pane.foreground_argv()))
            .collect();
        let mut out = Vec::new();
        for (host, session) in groups {
            let mut agents = session.agent_panes.clone();
            agents.retain(|agent| {
                !host.as_ref().is_some_and(|host| {
                    hosted
                        .iter()
                        .any(|(h, s, p)| h == host && *s == session.name && *p == agent.pane)
                })
            });
            agents.sort_by_key(|a| AgentState::from_name(&a.state).map_or(9, sidebar::urgency));
            for agent in agents {
                let place = Place {
                    host: host.clone(),
                    name: session.name.clone(),
                    ..Default::default()
                };
                out.push((place, agent));
            }
        }
        out
    }

    /// Switches to the agent in row `i` of the other sessions' agents and
    /// shows its pane.
    fn go_to_other_agent(&mut self, i: usize) {
        let Some((place, agent)) = self.other_agents().into_iter().nth(i) else {
            return;
        };
        if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
            self.flash =
                Some("this terminal's imkr is too old for other machines, reattach".into());
            return;
        }
        // Clients from before only know sessions, not panes in them.
        if self.active_caps().is_some_and(|caps| caps.panes) {
            self.switch_session(format!("{}#{}", place.target(), agent.pane));
        } else {
            self.switch_session(place.target());
        }
    }

    /// Machine `host` (`None`: this one) as the user sees it: `⌂` for the
    /// one their client runs on, `⇄` for the others. `None` for this one
    /// when they sit at it and no other machine is known: nothing to tell
    /// apart then.
    fn machine_label(&self, host: Option<&str>) -> Option<String> {
        let home = self.origin.as_ref().map(|o| o.host.as_str());
        match (host, home) {
            (None, None) if self.places.lock_ok().hosts.is_empty() => None,
            (None, None) => Some(format!("⌂ {}", protocol::machine_name())),
            (None, Some(_)) => Some(format!("⇄ {}", self.own_name())),
            (Some(h), Some(home)) if h == home => Some(format!("⌂ {h}")),
            (Some(h), _) => Some(format!("⇄ {h}")),
        }
    }

    /// Switches to the session in row `i` of the sidebar.
    fn go_to_row(&mut self, i: usize) {
        let rows = self.session_rows();
        if let Some(row) = rows.get(i) {
            let place = Place {
                host: row.host.clone(),
                name: row.name.clone(),
                ..Default::default()
            };
            self.go_to(&place);
        }
    }

    /// The file tree for the sidebar, with changed files marked.
    fn file_rows(&self) -> Option<(String, Vec<crate::filetree::Entry>)> {
        if !self.config.sidebar.files || self.files.root.as_os_str().is_empty() {
            return None;
        }
        let changed: HashSet<PathBuf> = self
            .git
            .as_ref()
            .map(|g| g.changes.iter().map(|c| g.root.join(&c.path)).collect())
            .unwrap_or_default();
        let mut entries = self.files.entries.clone();
        for entry in &mut entries {
            entry.changed = !entry.dir && changed.contains(&entry.path);
        }
        let root = self.files.root.file_name().map_or_else(
            || tilde(&self.files.root),
            |n| n.to_string_lossy().into_owned(),
        );
        Some((root, entries))
    }

    /// Keeps the file tree on the focused pane's project: its repository,
    /// or else its directory.
    fn refresh_files(&mut self) {
        if self.sidebar.is_none() || !self.config.sidebar.files {
            return;
        }
        let root = match (&self.git, self.focused_cwd()) {
            (Some(git), Some(cwd)) if cwd.starts_with(&git.root) => git.root.clone(),
            (_, Some(cwd)) => cwd,
            (_, None) => return,
        };
        self.files.refresh(&root);
    }

    /// Opens or closes a folder of the file tree, or opens a file in
    /// `$EDITOR`. True for a folder, where the sidebar keeps the keyboard.
    fn open_file(&mut self, i: usize) -> bool {
        if self.files.toggle(i) {
            return true;
        }
        let Some(entry) = self.files.entries.get(i) else {
            return false;
        };
        let path = entry.path.to_string_lossy().into_owned();
        let dir = entry.path.parent().map(PathBuf::from);
        let name = format!("edit {}", entry.name);
        self.float_script(&name, "\"${EDITOR:-nvim}\" \"$1\"", &[&path], dir);
        false
    }

    /// Keeps the row the sidebar's keyboard is on in view.
    fn scroll_sidebar_to_selection(&mut self) {
        let (Mode::Sidebar(selected), Some(area)) = (self.mode, self.sidebar) else {
            return;
        };
        let height = area.height.saturating_sub(2);
        let data = self.sidebar_data();
        self.sidebar_scroll = sidebar::scroll_to_show(&data, height, selected, self.sidebar_scroll)
            .min(sidebar::max_scroll(&data, height));
    }

    /// Focuses the agent that has been waiting longest, in any workspace.
    /// Pressed again, it goes on to the next one.
    fn jump_to_waiting(&mut self) {
        // Agents waiting for the user first, then those that finished
        // unseen, each oldest first.
        let mut waiting: Vec<(PaneId, Instant)> = self
            .agents
            .iter()
            .filter(|(id, (state, _))| {
                matches!(state, AgentState::Blocked | AgentState::Failed)
                    || self.shown_state(**id) == Some(AgentState::Done)
            })
            .map(|(&id, &(_, since))| (id, since))
            .collect();
        waiting.sort_by_key(|&(id, since)| {
            let urgency = self.shown_state(id).map_or(9, sidebar::urgency);
            (urgency, since, id)
        });
        let Some(&(target, _)) = waiting
            .iter()
            .find(|(id, _)| *id != self.ws.focus)
            .or(waiting.first())
        else {
            self.flash = Some("no agent is waiting or done".into());
            return;
        };
        self.reveal(target);
    }

    /// Adopts the active client's new terminal size.
    fn resize_screen(&mut self, cols: u16, rows: u16) -> Result<()> {
        let Some(id) = self.active else {
            return Ok(());
        };
        let Some(client) = self.client_mut(id) else {
            return Ok(());
        };
        client.size = Rect::new(0, 0, cols, rows);
        // Redrawn even at the same size: its screen may hold anything.
        client.terminal = Client::terminal_for(&client.stream, Rect::default())?;
        self.fit_screen(false);
        Ok(())
    }

    fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        if key.kind == KeyEventKind::Release {
            return Ok(());
        }
        if !self.list_key(key) {
            return Ok(());
        }

        match self.mode {
            Mode::Prefix(menu) => {
                // Enter, or ↑/↓ where they mean nothing else, picks from the
                // which-key menu with the arrows.
                let picks = self.config.which_key.enabled
                    && matches!(key.code, KeyCode::Enter | KeyCode::Up | KeyCode::Down)
                    && key.modifiers.is_empty()
                    && bindings::lookup(menu, key).is_none();
                let count = bindings::pick_keys(menu, &self.which_key_commands(menu)).len();
                if picks && count > 0 {
                    let at = if key.code == KeyCode::Up {
                        count - 1
                    } else {
                        0
                    };
                    self.mode = Mode::Pick(menu, at);
                    return Ok(());
                }
                self.mode = Mode::Normal;
                self.command(menu, key)
            }
            Mode::Pick(menu, at) => self.pick_key(menu, at, key),
            Mode::Help(scroll) => {
                self.mode = match key.code {
                    KeyCode::Char('j') | KeyCode::Down => Mode::Help(scroll.saturating_add(1)),
                    KeyCode::Char('k') | KeyCode::Up => Mode::Help(scroll.saturating_sub(1)),
                    KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        Mode::Help(scroll.saturating_add(10))
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        Mode::Help(scroll.saturating_sub(10))
                    }
                    _ => Mode::Normal,
                };
                Ok(())
            }
            Mode::Menu(selected) => {
                self.menu_key(key, selected);
                Ok(())
            }
            Mode::Settings(selected) => {
                self.settings_key(key, selected);
                Ok(())
            }
            Mode::Copy => {
                self.copy_key(key);
                Ok(())
            }
            Mode::Prompt => {
                self.prompt_key(key);
                Ok(())
            }
            Mode::Sidebar(selected) => {
                self.sidebar_key(key, selected);
                Ok(())
            }
            Mode::Picker => {
                self.picker_key(key);
                Ok(())
            }
            Mode::Sessions(selected) => {
                self.sessions_key(key, selected);
                Ok(())
            }
            Mode::Hives(selected) => {
                self.hives_key(key, selected);
                Ok(())
            }
            Mode::Accounts(selected) => {
                self.accounts_key(key, selected);
                Ok(())
            }
            Mode::AgentAccount(selected) => {
                self.agent_account_key(key, selected);
                Ok(())
            }
            Mode::Jump => {
                self.jump_key(key);
                Ok(())
            }
            Mode::MoveTo(window, selected) => {
                self.move_to_key(key, window, selected);
                Ok(())
            }
            Mode::Agents(selected) => {
                self.agents_key(key, selected);
                Ok(())
            }
            Mode::Inbox(selected) => {
                self.inbox_key(key, selected);
                Ok(())
            }
            Mode::Crew(selected) => {
                self.crew_key(key, selected);
                Ok(())
            }
            Mode::Review => {
                self.review_key(key);
                Ok(())
            }
            Mode::Notes => {
                self.notes_key(key);
                Ok(())
            }
            Mode::Layouts(selected) => {
                self.layouts_key(key, selected);
                Ok(())
            }
            Mode::Context(selected) => self.context_key(key, selected),
            Mode::Recap(since, selected) => {
                self.recap_key(key, since, selected);
                Ok(())
            }
            Mode::Windows(selected) => {
                self.spot_list_key(key, selected, false);
                Ok(())
            }
            Mode::Panes(selected) => {
                self.spot_list_key(key, selected, true);
                Ok(())
            }
            Mode::NewSessionWhere(selected) => {
                self.new_session_where_key(key, selected);
                Ok(())
            }
            Mode::NewSessionTemplate(selected) => {
                self.new_session_template_key(key, selected);
                Ok(())
            }
            Mode::NewWindowWhere(selected) => {
                self.new_window_where_key(key, selected)?;
                Ok(())
            }
            Mode::Marks(selected) => {
                self.marks_key(key, selected);
                Ok(())
            }
            Mode::Confirm(Action::ReuseName) => {
                self.mode = Mode::Normal;
                match key.code {
                    KeyCode::Enter | KeyCode::Char('n' | 'N' | 'y' | 'Y') => self.reuse_name(true),
                    KeyCode::Char('r' | 'R') => self.reuse_name(false),
                    _ => self.reuse = None,
                }
                Ok(())
            }
            Mode::Confirm(action) => {
                self.mode = Mode::Normal;
                let yes = matches!(key.code, KeyCode::Char('y' | 'Y'));
                if yes {
                    self.perform(action);
                } else if action == Action::AllowScreen {
                    // A silent cancel would leave the asking command
                    // waiting out its minute and a half for nothing.
                    self.refuse_screen();
                }
                self.confirm_target = None;
                self.confirm_archive = None;
                Ok(())
            }
            Mode::Repeat(until, menu)
                if Instant::now() < until
                    && bindings::lookup(menu, key).is_some_and(Command::repeatable) =>
            {
                self.command(menu, key)
            }
            _ => {
                self.mode = Mode::Normal;
                if is_prefix(key) {
                    self.mode = Mode::Prefix(Menu::Root);
                    return Ok(());
                }
                // Alt+1 … Alt+9: straight to a marked pane, like Harpoon.
                if self.config.marks_on_alt
                    && key.modifiers == KeyModifiers::ALT
                    && let KeyCode::Char(c @ '1'..='9') = key.code
                {
                    self.jump_to_mark(c as usize - '1' as usize);
                    return Ok(());
                }
                self.flash = None;
                self.selection = None;
                let target = self.input_pane();
                let Some(pane) = self.panes.get_mut(&target) else {
                    return Ok(());
                };
                // Typing brings a scrolled back pane to its live screen.
                if pane.scroll_offset() > 0 {
                    pane.scroll_to(0);
                }
                let app_cursor = pane.screen().screen().application_cursor();
                if let Some(bytes) = keys::encode(key, app_cursor) {
                    pane.note_input();
                    pane.note_typed(&bytes);
                    pane.write(&bytes)?;
                }
                Ok(())
            }
        }
    }

    /// What the user's commands or the plugins add to the which-key menu
    /// `menu`, as key and name.
    fn which_key_commands(&self, menu: Menu) -> Vec<(char, String)> {
        match menu {
            Menu::Plugins => self
                .plugins
                .lock()
                .unwrap()
                .iter()
                .flat_map(|p| {
                    let main = p.key.map(|k| (k, p.title().to_owned()));
                    let actions = p
                        .actions
                        .iter()
                        .map(|a| (a.key, format!("{} › {}", p.title(), a.title)));
                    main.into_iter().chain(actions)
                })
                .collect(),
            _ => self
                .config
                .commands
                .iter()
                .map(|c| (c.key, c.name.clone()))
                .collect(),
        }
    }

    /// A key while the which-key menu is picked from with the arrows: ↑/↓
    /// choose in a column, ←/→ the column beside, Enter or Space runs the
    /// entry (a submenu opens picked from too), Backspace goes back to the
    /// main menu, other keys work as ever.
    fn pick_key(&mut self, menu: Menu, at: usize, key: KeyEvent) -> Result<()> {
        let commands = self.which_key_commands(menu);
        let keys = bindings::pick_keys(menu, &commands);
        let count = keys.len().max(1);
        match key.code {
            KeyCode::Down => self.mode = Mode::Pick(menu, (at + 1) % count),
            KeyCode::Up => self.mode = Mode::Pick(menu, (at + count - 1) % count),
            KeyCode::Left | KeyCode::Right => {
                let columns = bindings::pick_columns(menu, &commands);
                let step = if key.code == KeyCode::Left { -1 } else { 1 };
                self.mode = Mode::Pick(menu, bindings::pick_beside(&columns, at, step));
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.mode = Mode::Normal;
                if let Some(&chosen) = keys.get(at) {
                    self.command(menu, chosen)?;
                    if let Mode::Prefix(submenu) = self.mode {
                        self.mode = Mode::Pick(submenu, 0);
                    }
                }
            }
            KeyCode::Backspace if menu != Menu::Root => self.mode = Mode::Pick(Menu::Root, 0),
            KeyCode::Backspace => {}
            KeyCode::Esc => self.mode = Mode::Normal,
            _ => {
                self.mode = Mode::Normal;
                self.command(menu, key)?;
            }
        }
        Ok(())
    }

    /// Whether something unsent would be thrown away by restarting the
    /// agent in pane `id`: a message imkr typed in that the agent has not
    /// taken yet, or a line a human began. Neither is kept anywhere — an
    /// input line lives only in the process (#1305).
    fn unsent_here(&self, id: PaneId) -> Option<Unsent> {
        if self.unsent_typed(id) {
            return Some(Unsent::Message);
        }
        let drafting = self.panes.get(&id).is_some_and(|p| p.drafting());
        drafting.then_some(Unsent::Line)
    }

    /// Starts the chosen agent in pane `id` in `account`. The same agent
    /// resumes its conversation; another reads a durable local handoff. Once its shell is back in front
    /// (`finish_switches`), `imkr account run` starts it with that
    /// account's environment, so no key shows on the screen.
    ///
    /// `keep` refuses the switch while something unsent stands in the
    /// pane. Only the automatic fallback passes `Throw::Away`, and only
    /// after it waited (`decide_accounts`): there the agent sits at its
    /// limit and will never take the line, so waiting for ever would be a
    /// standstill instead of a loss.
    fn switch_account(
        &mut self,
        id: PaneId,
        account: &crate::account::Account,
        keep: Throw,
        brief: Option<&std::path::Path>,
        dir: Option<&std::path::Path>,
        source_session: Option<&str>,
    ) -> Reply {
        if self.switching.contains_key(&id) || self.resumed.contains_key(&id) {
            return Err(format!(
                "pane {id}: an account switch is already in progress"
            ));
        }
        let pane = self.panes.get(&id).ok_or(format!("no pane {id}"))?;
        let current_tool = pane.program();
        let same_tool = current_tool.as_deref() == Some(account.tool.as_str());
        if !current_tool
            .as_deref()
            .is_some_and(|tool| crate::account::TOOLS.contains(&tool))
        {
            return Err(format!(
                "no {tool} runs in pane {id}: start it there with `imkr account run {tool}:{name} -- {tool}`",
                tool = account.tool,
                name = account.name
            ));
        }
        // A restart empties the input line, and nothing keeps it: not the
        // transcript, not the mailbox (imkr took the message out of it to
        // type it in). On 03.11.2026 a switch threw away a decision that
        // had been typed in five seconds earlier — imkr knew both facts
        // and destroyed the first with the second (#1305).
        if keep == Throw::Never
            && let Some(unsent) = self.unsent_here(id)
        {
            return Err(format!(
                "{what} in pane {id} and not taken yet: a switch restarts {tool} and would throw \
                 it away. Wait until the agent takes it, or switch after.",
                what = unsent.what(),
                tool = account.tool
            ));
        }
        // A switch of account is a restart: the environment of a running
        // process cannot be changed from outside. So before the agent is
        // ended, make sure there is a conversation to pick up again —
        // without one it dies for nothing, and takes along whatever it
        // was told (#1305, the bee `fallback-konto`).
        let store = crate::account::Store::here()
            .map_err(|e| format!("cannot read the accounts here: {e}"))?;
        if same_tool
            && store.conversation(&account.tool, pane.session.as_deref())
                == crate::account::Conversation::Missing
        {
            let session = pane.session.as_deref().unwrap_or("unknown");
            return Err(format!(
                "{tool} in pane {id} has nothing saved to pick up again (conversation {session}): \
                 a switch restarts it, so it would be lost. Let it finish one turn, then switch — \
                 or start a new one: `imkr account run {tool}:{name} -- {tool}`",
                tool = account.tool,
                name = account.name
            ));
        }
        // Cross-agent context must be durable before stop_foreground. Resolve
        // Codex's native resume identity here too: never resume an unrelated --last.
        let source_tool = current_tool.as_deref().expect("checked above");
        let source_session =
            crate::handoff::source_session(source_tool, source_session, pane.session.as_deref())
                .map_err(|e| format!("cannot preserve context; source kept running: {e}"))?;
        // `codex resume --last` takes the newest conversation of all, which
        // with two Codex at work is another one's (#9532). Without its own
        // id there is nothing to restart into.
        if same_tool && source_tool == "codex" && source_session.is_none() {
            return Err(format!(
                "codex in pane {id} has not told its session id yet, so a switch could not \
                 pick up its conversation. Its hooks tell it (`imkr hooks --install`, then \
                 trust them once in Codex) after its next turn; or pass the id from Codex's \
                 /status with --source-session."
            ));
        }
        // Preserve the actual original reference base even for a selected symlink.
        let selected_brief = brief
            .map(std::fs::canonicalize)
            .transpose()
            .map_err(|e| format!("cannot read selected brief; source kept running: {e}"))?;
        let brief = selected_brief.as_deref();
        if let Some(origin) = brief.and_then(|p| p.parent()) {
            crate::handoff::check_cwd(origin).map_err(|e| {
                format!("brief reference directory unavailable; source kept running: {e}")
            })?;
        }
        // The foreground agent can chdir without changing its waiting shell.
        // Capture once, validate before SIGTERM, and explicitly cd at startup.
        let cwd = pane
            .cwd()
            .ok_or("source working directory unavailable; source kept running")?;
        let target_cwd = dir.unwrap_or(&cwd);
        crate::handoff::check_cwd(target_cwd).map_err(|e| {
            format!("selected working directory unavailable; source kept running: {e}")
        })?;
        // Each account answers Claude Code's trust question for itself:
        // without this the restarted agent waits at it. Exactly this folder, only if the account it comes
        // from trusts it; a failure costs the question, not the switch.
        if source_tool == "claude"
            && let Some(from) = store.find(
                source_tool,
                pane.accounts
                    .get(source_tool)
                    .map(String::as_str)
                    .unwrap_or(crate::account::STANDARD),
            )
        {
            let _ = store.carry_trust(&from, account, target_cwd);
        }
        let mut source = None;
        if !same_tool || brief.is_some() || source_tool == "codex" {
            let source_account = pane
                .accounts
                .get(source_tool)
                .map(String::as_str)
                .unwrap_or(crate::account::STANDARD);
            let root = store
                .find(source_tool, source_account)
                .and_then(|a| store.dir_of(&a))
                .unwrap_or_else(|| store.usual_dir(source_tool));
            source = Some(
                crate::handoff::locate(
                    source_tool,
                    pane.transcript.as_deref(),
                    source_session,
                    &root,
                    &cwd,
                    pane.foreground_pid().ok_or("source PID unavailable")?,
                )
                .map_err(|e| {
                    let hint = if source_tool == "codex" {
                        "; read local /status in that Codex (no model turn or tokens), then retry account switch with --source-session UUID; a readable saved conversation is still required"
                    } else { "" };
                    format!("cannot preserve context; source kept running: {e}{hint}")
                })?,
            );
        }
        let handoff = if !same_tool || brief.is_some() {
            let source = source.as_ref().expect("resolved above");
            let context = serde_json::json!({
                "machine": protocol::machine_name(), "session": protocol::session_name(),
                "pane": id, "pane_name": pane.name, "cwd": cwd, "target_cwd": target_cwd,
                "work_state": crate::handoff::work_state(target_cwd),
                "keeper": self.keeper, "started_by": self.by,
                "source_tool": source_tool, "source_accounts": pane.accounts,
                "target_tool": account.tool, "target_account": account.name,
                "selected_brief": brief,
                "brief_reference_directory": brief.and_then(|p| p.parent()),
                "keeper_directory": crate::keeper::dir(&protocol::session_name()).ok(),
                "pending_mail": self.mailbox.iter().filter(|m| m.pane == id).collect::<Vec<_>>(),
                "handed_mail": pane.handed, "notes": pane.notes,
            });
            Some(
                crate::handoff::save(
                    &persist::state_dir().map_err(|e| e.to_string())?,
                    source,
                    source_tool,
                    &context,
                    brief,
                )
                .map_err(|e| format!("handoff not saved; source kept running: {e}"))?,
            )
        } else {
            None
        };
        let resume_session = pane
            .session
            .as_deref()
            .or_else(|| source.as_ref().map(|s| s.session.as_str()));
        let line = if let Some(path) = handoff.as_deref() {
            handoff_switch_line(
                &imkr_path(),
                &self.config,
                account,
                path,
                same_tool,
                resume_session,
                brief,
            )
        } else {
            account_switch_line(
                &imkr_path(),
                &self.config,
                account,
                same_tool,
                resume_session,
            )
        };
        let line = switch_in_cwd(&line, target_cwd);
        if !pane.stop_foreground() {
            return Err(format!("could not end the agent in pane {id}"));
        }
        self.switching.insert(
            id,
            Switch {
                line,
                shown: crate::account::shown(&store, account),
                tool: account.tool.clone(),
                account: account.name.clone(),
                since: Instant::now(),
                told: false,
            },
        );
        if handoff.is_some() {
            self.flash = Some(format!("Handoff saved, starting {} …", account.tool));
        }
        // The agent is gone: whatever its hook fetched and it had not acted
        // on was in no context and in no mailbox. Back it goes (#1313).
        self.give_back_mail(id, "its agent was restarted in another account first");
        Ok(
            serde_json::json!({ "pane": id, "tool": account.tool, "account": account.name,
            "conversation": if same_tool { "same" } else { "handoff" }, "handoff": handoff,
            "cwd": target_cwd,
            "brief": handoff.as_ref().filter(|_| brief.is_some()).map(|path| path.parent().expect("package directory").join("brief.md")) }),
        )
    }

    /// Types the commands of `switching` into shells that are back in front,
    /// see `switch_account`; gives up on an agent that does not end.
    fn finish_switches(&mut self) {
        let ids: Vec<PaneId> = self.switching.keys().copied().collect();
        for id in ids {
            let Some(pane) = self.panes.get(&id) else {
                self.switching.remove(&id);
                continue;
            };
            let in_front = agent::is_shell(&pane.foreground_argv());
            let Switch {
                line,
                shown: account,
                tool,
                account: name,
                since,
                told,
            } = self.switching[&id].clone();
            if in_front {
                self.switching.remove(&id);
                // SessionEnd is not guaranteed (Codex has no such hook).
                // The next agent must establish its own session and mail
                // hook, even when it is the same tool in another account.
                let pane = self.panes.get_mut(&id).expect("looked up above");
                // Only now: an agent that never ends keeps its account
                // (#1717), and the pane must not claim the new one.
                set_account(&mut pane.accounts, &tool, &name);
                pane.session = None;
                pane.reported = None;
                pane.failure = None;
                pane.transcript = None;
                pane.meta = None;
                pane.takes_mail = false;
                pane.submitted.clear();
                if let Err(error) = self.type_into(id, &line, true) {
                    let what =
                        format!("pane {id}: could not start the agent in {account}: {error}");
                    self.notify(id, "account", &what);
                    self.flash = Some(what);
                    continue;
                }
                // From here the restart is watched: it must not fail
                // quietly (#1305). The account travels with it, because
                // once the agent is gone the pane no longer names it.
                self.resumed.insert(id, (account, tool, Instant::now()));
            } else if since.elapsed() > SWITCH_GIVE_UP {
                self.switching.remove(&id);
                let what = format!(
                    "pane {id}: the agent did not end in {} min, not switched to {account}",
                    SWITCH_GIVE_UP.as_secs() / 60
                );
                self.notify(id, "account", &what);
                self.flash = Some(what);
            } else if since.elapsed() > SWITCH_WAIT && !told {
                // Still watched: an agent whose end hook runs long ends
                // later, and then the restart goes in after all (#1717).
                if let Some(switch) = self.switching.get_mut(&id) {
                    switch.told = true;
                }
                let what =
                    format!("pane {id}: the agent has not ended yet, {account} starts once it has");
                self.notify(id, "account", &what);
                self.flash = Some(what);
            }
        }
    }

    /// Watches a restarted agent until it is back, and says so when it is
    /// not: picking the conversation up again can fail even where one was
    /// saved, and a session that dies must never die quietly (#1305).
    fn check_resumed(&mut self) {
        let ids: Vec<PaneId> = self.resumed.keys().copied().collect();
        for id in ids {
            let Some(pane) = self.panes.get(&id) else {
                self.resumed.remove(&id);
                continue;
            };
            let (account, tool, since) = self.resumed[&id].clone();
            let waited = since.elapsed();
            if waited < RESUME_GRACE {
                continue;
            }
            let failed = crate::account::resume_failed(&agent::tail(&pane.screen(), USED_UP_LINES));
            let back = pane.program().is_some_and(|p| p == tool);
            let gone = crate::agent::is_shell(&pane.foreground_argv());
            if back && !failed {
                self.resumed.remove(&id);
                continue;
            }
            if !failed && !gone && waited < RESUME_WAIT {
                continue;
            }
            self.resumed.remove(&id);
            let where_to = if account.is_empty() {
                String::new()
            } else {
                format!(" in {account}")
            };
            let what = if failed {
                format!(
                    "pane {id}: the restart{where_to} found no conversation — the agent is gone"
                )
            } else {
                format!("pane {id}: the agent did not come back after the restart{where_to}")
            };
            self.notify(id, "account", &what);
            self.flash = Some(what);
        }
    }

    /// Notices agents whose account is used up (`account::used_up_in` on
    /// the end of their screen), notes it, and goes on in the next free
    /// account or says which, as the settings say.
    fn check_used_up(&mut self) {
        if self.config.account_fallback == crate::config::AccountFallback::Off {
            return;
        }
        let now = crate::persist::now();
        let mut hits = Vec::new();
        for (&id, pane) in &self.panes {
            let Some(tool) = pane
                .program()
                .filter(|p| crate::account::TOOLS.contains(&p.as_str()))
            else {
                continue;
            };
            // A used up account stops the agent: one at work is not.
            if self.shown_state(id) == Some(AgentState::Working)
                || self
                    .used_up_seen
                    .get(&id)
                    .is_some_and(|at| at.elapsed() < USED_UP_QUIET)
            {
                continue;
            }
            let tail = agent::tail(&pane.screen(), USED_UP_LINES);
            if let Some(until) = crate::account::used_up_in(&tail, now) {
                let current = pane
                    .accounts
                    .get(&tool)
                    .cloned()
                    .unwrap_or_else(|| crate::account::STANDARD.to_owned());
                hits.push((id, tool, current, until));
            }
        }
        if hits.is_empty() {
            return;
        }
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        let auto = self.config.account_fallback == crate::config::AccountFallback::Auto;
        for (id, tool, current, until) in hits {
            self.used_up_seen.insert(id, Instant::now());
            if let Some(account) = store.find(&tool, &current) {
                let _ = store.mark_used_up(&account, until);
            }
            self.account_choices.push(AccountChoice {
                pane: id,
                tool,
                current,
                until: Some(until),
                switch: auto,
                throw: Throw::Never,
                said: false,
                since: Instant::now(),
            });
        }
    }

    /// Moves a resting agent whose account has reached
    /// `account_switch_at` percent of its week or five hours to the
    /// freest account below that, before it runs out (#9899). Until then
    /// imkr only switched at the limit message, after the agent had
    /// stopped mid-work.
    ///
    /// Only an agent that rests (`switches_ahead`): one at work would lose
    /// its turn, one that asks something would lose the question. The
    /// switch is `switch_account`'s, so a conversation that is not saved
    /// yet is refused before anything is ended. `account_fallback`
    /// decides as at the limit: `auto` moves, `ask` names the account,
    /// `off` leaves it alone. With no account below the threshold the
    /// agent stays, and imkr says so once.
    fn check_near_limit(&mut self) {
        let at = self.config.account_switch_at;
        if at == 0 || self.config.account_fallback == crate::config::AccountFallback::Off {
            return;
        }
        if self
            .near_limit_at
            .is_some_and(|t| t.elapsed() < NEAR_LIMIT_EVERY)
        {
            return;
        }
        self.near_limit_at = Some(Instant::now());
        let mut resting = Vec::new();
        for (&id, pane) in &self.panes {
            let Some(tool) = pane
                .program()
                .filter(|p| crate::account::TOOLS.contains(&p.as_str()))
            else {
                self.near_limit_said.remove(&id);
                continue;
            };
            if !switches_ahead(self.shown_state(id))
                || self.switching.contains_key(&id)
                || self.resumed.contains_key(&id)
                || self.account_choices.iter().any(|c| c.pane == id)
            {
                continue;
            }
            let current = pane
                .accounts
                .get(&tool)
                .cloned()
                .unwrap_or_else(|| crate::account::STANDARD.to_owned());
            resting.push((id, tool, current));
        }
        if resting.is_empty() {
            return;
        }
        // The numbers are shared by every session here (`usage.json`):
        // only the first to find them old measures.
        let Some(numbers) = crate::usage::cached(NEAR_LIMIT_MEASURED) else {
            self.measure_limits();
            return;
        };
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        let auto = self.config.account_fallback == crate::config::AccountFallback::Auto;
        let name = |account: &str, tool: &str| {
            store
                .find(tool, account)
                .map(|a| crate::account::shown(&store, &a))
                .unwrap_or_else(|| account.to_owned())
        };
        for (id, tool, current) in resting {
            let Some(usage) = crate::usage::numbers_for(&numbers, &tool, &current) else {
                continue;
            };
            if !crate::usage::reaches(usage, f64::from(at)) {
                self.near_limit_said.remove(&id);
                continue;
            }
            let full = crate::usage::fullest(usage)
                .map(crate::usage::window_label)
                .unwrap_or_default();
            let here = name(&current, &tool);
            let lead = format!("{tool} in {here} is at {full}");
            let next = store.freest_below(&tool, &current, &numbers, f64::from(at));
            let (said, text) = match next {
                None => (
                    format!("{current}:stays"),
                    format!("{lead}, and no other account is below {at} % — it stays there"),
                ),
                Some((next, window)) => {
                    let free = window
                        .map(|w| format!(" ({})", crate::usage::window_label(&w)))
                        .unwrap_or_default();
                    let there = crate::account::shown(&store, &next);
                    if !auto {
                        (
                            format!("{current}:ask:{}", next.name),
                            format!(
                                "{lead}: Ctrl+B s C restarts it in {there}{free} before it runs out, {}",
                                crate::config::CHOOSE_ACCOUNT
                            ),
                        )
                    } else {
                        match self.switch_account(id, &next, Throw::Never, None, None, None) {
                            Ok(_) => (
                                format!("{current}:moved:{}", next.name),
                                format!(
                                    "{lead}: restarts {tool} in {there}{free} before it runs out, same conversation"
                                ),
                            ),
                            Err(e) => (
                                format!("{current}:refused:{}", next.name),
                                format!("{lead}, not moved to {there}: {e}"),
                            ),
                        }
                    }
                }
            };
            if self.near_limit_said.get(&id) == Some(&said) {
                continue;
            }
            self.near_limit_said.insert(id, said);
            self.notify(id, "account", &text);
            self.flash = Some(format!("pane {id}: {text}"));
        }
    }

    /// Measures the limits of the accounts in a thread, without the
    /// tokens (`usage::limits`), for `check_near_limit`.
    fn measure_limits(&mut self) {
        if self
            .measuring_usage
            .is_some_and(|at| at.elapsed() < USAGE_WAIT)
        {
            return;
        }
        self.measuring_usage = Some(Instant::now());
        std::thread::spawn(|| {
            let _ = crate::usage::limits();
        });
    }

    /// Acts on the agents in `account_choices` once the usage of the
    /// accounts is measured: switches to the freest one, or says which it
    /// would be. Runs on every tick, as the measurement answers through
    /// `usage::cached` and not through an event.
    ///
    /// Without fresh numbers it starts a measurement and leaves the
    /// decision for a later tick; after `USAGE_WAIT` it decides anyway,
    /// then by the list order (`Store::freest` falls back to it).
    fn decide_accounts(&mut self) {
        if self.account_choices.is_empty() {
            return;
        }
        let numbers = crate::usage::cached(crate::usage::FRESH);
        if numbers.is_none() {
            self.measure_usage();
        }
        let waited = |choice: &AccountChoice| choice.since.elapsed() > USAGE_WAIT;
        if numbers.is_none() && !self.account_choices.iter().any(waited) {
            return;
        }
        let numbers = numbers.unwrap_or_default();
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        let decide: Vec<AccountChoice> = if numbers.is_empty() {
            let mut keep = Vec::new();
            let mut now = Vec::new();
            for choice in self.account_choices.drain(..) {
                if waited(&choice) { &mut now } else { &mut keep }.push(choice);
            }
            self.account_choices = keep;
            now
        } else {
            std::mem::take(&mut self.account_choices)
        };
        for mut choice in decide {
            let id = choice.pane;
            // Something unsent in the pane holds the switch back rather
            // than being thrown away with the process (#1305). Only the
            // automatic way waits: a switch asked for by hand is refused
            // in `switch_account`, so the user can decide. After
            // `UNSENT_WAIT` it goes ahead — the agent sits at its limit
            // and will never take the line, and a standstill nobody sees
            // is no better than the loss.
            let unsent = choice
                .switch
                .then(|| self.unsent_here(id))
                .flatten()
                .filter(|_| choice.throw == Throw::Never);
            match switch_waits_for(unsent, choice.since.elapsed()) {
                Wait::No => {}
                Wait::Yes(what) => {
                    if !choice.said {
                        choice.said = true;
                        self.flash = Some(format!(
                            "pane {id}: {} in — the switch waits for it",
                            what.what()
                        ));
                    }
                    self.account_choices.push(choice);
                    continue;
                }
                Wait::GiveUp(what) => {
                    choice.throw = Throw::Away;
                    let text = format!(
                        "pane {id}: {} in and the agent never took it — switching anyway, send it again afterwards",
                        what.what()
                    );
                    self.notify(id, "account", &text);
                    self.flash = Some(text);
                }
            }
            let text = self.account_text(&store, &choice, &numbers);
            if choice.until.is_some() {
                self.notify(id, "account", &text);
            }
            self.flash = Some(format!("pane {id}: {text}"));
        }
    }

    /// Carries out one decision of `decide_accounts` and says what came of
    /// it: which account, how full both are, and what to press when the
    /// setting is `ask`.
    fn account_text(
        &mut self,
        store: &crate::account::Store,
        choice: &AccountChoice,
        numbers: &[crate::usage::AccountUsage],
    ) -> String {
        let AccountChoice {
            pane: id,
            tool,
            current,
            ..
        } = choice;
        // How full the account it leaves is, where that is known.
        let full = crate::usage::numbers_for(numbers, tool, current)
            .and_then(crate::usage::deciding)
            .map(|w| format!(" ({})", crate::usage::window_label(w)))
            .unwrap_or_default();
        // By the subscription, as the frame and the lists name it: that
        // is the name the user reads everywhere else, and the commands
        // take it too.
        let here = store
            .find(tool, current)
            .map(|account| crate::account::shown(store, &account))
            .unwrap_or_else(|| current.clone());
        let lead = match choice.until {
            Some(until) => {
                let when = crate::protocol::chrono_like(until).unwrap_or_default();
                format!("account {here}{full} used up until {when}")
            }
            None => format!("{tool} runs in {here}{full}"),
        };
        let Some((next, window)) = store.freest(tool, current, numbers) else {
            return match choice.until {
                Some(_) => format!("{lead}, no other free one"),
                None => format!("{lead}, no other free account"),
            };
        };
        let free = window
            .map(|w| format!(" ({})", crate::usage::window_label(&w)))
            .unwrap_or_default();
        let there = crate::account::shown(store, &next);
        if !choice.switch {
            // "there": the key moves the agent in the *focused* pane, and
            // the pane this is about is named in front of the message.
            return format!(
                "{lead}: Ctrl+B s C restarts it there in {there}{free}, {}",
                crate::config::CHOOSE_ACCOUNT
            );
        }
        match self.switch_account(*id, &next, choice.throw, None, None, None) {
            Ok(_) => format!("{lead}: restarts {tool} in {there}{free}, same conversation"),
            Err(e) => format!("{lead}, not switched: {e}"),
        }
    }

    /// Measures what the accounts have used, in a thread: it asks
    /// Anthropic per account and must not hold up the loop. The answer
    /// lands in `usage::cached`, where `decide_accounts` picks it up.
    fn measure_usage(&mut self) {
        if self
            .measuring_usage
            .is_some_and(|at| at.elapsed() < USAGE_WAIT)
        {
            return;
        }
        self.measuring_usage = Some(Instant::now());
        std::thread::spawn(|| {
            // `report` keeps its answer; a failure leaves no numbers, and
            // then the list order decides.
            let _ = crate::usage::report();
        });
    }

    /// `Ctrl+B s C`: moves the agent in the focused pane to the account
    /// with most of its limit left, in the same conversation. The numbers
    /// may have to be measured first, so the switch can come a moment
    /// later — `decide_accounts` does it.
    fn move_to_freest_account(&mut self) {
        let id = self.input_pane();
        let Some(pane) = self.panes.get(&id) else {
            self.flash = Some(format!("no pane {id}"));
            return;
        };
        let Some(tool) = pane
            .program()
            .filter(|p| crate::account::TOOLS.contains(&p.as_str()))
        else {
            self.flash = Some(format!(
                "pane {id}: no agent runs here — {} do",
                crate::account::TOOLS.join(" and ")
            ));
            return;
        };
        if self.account_choices.iter().any(|c| c.pane == id) {
            self.flash = Some(format!("pane {id}: already on its way to another account"));
            return;
        }
        let current = pane
            .accounts
            .get(&tool)
            .cloned()
            .unwrap_or_else(|| crate::account::STANDARD.to_owned());
        self.account_choices.push(AccountChoice {
            pane: id,
            tool,
            current,
            until: None,
            switch: true,
            throw: Throw::Never,
            said: false,
            since: Instant::now(),
        });
        if crate::usage::cached(crate::usage::FRESH).is_none() {
            self.flash = Some(format!("pane {id}: asking what the accounts have used…"));
        }
        self.decide_accounts();
    }

    /// `Ctrl+B s U`: what happens when an account runs out —
    /// off, ask, auto — stepped here as the settings menu steps it
    /// (`config::AccountFallback::ALL`, one order for both).
    ///
    /// **It writes the config file, and the file is the whole config:**
    /// values are kept, comments are not. That is how every switch in
    /// imkr saves, see `step_computer_use`.
    fn step_account_fallback(&mut self) {
        self.config.account_fallback = crate::config::step_in(
            &crate::config::AccountFallback::ALL,
            &self.config.account_fallback,
            true,
        );
        let word = self.config.account_fallback.word();
        let note = match self.config.account_fallback {
            crate::config::AccountFallback::Off => "a used up account just stops the agent",
            crate::config::AccountFallback::Ask => "imkr names the freest account, C switches",
            crate::config::AccountFallback::Auto => "imkr moves the agent there by itself",
        };
        self.flash = Some(match self.config.save() {
            Ok(_) => format!("account used up: {word} — {note}"),
            Err(e) => format!("account used up: {word} (not saved: {e:#})"),
        });
    }

    /// Runs the command bound to `key` after the prefix. Unbound keys just
    /// end the prefix.
    fn command(&mut self, menu: Menu, key: KeyEvent) -> Result<()> {
        let Some(command) = bindings::lookup(menu, key) else {
            if let KeyCode::Char(c) = key.code {
                match menu {
                    Menu::Commands => self.run_user_command(c),
                    Menu::Plugins => {
                        let plugins = self.plugins.lock_ok().clone();
                        if let Some(plugin) = plugins.iter().find(|p| p.key == Some(c)) {
                            self.run_plugin(plugin);
                        } else if let Some((plugin, action)) = plugins
                            .iter()
                            .find_map(|p| p.actions.iter().find(|a| a.key == c).map(|a| (p, a)))
                        {
                            self.run_plugin_action(plugin, action);
                        }
                    }
                    _ => {}
                }
            }
            return Ok(());
        };
        self.run_command(command)?;
        if command.repeatable() {
            self.mode = Mode::Repeat(Instant::now() + REPEAT_TIME, menu);
        }
        Ok(())
    }

    /// Carries out `command`, pressed as a key or clicked as a button.
    fn run_command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::SplitRow => self.split(Axis::Row),
            Command::SplitColumn => self.split(Axis::Column),
            Command::ClosePane => self.mode = Mode::Confirm(Action::ClosePane(self.ws.focus)),
            Command::CloseWorkspace => {
                self.mode = Mode::Confirm(Action::CloseWorkspace(self.workspace));
            }
            Command::NextPane => self.ws.cycle_focus(),
            Command::Focus(dir) => self.ws.focus_direction(dir, self.body),
            Command::Resize(dir, cells) => {
                if !self.ws.resize_float(dir, cells, self.body) {
                    self.ws.layout.resize(self.ws.focus, dir, cells, self.body);
                }
            }
            Command::Move(dir, cells) => {
                self.ws.move_float(dir, cells, self.body);
            }
            Command::ToggleFloat => self.ws.toggle_float(self.body),
            Command::NewFloat => self.new_float(),
            Command::NextFloat => self.ws.next_float(),
            Command::Open(menu) => self.mode = Mode::Prefix(menu),
            Command::Back => self.mode = Mode::Prefix(Menu::Root),
            Command::CopyMode => self.enter_copy(),
            Command::JumpToWaiting => self.jump_to_waiting(),
            Command::RenamePane => self.start_prompt(RenameTarget::Pane(self.ws.focus)),
            // Over a popup, zoom makes it fill everything but the bars.
            Command::Zoom if self.shown_popup().is_some() => self.popup_full = !self.popup_full,
            Command::Zoom => self.ws.toggle_zoom(),
            // From full size, ! is the way back to the popup: what fills the
            // screen already looks like the window it would become.
            Command::BreakPopup if self.shown_popup().is_some() && self.popup_full => {
                self.popup_full = false
            }
            Command::BreakPopup if self.shown_popup().is_some() => self.break_popup(),
            Command::BreakPopup => self.pane_to_popup(),
            Command::PaneToWindow(n) => self.pane_to_window(Some(n)),
            Command::PaneToNewWindow => self.pane_to_window(None),
            Command::Review => self.open_review(),
            Command::Notes => self.open_notes(),
            Command::Layouts => self.mode = Mode::Layouts(0),
            Command::Recap => self.open_recap(),
            Command::WorktreeWindow => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::Worktree,
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
            }
            Command::HostedWindow => {
                self.hosting = true;
                self.mode = Mode::NewSessionWhere(0);
            }
            Command::Sessions => self.open_sessions(),
            Command::Archive => {
                self.show_archive = true;
                self.mode = Mode::Sessions(0);
            }
            Command::Usage => {
                let command = usage_popup(&imkr_path());
                let title = Some("Accounts: usage and limits".to_owned());
                if let Err(e) = self.toggle_popup("usage", title, &command, None) {
                    self.flash = Some(format!("no usage: {e:#}"));
                }
            }
            Command::ShareFolder => {
                let exe = crate::protocol::own_exe()
                    .map_or("imkr".into(), |e| e.to_string_lossy().into_owned());
                let command = vec![exe, "share".into(), "setup".into()];
                let title = Some("Shared folder for files".to_owned());
                if let Err(e) = self.toggle_popup("share", title, &command, None) {
                    self.flash = Some(format!("shared folder: {e:#}"));
                }
            }
            Command::ComputerUse => self.step_computer_use(),
            Command::AllowScreenNow => self.allow_screen_now(),
            Command::Hives => self.mode = Mode::Hives(0),
            Command::Accounts => self.mode = Mode::Accounts(0),
            Command::FreestAccount => self.move_to_freest_account(),
            Command::AccountFallback => self.step_account_fallback(),
            Command::NewAgent => self.new_agent(),
            Command::Jump => {
                self.enter_copy();
                self.start_jump();
            }
            Command::PluginMarket => {
                let exe = crate::protocol::own_exe()
                    .map_or("imkr".into(), |e| e.to_string_lossy().into_owned());
                let command = vec![exe, "plugin".into(), "market".into()];
                let title = Some("Plugin marketplace".to_owned());
                if let Err(e) = self.toggle_popup("marketplace", title, &command, None) {
                    self.flash = Some(format!("marketplace: {e:#}"));
                }
            }
            Command::NewSession => self.new_session(),
            Command::NewWindowElsewhere => self.mode = Mode::NewWindowWhere(0),
            Command::RenameSession => {
                let name = protocol::session_name();
                self.prompt = Some(Prompt {
                    purpose: PromptFor::RenameSession(name.clone()),
                    text: name,
                });
                self.mode = Mode::Prompt;
            }
            Command::EndSession => {
                self.confirm_target = Some(protocol::session_name());
                self.mode = Mode::Confirm(Action::EndSession);
            }
            Command::SaveHive => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::SaveHive,
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
            }
            Command::PickPane | Command::Search => {
                self.picker = Some(Picker {
                    query: String::new(),
                    selected: 0,
                    global: command == Command::Search,
                    hives: if command == Command::Search {
                        persist::hive_infos()
                    } else {
                        Vec::new()
                    },
                });
                self.mode = Mode::Picker;
            }
            Command::ReloadConfig => self.reload_config(),
            Command::ScrollbackEditor => self.scrollback_in_editor(),
            Command::Swap(forward) => self.ws.swap(forward),
            Command::Equalize => self.ws.layout.equalize(),
            Command::LastPane => {
                if let Some(last) = self.last_focus.filter(|id| self.panes.contains_key(id)) {
                    self.reveal(last);
                }
            }
            Command::RenameWorkspace => self.start_prompt(RenameTarget::Workspace(self.workspace)),
            Command::MoveWorkspace => self.mode = Mode::MoveTo(self.workspace, 0),
            Command::Agents => self.mode = Mode::Agents(0),
            Command::Crew => self.mode = Mode::Crew(0),
            Command::Inbox => {
                self.inbox_answer.clear();
                self.inbox_on = self.inbox_items().0.first().map(|(_, _, id)| id.clone());
                self.mode = Mode::Inbox(0);
            }
            Command::Windows => {
                let at = self.workspaces().iter().position(|&n| n == self.workspace);
                self.mode = Mode::Windows(at.unwrap_or(0));
            }
            Command::Panes => {
                let at = self
                    .pane_items()
                    .0
                    .iter()
                    .position(|s| matches!(s, Spot::Pane(id) if *id == self.ws.focus));
                self.mode = Mode::Panes(at.unwrap_or(0));
            }
            Command::Mark => self.mark_focused(),
            Command::Marks => self.mode = Mode::Marks(0),
            Command::TogglePopup => match self.popup.clone() {
                Some(_) => self.popup_shown = !self.popup_shown,
                None => {
                    self.flash =
                        Some("no popup open yet: plugins and `imkr popup` open them".into())
                }
            },
            Command::RenumberWorkspaces => {
                self.flash = Some(if self.renumber_windows() {
                    "windows renumbered".into()
                } else {
                    "windows are numbered without gaps already".into()
                });
            }
            Command::FocusSidebar => self.focus_sidebar(),
            Command::FocusMode => self.focus_mode = !self.focus_mode,
            Command::ToggleSidebar => {
                self.config.sidebar.enabled = !self.config.sidebar.enabled;
                if let Err(e) = self.config.save() {
                    self.config_note = Some(format!("not saved: {e:#}"));
                }
            }
            Command::ScrollBack => {
                self.enter_copy();
                let page = self.focused_inner().map_or(1, |r| r.height as isize);
                self.copy_scroll(page);
            }
            Command::Detach => self.detach_active(),
            Command::DetachOthers => self.detach_others(),
            Command::Quit => self.mode = Mode::Confirm(Action::KillServer),
            Command::Help => self.mode = Mode::Help(0),
            Command::SessionMenu => self.mode = Mode::Menu(0),
            Command::Settings => self.mode = Mode::Settings(0),
            Command::Workspace(n) => self.switch_workspace(n),
            // A new window asks for its name right away, Esc leaves it without one.
            Command::NewWorkspace => match self.free_workspace() {
                Some(n) => {
                    let back = self.workspace;
                    self.switch_workspace(n);
                    if self.workspace == n {
                        self.prompt = Some(Prompt {
                            purpose: PromptFor::NewWindow {
                                window: n,
                                pane: self.ws.focus,
                                back,
                            },
                            text: String::new(),
                        });
                        self.mode = Mode::Prompt;
                    }
                }
                None => self.flash = Some("all 9 windows are in use".into()),
            },
            Command::NextWorkspace => self.step_workspace(true),
            Command::PrevWorkspace => self.step_workspace(false),
            // Prefix twice sends the prefix key itself to the pane.
            Command::SendPrefix => {
                if let Some(pane) = self.panes.get_mut(&self.ws.focus) {
                    pane.write(&[0x02])?;
                }
            }
            Command::Cancel => {}
        }
        Ok(())
    }

    /// Moves through the quit menu with arrows or j/k and picks an entry
    /// with Enter or its letter. Choosing an entry there is already a
    /// deliberate decision, so it is not confirmed again.
    fn menu_key(&mut self, key: KeyEvent, selected: usize) {
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Menu((selected + MENU.len() - 1) % MENU.len());
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Menu((selected + 1) % MENU.len());
                return;
            }
            KeyCode::Enter => Some(MENU[selected].1),
            KeyCode::Char(c) => MENU.iter().find(|(k, _)| *k == c).map(|&(_, e)| e),
            _ => None,
        };
        let Some(entry) = pick else { return };
        self.mode = Mode::Normal;
        match entry {
            MenuEntry::Detach => self.detach_active(),
            MenuEntry::ClosePane => self.close(self.ws.focus),
            MenuEntry::EndSession => self.quit = true,
        }
    }

    /// Moves through the settings and changes the selected one. Every
    /// change applies right away and is saved to the config file.
    fn settings_key(&mut self, key: KeyEvent, selected: usize) {
        let count = SETTINGS.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | ',') => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Settings((selected + count - 1) % count);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Settings((selected + 1) % count);
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'h' | 'l') | KeyCode::Left | KeyCode::Right => {
                let forward = !matches!(key.code, KeyCode::Left | KeyCode::Char('h'));
                (SETTINGS[selected].step)(&mut self.config, forward);
                self.apply_theme();
                self.config_note = Some(match self.config.save() {
                    Ok(path) => format!("saved to {}", tilde(&path)),
                    Err(e) => format!("not saved: {e:#}"),
                });
                self.sync_boot();
            }
            _ => {}
        }
    }

    /// The bar lines, the panes' area and the sidebar's. Focus mode leaves
    /// all of the screen to the panes; a focused sidebar still shows.
    fn areas(&self, screen: Rect) -> (ScreenLayout, Rect, Option<Rect>) {
        if self.focus_mode {
            let layout = ScreenLayout {
                top: None,
                body: screen,
                bottom: None,
            };
            let (body, sidebar) = if self.sidebar_focused() {
                split_sidebar(screen, &self.config.sidebar, true, 0)
            } else {
                (screen, None)
            };
            return (layout, body, sidebar);
        }
        let spacing = &self.config.spacing;
        crate::workspace::set_gaps(spacing.gap_x, spacing.gap_y);
        crate::workspace::set_shared_borders(self.config.shared_borders);
        let layout = screen_layout(screen, &self.config.bars, spacing);
        let (body, sidebar) = split_sidebar(
            layout.body,
            &self.config.sidebar,
            self.sidebar_focused(),
            spacing.gap_x,
        );
        (layout, body, sidebar)
    }

    /// The panes of `ws` that are shown, with their areas. In focus mode
    /// that is only the focused one, over all of the panes' area.
    fn rects_of(&self, ws: &Workspace) -> Vec<(PaneId, Rect)> {
        if self.focus_mode {
            vec![(ws.focus, self.body)]
        } else {
            ws.rects(self.body)
        }
    }

    /// The shown pane at `pos`, the topmost where floating panes overlap.
    fn pane_at(&self, pos: Position) -> Option<(PaneId, Rect)> {
        if self.focus_mode {
            return Some((self.ws.focus, self.body)).filter(|(_, r)| r.contains(pos));
        }
        self.ws.pane_at(pos, self.body)
    }

    /// The area of a pane's screen: inside its border, or all of it in
    /// focus mode, which has no borders.
    fn inner(&self, rect: Rect) -> Rect {
        if self.focus_mode {
            rect
        } else {
            pane_inner(rect)
        }
    }

    /// The area inside the focused pane's border.
    fn focused_inner(&self) -> Option<Rect> {
        self.inner_of(self.ws.focus)
    }

    fn inner_of(&self, id: PaneId) -> Option<Rect> {
        self.rects_of(&self.ws)
            .into_iter()
            .find_map(|(pane, rect)| (pane == id).then(|| self.inner(rect)))
    }

    /// The absolute position of a cell of pane `id` at `row`, `col` in its
    /// current view.
    fn to_abs(&self, id: PaneId, row: u16, col: u16) -> (usize, u16) {
        let Some(pane) = self.panes.get(&id) else {
            return (0, col);
        };
        let top = pane.history_len() - pane.scroll_offset();
        (top + usize::from(row), col)
    }

    /// The view row of absolute row `abs` in pane `id`, outside the view
    /// when negative or past the bottom.
    fn to_view(&self, id: PaneId, abs: usize) -> i64 {
        let Some(pane) = self.panes.get(&id) else {
            return -1;
        };
        let top = pane.history_len() - pane.scroll_offset();
        abs as i64 - top as i64
    }

    /// Copies the selection to the client's clipboard.
    fn copy_selection(&mut self) {
        let Some(sel) = self.selection else { return };
        let Some(pane) = self.panes.get(&sel.pane) else {
            return;
        };
        let text = pane.text(sel.anchor, sel.head);
        if text.is_empty() {
            return;
        }
        let chars = text.chars().count();
        self.send_active(&clipboard::osc52(&text));
        self.flash = Some(format!(
            "copied {chars} {}",
            if chars == 1 {
                "character"
            } else {
                "characters"
            }
        ));
    }

    fn enter_copy(&mut self) {
        let id = self.ws.focus;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (row, col) = pane.screen().screen().cursor_position();
        let pos = self.to_abs(id, row, col);
        self.copy = Some(CopyCursor { pane: id, pos });
        self.selection = None;
        self.mode = Mode::Copy;
    }

    fn leave_copy(&mut self) {
        if let Some(copy) = self.copy.take()
            && let Some(pane) = self.panes.get_mut(&copy.pane)
        {
            pane.scroll_to(0);
        }
        self.mode = Mode::Normal;
    }

    /// Moves the copy cursor by `rows` and `cols`, scrolling to keep it in
    /// view and dragging the selection's head along.
    fn copy_move(&mut self, rows: isize, cols: isize) {
        let Some(mut copy) = self.copy else { return };
        let Some(inner) = self.inner_of(copy.pane) else {
            return;
        };
        let Some(pane) = self.panes.get(&copy.pane) else {
            return;
        };
        let last_row = pane.history_len() + usize::from(inner.height).saturating_sub(1);
        copy.pos.0 = copy.pos.0.saturating_add_signed(rows).min(last_row);
        let col = (copy.pos.1 as isize + cols).clamp(0, inner.width.saturating_sub(1) as isize);
        copy.pos.1 = col as u16;
        self.copy = Some(copy);
        self.copy_show(copy);
    }

    /// Scrolls the copy mode view by `lines`, positive into the history,
    /// and moves the cursor along, like Ctrl-U and Ctrl-D in vim.
    fn copy_scroll(&mut self, lines: isize) {
        let Some(mut copy) = self.copy else { return };
        let Some(pane) = self.panes.get_mut(&copy.pane) else {
            return;
        };
        let before = pane.scroll_offset();
        pane.scroll(lines);
        let moved = pane.scroll_offset() as isize - before as isize;
        copy.pos.0 = copy.pos.0.saturating_add_signed(-moved);
        self.copy = Some(copy);
        if let Some(sel) = &mut self.selection {
            sel.head = copy.pos;
        }
    }

    fn start_jump(&mut self) {
        if self.copy.is_none() {
            return;
        }
        self.jump = Some(Jump::default());
        self.mode = Mode::Jump;
    }

    /// The matches of `query` in every pane on screen, the focused one
    /// first, top to bottom, each labelled with a key that does not go on
    /// any match, so that typing more narrows them down instead.
    fn jump_targets(&self, query: &str) -> Vec<JumpTarget> {
        if query.is_empty() {
            return Vec::new();
        }
        let fold = !query.chars().any(char::is_uppercase);
        let norm = |s: &str| if fold { s.to_lowercase() } else { s.to_owned() };
        let wanted = norm(query);
        let mut rects = self.rects_of(&self.ws);
        rects.sort_by_key(|(id, _)| *id != self.ws.focus);
        let mut targets = Vec::new();
        // Characters that follow a match: typing one of them goes on.
        let mut next = std::collections::HashSet::new();
        for (id, rect) in rects {
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            let inner = self.inner(rect);
            let top = pane.history_len() - pane.scroll_offset();
            for (row, text) in pane
                .rows_from(top, usize::from(inner.height))
                .iter()
                .enumerate()
            {
                let text = norm(text);
                for (byte, _) in text.match_indices(&wanted) {
                    let col = text[..byte].chars().count();
                    if let Some(c) = text[byte + wanted.len()..].chars().next() {
                        next.insert(c.to_ascii_lowercase());
                    }
                    targets.push(JumpTarget {
                        pane: id,
                        pos: (top + row, col as u16),
                        row: row as u16,
                        label: None,
                    });
                }
            }
        }
        // Nearest the cursor first: Enter takes it, and near ones get the
        // first labels, as in flash.nvim. Other panes after, top down.
        let at = self.copy.filter(|c| c.pane == self.ws.focus).map(|c| c.pos);
        targets.sort_by_key(|t| {
            let here = t.pane == self.ws.focus;
            let away = at.filter(|_| here).map_or((t.pos.0, 0), |(row, col)| {
                (t.pos.0.abs_diff(row), usize::from(t.pos.1.abs_diff(col)))
            });
            (!here, away)
        });
        let mut labels = JUMP_LABELS.chars().filter(|c| !next.contains(c));
        for target in &mut targets {
            target.label = labels.next();
        }
        targets
    }

    /// A key while jumping: a label jumps there, other characters narrow the
    /// matches down, Enter takes the first, Backspace takes one back, Esc
    /// goes back to copy mode where it was.
    fn jump_key(&mut self, key: KeyEvent) {
        let Some(mut jump) = self.jump.take() else {
            self.mode = Mode::Copy;
            return;
        };
        let to = match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Copy;
                return;
            }
            // The marked one, nearest the cursor. Space too, as in the
            // which-key pick: a leading one would match every gap.
            KeyCode::Enter => jump.targets.first().copied(),
            KeyCode::Char(' ') if jump.query.is_empty() => None,
            KeyCode::Char(' ') => jump.targets.first().copied(),
            KeyCode::Backspace => {
                jump.query.pop();
                None
            }
            KeyCode::Char(c) if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                match jump.targets.iter().find(|t| t.label == Some(c)) {
                    Some(target) => Some(*target),
                    None => {
                        jump.query.push(c);
                        None
                    }
                }
            }
            _ => None,
        };
        if let Some(target) = to {
            // Into that pane's copy mode, at the match.
            if let Some(copy) = self.copy
                && copy.pane != target.pane
                && let Some(pane) = self.panes.get_mut(&copy.pane)
            {
                pane.scroll_to(0);
            }
            self.ws.focus(target.pane);
            let copy = CopyCursor {
                pane: target.pane,
                pos: target.pos,
            };
            self.copy = Some(copy);
            // With a selection there, the jump moves its end: two jumps
            // mark any stretch of text. One in another pane starts over.
            if self.selection.is_some_and(|s| s.pane != target.pane) {
                self.selection = None;
            }
            self.copy_show(copy);
            self.mode = Mode::Copy;
            return;
        }
        jump.targets = self.jump_targets(&jump.query);
        self.jump = Some(jump);
    }

    /// The labels of a jump over the panes, the matches marked.
    fn draw_jump(&self, frame: &mut Frame) {
        let Some(jump) = &self.jump else { return };
        let t = theme::current();
        let matched = Style::new().fg(t.on_accent).bg(t.subtle);
        let label = Style::new()
            .fg(t.on_accent)
            .bg(t.accent)
            .add_modifier(Modifier::BOLD);
        let rects: HashMap<PaneId, Rect> = self
            .rects_of(&self.ws)
            .into_iter()
            .map(|(id, rect)| (id, self.inner(rect)))
            .collect();
        let first = Style::new()
            .fg(t.on_accent)
            .bg(t.warning)
            .add_modifier(Modifier::BOLD);
        let width = jump.query.chars().count() as u16;
        for (i, target) in jump.targets.iter().enumerate() {
            let Some(inner) = rects.get(&target.pane) else {
                continue;
            };
            let x = inner.x + target.pos.1;
            let y = inner.y + target.row;
            if y >= inner.bottom() || x >= inner.right() {
                continue;
            }
            let room = inner.right() - x;
            let area = Rect::new(x, y, width.min(room), 1);
            frame.buffer_mut().set_style(area, matched);
            if let Some(c) = target.label {
                let style = if i == 0 { first } else { label };
                frame.buffer_mut().set_string(x, y, c.to_string(), style);
            }
        }
    }

    /// Moves the copy cursor by words, as vim's `W`, `B` and `E` do: a word
    /// is anything between blanks, so a path or URL is one.
    fn copy_word(&mut self, motion: Word) {
        let Some(copy) = self.copy else { return };
        let Some(inner) = self.inner_of(copy.pane) else {
            return;
        };
        let Some(pane) = self.panes.get(&copy.pane) else {
            return;
        };
        let last = pane.history_len() + usize::from(inner.height).saturating_sub(1);
        // A stretch of rows around the cursor is enough to find the word.
        let first = match motion {
            Word::Back => copy.pos.0.saturating_sub(WORD_ROWS - 1),
            _ => copy.pos.0,
        };
        let count = (last + 1).saturating_sub(first).min(WORD_ROWS);
        let rows = pane.rows_from(first, count);
        let at = (copy.pos.0 - first, usize::from(copy.pos.1));
        let Some((row, col)) = word_motion(&rows, at, motion) else {
            return;
        };
        let copy = CopyCursor {
            pane: copy.pane,
            pos: (first + row, col as u16),
        };
        self.copy = Some(copy);
        self.copy_show(copy);
    }

    /// Moves the copy cursor to the next match of the last search, in its
    /// direction or, with `reverse`, the other way. Wraps around.
    fn search_next(&mut self, reverse: bool) {
        let (Some(copy), Some((query, forward))) = (self.copy, self.search.clone()) else {
            return;
        };
        let Some(pane) = self.panes.get(&copy.pane) else {
            return;
        };
        let rows = pane.rows_text();
        match find_in_rows(&rows, copy.pos, &query, forward != reverse) {
            Some(pos) => {
                let copy = CopyCursor {
                    pane: copy.pane,
                    pos,
                };
                self.copy = Some(copy);
                self.copy_show(copy);
            }
            None => self.flash = Some(format!("{query:?} not found")),
        }
    }

    /// Scrolls pane so that the copy cursor is in view.
    fn copy_show(&mut self, copy: CopyCursor) {
        let Some(inner) = self.inner_of(copy.pane) else {
            return;
        };
        let view = self.to_view(copy.pane, copy.pos.0);
        let Some(pane) = self.panes.get_mut(&copy.pane) else {
            return;
        };
        if view < 0 {
            pane.scroll(-view as isize);
        } else if view >= i64::from(inner.height) {
            pane.scroll(-((view - i64::from(inner.height) + 1) as isize));
        }
        if let Some(sel) = &mut self.selection {
            sel.head = copy.pos;
        }
    }

    /// Copy mode: vim-like keys move a cursor through the pane and its
    /// history, `v` starts a selection, `y` copies it.
    fn copy_key(&mut self, key: KeyEvent) {
        let Some(copy) = self.copy else {
            self.mode = Mode::Normal;
            return;
        };
        let half = self
            .inner_of(copy.pane)
            .map_or(1, |r| (r.height / 2).max(1) as isize);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.leave_copy(),
            KeyCode::Char('u') if ctrl => self.copy_scroll(half),
            KeyCode::Char('d') if ctrl => self.copy_scroll(-half),
            KeyCode::Char('b') if ctrl => self.copy_scroll(2 * half),
            KeyCode::Char('f') if ctrl => self.copy_scroll(-2 * half),
            KeyCode::PageUp => self.copy_scroll(2 * half),
            KeyCode::PageDown => self.copy_scroll(-2 * half),
            KeyCode::Char('k') | KeyCode::Up => self.copy_move(-1, 0),
            KeyCode::Char('j') | KeyCode::Down => self.copy_move(1, 0),
            KeyCode::Char('h') | KeyCode::Left => self.copy_move(0, -1),
            KeyCode::Char('l') | KeyCode::Right => self.copy_move(0, 1),
            KeyCode::Char('0') | KeyCode::Home => self.copy_move(0, -10_000),
            KeyCode::Char('$') | KeyCode::End => self.copy_move(0, 10_000),
            KeyCode::Char('g') => self.copy_move(-(isize::MAX / 2), 0),
            KeyCode::Char('G') => self.copy_move(isize::MAX / 2, 0),
            KeyCode::Char('/' | '?') => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::Search {
                        forward: key.code == KeyCode::Char('/'),
                    },
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
            }
            KeyCode::Char('n') => self.search_next(false),
            KeyCode::Char('N') => self.search_next(true),
            KeyCode::Char('s') => self.start_jump(),
            KeyCode::Char('i') => {
                self.config.which_key.copy_mode = !self.config.which_key.copy_mode;
                if let Err(e) = self.config.save() {
                    self.config_note = Some(format!("not saved: {e:#}"));
                }
            }
            KeyCode::Char('w') => self.copy_word(Word::Next),
            KeyCode::Char('b') if !ctrl => self.copy_word(Word::Back),
            KeyCode::Char('e') => self.copy_word(Word::End),
            // Whole lines: from this one's start, the cursor at its end;
            // j, k or a jump take more.
            KeyCode::Char('V') => {
                let width = self.inner_of(copy.pane).map_or(1, |r| r.width.max(1));
                let line_end = (copy.pos.0, width - 1);
                self.selection = Some(Selection {
                    pane: copy.pane,
                    anchor: (copy.pos.0, 0),
                    head: line_end,
                });
                let copy = CopyCursor {
                    pane: copy.pane,
                    pos: line_end,
                };
                self.copy = Some(copy);
            }
            KeyCode::Char('v' | ' ') => {
                self.selection = match self.selection {
                    Some(_) => None,
                    None => Some(Selection {
                        pane: copy.pane,
                        anchor: copy.pos,
                        head: copy.pos,
                    }),
                };
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                self.copy_selection();
                self.selection = None;
                self.leave_copy();
            }
            _ => {}
        }
    }

    /// Mouse: click focuses, dragging a floating pane's title bar moves it
    /// and its bottom right corner resizes it, dragging over text selects and
    /// copies it, the wheel scrolls back. Programs that asked for the mouse
    /// get the events instead, unless Shift is held.
    fn mouse(&mut self, event: MouseEvent) -> Result<()> {
        if let Mode::Context(_) = self.mode {
            return self.context_mouse(event);
        }
        if !matches!(self.mode, Mode::Normal | Mode::Repeat(..) | Mode::Copy) {
            return Ok(());
        }
        let pos = Position::new(event.column, event.row);
        // A popup takes the mouse inside it; a click outside hides it.
        if let Some(popup) = self.shown_popup() {
            let inner = pane_inner(self.popup_rect());
            if inner.contains(pos) {
                self.forward_mouse(popup, event, inner)?;
            } else if matches!(event.kind, MouseEventKind::Down(_)) {
                // A popup's row in the sidebar switches to it, or hides it.
                let row = self
                    .sidebar
                    .filter(|area| area.contains(pos))
                    .and_then(|area| {
                        sidebar::target_at(&self.sidebar_data(), area, pos, self.sidebar_scroll)
                    });
                match row {
                    Some(sidebar::Target::Popup(i)) => self.toggle_popup_at(i),
                    _ => self.popup_shown = false,
                }
            }
            return Ok(());
        }
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.selection = None;
                self.flash = None;
                // 0 is the + after the tabs.
                if let Some(n) = self.tab_at(pos) {
                    if n == 0 {
                        self.run_command(Command::NewWorkspace)?;
                    } else {
                        self.switch_workspace(n);
                    }
                    return Ok(());
                }
                if let Some(area) = self.sidebar
                    && let Some(button) = sidebar_buttons(area)
                        .into_iter()
                        .find(|b| b.area.contains(pos))
                {
                    return self.run_command(button.command);
                }
                if let Some(area) = self.sidebar.filter(|area| area.contains(pos)) {
                    let data = self.sidebar_data();
                    match sidebar::target_at(&data, area, pos, self.sidebar_scroll) {
                        Some(sidebar::Target::Workspace(n)) => self.switch_workspace(n),
                        Some(sidebar::Target::Session(i)) => self.go_to_row(i),
                        Some(sidebar::Target::Popup(i)) => self.toggle_popup_at(i),
                        Some(sidebar::Target::OtherAgent(i)) => self.go_to_other_agent(i),
                        Some(sidebar::Target::Pane(id)) => self.reveal(id),
                        Some(sidebar::Target::Change(i)) => self.open_change(i, false),
                        Some(sidebar::Target::File(i)) => {
                            self.open_file(i);
                        }
                        None => {}
                    }
                    return Ok(());
                }
                let Some((id, rect)) = self.pane_at(pos) else {
                    return Ok(());
                };
                if !self.focus_mode
                    && let Some(button) = pane_buttons(rect, self.ws.is_floating(id))
                        .into_iter()
                        .find(|b| b.area.contains(pos))
                {
                    self.ws.focus(id);
                    return self.run_command(button.command);
                }
                // A border where two tiled panes meet moves when dragged.
                if !self.ws.is_floating(id)
                    && self.ws.zoomed.is_none()
                    && !self.focus_mode
                    && let Some(path) = self.ws.layout.divider_at(pos, self.body)
                {
                    self.divider = path;
                    self.drag = Some(Drag::Divider);
                    return Ok(());
                }
                if self.copy.is_some_and(|c| c.pane != id) {
                    self.leave_copy();
                }
                self.ws.focus(id);
                if self.ws.is_floating(id) && !self.focus_mode {
                    if pos.y == rect.y {
                        self.drag = Some(Drag::Move {
                            id,
                            dx: pos.x - rect.x,
                        });
                        return Ok(());
                    }
                    if pos.x == rect.right() - 1 && pos.y == rect.bottom() - 1 {
                        self.drag = Some(Drag::Resize { id });
                        return Ok(());
                    }
                }
                let inner = self.inner(rect);
                // Ctrl+click opens a link, before the program sees the click.
                if event.modifiers.contains(KeyModifiers::CONTROL) && inner.contains(pos) {
                    let at = self.to_abs(id, pos.y - inner.y, pos.x - inner.x);
                    if let Some(url) = self.panes.get(&id).and_then(|pane| pane.link_at(at)) {
                        self.open_link(url);
                        return Ok(());
                    }
                }
                if !inner.contains(pos) || self.forward_mouse(id, event, inner)? {
                    return Ok(());
                }
                let at = self.to_abs(id, pos.y - inner.y, pos.x - inner.x);
                let double = self
                    .last_click
                    .is_some_and(|(when, at)| at == pos && when.elapsed() < DOUBLE_CLICK);
                self.last_click = Some((Instant::now(), pos));
                if double {
                    self.select_word(id, at);
                    return Ok(());
                }
                self.selection = Some(Selection {
                    pane: id,
                    anchor: at,
                    head: at,
                });
                self.drag = Some(Drag::Select);
            }
            MouseEventKind::Drag(MouseButton::Left) => match self.drag {
                Some(Drag::Move { id, dx }) => {
                    if let Some((_, rect)) =
                        self.ws.rects(self.body).into_iter().find(|(p, _)| *p == id)
                    {
                        let moved = Rect {
                            x: pos.x.saturating_sub(dx),
                            y: pos.y,
                            ..rect
                        };
                        self.ws.set_float_rect(id, moved, self.body);
                    }
                }
                Some(Drag::Resize { id }) => {
                    if let Some((_, rect)) =
                        self.ws.rects(self.body).into_iter().find(|(p, _)| *p == id)
                    {
                        let resized = Rect {
                            width: (pos.x + 1).saturating_sub(rect.x),
                            height: (pos.y + 1).saturating_sub(rect.y),
                            ..rect
                        };
                        self.ws.set_float_rect(id, resized, self.body);
                    }
                }
                Some(Drag::Divider) => {
                    let path = self.divider.clone();
                    self.ws.layout.move_divider(&path, pos, self.body);
                }
                Some(Drag::Select) => {
                    let Some(sel) = self.selection else {
                        return Ok(());
                    };
                    let Some(inner) = self.inner_of(sel.pane) else {
                        return Ok(());
                    };
                    // Dragging past the top or bottom edge scrolls.
                    if let Some(pane) = self.panes.get_mut(&sel.pane) {
                        if pos.y < inner.y {
                            pane.scroll(1);
                        } else if pos.y >= inner.bottom() {
                            pane.scroll(-1);
                        }
                    }
                    let row = pos.y.clamp(inner.y, inner.bottom() - 1) - inner.y;
                    let col = pos.x.clamp(inner.x, inner.right() - 1) - inner.x;
                    let head = self.to_abs(sel.pane, row, col);
                    if let Some(sel) = &mut self.selection {
                        sel.head = head;
                    }
                }
                None => self.forward_to_focused(event)?,
            },
            MouseEventKind::Up(MouseButton::Left) => match self.drag.take() {
                Some(Drag::Select) => {
                    if self.selection.is_some_and(|s| s.anchor != s.head) {
                        self.copy_selection();
                    } else {
                        self.selection = None;
                    }
                }
                Some(_) => {}
                None => self.forward_to_focused(event)?,
            },
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                if let Some(area) = self.sidebar.filter(|area| area.contains(pos)) {
                    let max = sidebar::max_scroll(&self.sidebar_data(), area.height - 2);
                    self.sidebar_scroll = if event.kind == MouseEventKind::ScrollUp {
                        self.sidebar_scroll.saturating_sub(3)
                    } else {
                        (self.sidebar_scroll + 3).min(max)
                    };
                    return Ok(());
                }
                let Some((id, rect)) = self.pane_at(pos) else {
                    return Ok(());
                };
                let inner = self.inner(rect);
                if self.forward_mouse(id, event, inner)? {
                    return Ok(());
                }
                let up = event.kind == MouseEventKind::ScrollUp;
                let Some(pane) = self.panes.get_mut(&id) else {
                    return Ok(());
                };
                let (alternate, app_cursor) = {
                    let parser = pane.screen();
                    (
                        parser.screen().alternate_screen(),
                        parser.screen().application_cursor(),
                    )
                };
                if alternate {
                    // Full screen programs without mouse support, like less,
                    // get arrow keys, as most terminals do.
                    let code = if up { KeyCode::Up } else { KeyCode::Down };
                    if let Some(bytes) =
                        keys::encode(KeyEvent::new(code, KeyModifiers::NONE), app_cursor)
                    {
                        for _ in 0..3 {
                            pane.write(&bytes)?;
                        }
                    }
                } else {
                    pane.scroll(if up { 3 } else { -3 });
                }
            }
            MouseEventKind::Down(MouseButton::Right) => self.open_context(event)?,
            _ => self.forward_to_focused(event)?,
        }
        Ok(())
    }

    /// Selects and copies the word at `at` in pane `id`, for a double click.
    fn select_word(&mut self, id: PaneId, at: (usize, u16)) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let Some(line) = pane.rows_text().into_iter().nth(at.0) else {
            return;
        };
        let Some((start, end)) = word_bounds(&line, usize::from(at.1)) else {
            return;
        };
        self.selection = Some(Selection {
            pane: id,
            anchor: (at.0, start as u16),
            head: (at.0, end as u16),
        });
        self.copy_selection();
    }

    fn forward_to_focused(&mut self, event: MouseEvent) -> Result<()> {
        if let Some(inner) = self.focused_inner() {
            self.forward_mouse(self.ws.focus, event, inner)?;
        }
        Ok(())
    }

    /// Sends `event` to the program in pane `id` if it asked for mouse
    /// events and the pointer is inside the pane. Returns whether it did.
    fn forward_mouse(&mut self, id: PaneId, event: MouseEvent, inner: Rect) -> Result<bool> {
        let pos = Position::new(event.column, event.row);
        if event.modifiers.contains(KeyModifiers::SHIFT) || !inner.contains(pos) {
            return Ok(false);
        }
        let Some(pane) = self.panes.get_mut(&id) else {
            return Ok(false);
        };
        let (mode, encoding) = {
            let parser = pane.screen();
            (
                parser.screen().mouse_protocol_mode(),
                parser.screen().mouse_protocol_encoding(),
            )
        };
        let Some(bytes) = mouse::encode(
            event.kind,
            event.modifiers,
            pos.x - inner.x,
            pos.y - inner.y,
            mode,
            encoding,
        ) else {
            return Ok(mode != crate::term::MouseProtocolMode::None);
        };
        pane.write(&bytes)?;
        Ok(true)
    }

    /// The workspace whose tab is at `pos`, if any.
    fn tab_at(&self, pos: Position) -> Option<u8> {
        let bars = &self.config.bars;
        let (layout, ..) = self.areas(self.screen);
        let side = if layout.top.is_some_and(|r| r.contains(pos)) {
            Placement::Top
        } else if layout.bottom.is_some_and(|r| r.contains(pos)) {
            Placement::Bottom
        } else {
            return None;
        };
        if bars.tabs != side {
            return None;
        }
        let mut x = if bars.control() == side {
            badge_text(self.keeper).chars().count() as u16 + 1
        } else {
            0
        };
        for n in self.workspaces() {
            let Some(ws) = self.workspace_ref(n) else {
                continue;
            };
            let width = tab_label(n, ws).chars().count() as u16;
            if (x..x + width).contains(&pos.x) {
                return Some(n);
            }
            x += width;
        }
        (self.free_workspace().is_some() && (x..x + NEW_TAB.len() as u16).contains(&pos.x))
            .then_some(0)
    }

    /// The first workspace number not in use.
    fn free_workspace(&self) -> Option<u8> {
        (1..=9).find(|n| !self.workspace_exists(*n))
    }

    /// Remembers the previously focused pane whenever focus moves, however
    /// it moved: keys, mouse, sidebar or workspace switch.
    fn track_focus(&mut self) {
        let now = Some(self.ws.focus);
        if now != self.current_focus {
            if self
                .current_focus
                .is_some_and(|id| self.panes.contains_key(&id))
            {
                self.last_focus = self.current_focus;
            }
            self.current_focus = now;
        }
    }

    /// Every pane matching the picker's query: workspace, name, program,
    /// state and directory are searched, words in any order.
    fn picker_entries(&self, query: &str) -> Vec<PickerEntry> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut all: Vec<(u8, PaneId)> = Vec::new();
        for n in self.workspaces() {
            if let Some(ws) = self.workspace_ref(n) {
                all.extend(ws.panes().into_iter().map(|id| (n, id)));
            }
        }
        all.into_iter()
            .filter_map(|(n, id)| {
                let pane = self.panes.get(&id)?;
                let program = pane.program().unwrap_or_default();
                let label = match &pane.name {
                    Some(name) => format!("{name} ({program})"),
                    None => program,
                };
                let dir = pane.cwd().map(|c| tilde(&c)).unwrap_or_default();
                let state = self.shown_state(id);
                let ws_name = self
                    .workspace_ref(n)
                    .and_then(|w| w.name.clone())
                    .unwrap_or_default();
                let haystack = format!(
                    "{n} {ws_name} {id} {label} {} {dir}",
                    state.map(AgentState::name).unwrap_or_default()
                )
                .to_lowercase();
                words
                    .iter()
                    .all(|w| haystack.contains(w))
                    .then_some(PickerEntry {
                        pane: id,
                        workspace: n,
                        label,
                        state,
                        dir,
                    })
            })
            .collect()
    }

    /// The keepers' sessions (#9133), here and on every machine known.
    fn keeper_places(&self, places: &Places) -> Vec<Place> {
        let mut found = Vec::new();
        if self.keeper {
            found.push(Place {
                host: None,
                name: protocol::session_name(),
                ..Default::default()
            });
        }
        let infos =
            places
                .local
                .iter()
                .map(|info| (None, info))
                .chain(places.hosts.iter().flat_map(|(host, sessions)| {
                    sessions
                        .iter()
                        .flatten()
                        .map(move |info| (Some(host.clone()), info))
                }));
        let origin = self.origin.iter().flat_map(|origin| {
            origin
                .infos
                .iter()
                .map(move |info| (Some(origin.host.clone()), info))
        });
        for (host, info) in infos.chain(origin) {
            if info.keeper {
                found.push(Place {
                    host,
                    name: info.name.clone(),
                    ..Default::default()
                });
            }
        }
        found
    }

    /// The switcher's entries: every running session, then a new one.
    /// The session list: this machine's sessions, then those of every
    /// other machine known, and the client's own machine if it is another.
    fn session_items(&self) -> (Vec<Place>, Vec<menu::MenuItem>) {
        let current = protocol::session_name();
        let places = self.places.lock_ok().clone();
        let mut entries: Vec<SessionEntry> = Vec::new();
        let mut here: Vec<String> = places.local.iter().map(|s| s.name.clone()).collect();
        here.push(current.clone());
        // What runs first, then what can come back.
        let asleep = |name: &str| {
            places
                .local
                .iter()
                .any(|s| s.name == name && s.dormant.is_some())
        };
        here.sort_by(|a, b| (asleep(a), a).cmp(&(asleep(b), b)));
        // "stopped 21:57 · 2 windows" for a session that does not run.
        let dormant_of = |infos: &[protocol::SessionInfo], name: &str| {
            let info = infos.iter().find(|s| s.name == name)?;
            let label = info.dormant_label()?;
            Some(format!("{label} · {} windows", info.windows))
        };
        let agents_of = |infos: &[protocol::SessionInfo], name: &str| {
            infos
                .iter()
                .find(|s| s.name == name)
                .map(|s| s.agents.clone())
                .unwrap_or_default()
        };
        let quiet_of = |infos: &[protocol::SessionInfo], name: &str| {
            infos
                .iter()
                .find(|s| s.name == name)
                .and_then(protocol::SessionInfo::quiet_for)
        };
        // Who had it started, as the address stands (#9087).
        let by_of = |infos: &[protocol::SessionInfo], name: &str| {
            infos
                .iter()
                .find(|s| s.name == name)
                .map(|s| s.by.clone())
                .filter(|by| !by.is_empty())
        };
        let mut own = BTreeMap::new();
        for &id in self.panes.keys() {
            if let Some(state) = self.shown_state(id) {
                *own.entry(state.name().to_owned()).or_insert(0) += 1;
            }
        }
        let own_quiet = self.quiet_for();
        // This machine's sessions carry its name if the user is not at it.
        let here_label = self.machine_label(None);
        for name in here {
            let hint = match (&here_label, name == current) {
                (Some(machine), true) => format!("this session · {machine}"),
                (None, true) => "this session".to_owned(),
                (Some(machine), false) => machine.clone(),
                (None, false) => String::new(),
            };
            let agents = if name == current {
                own.clone()
            } else {
                agents_of(&places.local, &name)
            };
            let dormant = dormant_of(&places.local, &name);
            let quiet = if name == current {
                own_quiet
            } else {
                quiet_of(&places.local, &name)
            };
            // This server knows its own mark; the poll leaves it out.
            let by = if name == current {
                self.by.clone()
            } else {
                by_of(&places.local, &name)
            };
            entries.push((
                Place {
                    host: None,
                    name,
                    ..Default::default()
                },
                hint,
                agents,
                dormant,
                quiet,
                by,
            ));
        }
        // The machine the active client sits at, to go back to.
        if let Some(origin) = self.origin.clone() {
            for name in origin.sessions {
                let place = Place {
                    host: Some(origin.host.clone()),
                    name,
                    ..Default::default()
                };
                let agents = agents_of(&origin.infos, &place.name);
                let dormant = dormant_of(&origin.infos, &place.name);
                let quiet = quiet_of(&origin.infos, &place.name);
                let by = by_of(&origin.infos, &place.name);
                entries.push((
                    place,
                    format!("⌂ {}", origin.host),
                    agents,
                    dormant,
                    quiet,
                    by,
                ));
            }
        }
        for (host, sessions) in &self.known_hosts() {
            for session in sessions.iter().flatten().filter(|s| !s.is_stand_in()) {
                let place = Place {
                    host: Some(host.clone()),
                    name: session.name.clone(),
                    ..Default::default()
                };
                let dormant = dormant_of(std::slice::from_ref(session), &session.name);
                let hint = format!("⇄ {host}");
                entries.push((
                    place,
                    hint,
                    session.agents.clone(),
                    dormant,
                    session.quiet_for(),
                    Some(session.by.clone()).filter(|by| !by.is_empty()),
                ));
            }
        }
        // Machines that run nothing, do not answer or were not reached yet:
        // one entry each to start a session there, with why, never hidden
        // as old. A machine with only closed sessions vanished otherwise.
        let mut empty = Vec::new();
        for (host, why) in self.empty_hosts() {
            let place = Place {
                host: Some(host.clone()),
                name: protocol::DEFAULT_SESSION.to_owned(),
                ..Default::default()
            };
            empty.push(place.clone());
            if !entries.iter().any(|(p, ..)| *p == place) {
                let hint = format!("⇄ {host} · {why}");
                entries.push((place, hint, BTreeMap::new(), None, None, None));
            }
        }
        let old: Vec<Place> = entries
            .iter()
            .filter(|(place, _, _, dormant, ..)| {
                let current = place.host.is_none() && place.name == current;
                is_old_session(current, empty.contains(place), dormant.is_some())
            })
            .map(|(place, ..)| place.clone())
            .collect();
        let hidden =
            if self.hide_old && !(self.show_archive && matches!(self.mode, Mode::Sessions(_))) {
                old.len()
            } else {
                0
            };
        if self.hide_old {
            entries.retain(|(place, ..)| !old.contains(place));
        }
        // The archive of this machine: the active hive's first, then the
        // other hives', then those ended outside a hive (#506). One entry
        // per name, the one `persist::revive` would bring back.
        // The archive of every machine of the hives: this one's, and the
        // others' as last fetched, so a machine that is off shows too (#506).
        // The active hive first, then the other hives, then sessions ended
        // outside a hive; this machine first in each.
        let replicas = persist::replicas();
        let mut archived: Vec<(Option<String>, persist::Archived)> = persist::archived()
            .into_iter()
            .map(|a| (None, a))
            .chain(replicas.into_iter().flat_map(|r| {
                r.sessions
                    .into_iter()
                    .map(move |a| (Some(r.host.clone()), a))
            }))
            .collect();
        let archived_count = archived.len();
        let active = persist::active_hive();
        archived.sort_by_key(|(host, a)| {
            (
                a.hive != active,
                a.hive.is_none(),
                a.hive.clone(),
                host.is_some(),
                host.clone(),
            )
        });
        // Keyed by machine, name and, here, the entry's id: one of this
        // machine's name can be there several times (#10630). The other
        // machines' go by name, as their `imkr revive NAME` does.
        type ArchiveKey = (Option<String>, String, Option<String>);
        let mut archive_of: BTreeMap<ArchiveKey, String> = BTreeMap::new();
        // The archive is a view of its own, only in the session list.
        let archive_view = self.show_archive && matches!(self.mode, Mode::Sessions(_));
        if archive_view {
            entries.clear();
            let runs = |host: &Option<String>, name: &str| match host {
                None => places.local.iter().any(|s| s.name == name),
                Some(host) => places.hosts.iter().any(|(h, sessions)| {
                    h == host
                        && sessions
                            .as_ref()
                            .is_ok_and(|s| s.iter().any(|s| s.name == name && s.dormant.is_none()))
                }),
            };
            let here = protocol::machine_name();
            for (host, entry) in archived {
                let id = host.is_none().then(|| entry.id());
                let key = (host.clone(), entry.name.clone(), id.clone());
                // Here one of a running session's name is still a session
                // of its own; it comes back under another name.
                if archive_of.contains_key(&key) || (host.is_some() && runs(&host, &entry.name)) {
                    continue;
                }
                let day = protocol::chrono_like(entry.saved_at).unwrap_or_default();
                let hive = entry.hive.as_deref().unwrap_or("no hive");
                let machine = host.clone().unwrap_or_else(|| here.clone());
                archive_of.insert(key, format!("▣ {hive} · {machine}"));
                entries.push((
                    Place {
                        host,
                        name: entry.name,
                        archive: id,
                    },
                    String::new(),
                    BTreeMap::new(),
                    Some(format!("archived {day}").trim_end().to_owned()),
                    None,
                    None,
                ));
            }
        }
        // Every session that was started for another goes right under it,
        // as long as both are the same machine's: the groups below are
        // per machine and have to stay in one piece (#9087).
        // What does not run orchestrates nobody and sits under nobody: the
        // marker in the key makes a dormant session unmatchable, and the
        // sort below moves it into the group of its own either way.
        // Keepers first on their machine (#9133); the machines keep their
        // order, so each group stays in one piece.
        let keepers = self.keeper_places(&places);
        let mut machines: Vec<Option<String>> = Vec::new();
        for (place, ..) in &entries {
            if !machines.contains(&place.host) {
                machines.push(place.host.clone());
            }
        }
        entries.sort_by_key(|(place, _, _, dormant, ..)| {
            (
                machines.iter().position(|m| *m == place.host),
                dormant.is_some(),
                !keepers.contains(place),
            )
        });
        let bosses = self.boss_map(entries.iter().filter_map(|(.., by)| by.as_deref()));
        let entries: Vec<(SessionEntry, usize)> = tree_order(
            entries,
            |(place, _, _, dormant, ..)| {
                let asleep = if dormant.is_some() { "◌" } else { "" };
                (place.host.clone(), format!("{asleep}{}", place.name))
            },
            |(place, _, _, dormant, _, by)| {
                dormant.is_none().then_some(())?;
                let by = by.as_deref()?;
                // Its pane is gone: on its own, see `session_rows`.
                matches!(bosses.get(by), Some(Boss::Running(_))).then_some(())?;
                let found = self.by_place(by, place.host.as_deref())?;
                Some((found.host, found.name))
            },
        );
        // A worker from another machine is listed in its orchestrator's
        // group and names its own machine after its name (#9621).
        let groups = root_hosts(&entries, |(place, ..)| place.host.clone());
        let (places, items): (Vec<Place>, Vec<menu::MenuItem>) = entries
            .into_iter()
            .zip(groups.iter())
            .enumerate()
            .map(
                |(i, (((place, hint, agents, dormant, quiet, by), depth), group))| {
                    if let Some(dormant) = dormant {
                        let hint = if hint.is_empty() {
                            format!("{dormant} · Enter brings it back")
                        } else {
                            format!("{dormant} · {hint}")
                        };
                        // Who it was started for, also while it is asleep.
                        let hint = match by {
                            Some(by) => format!("{hint} · by {by}"),
                            None => hint,
                        };
                        let item = menu::MenuItem {
                            key: list_key_char(i),
                            title: format!("◌ {}{}", "  ".repeat(depth), place.name),
                            hint,
                            danger: false,
                            apart: false,
                            color: Some(theme::current().muted),
                            group: None,
                            marks: Vec::new(),
                        };
                        return (place, item);
                    }
                    // What its agents do, as the sidebar marks them: a dot per
                    // agent in its state's colour.
                    let info = protocol::SessionInfo {
                        agents,
                        ..Default::default()
                    };
                    let urgent = info.urgent().map(|(state, _)| state);
                    let dots = if place.host.is_none() && place.name == protocol::session_name() {
                        self.own_dots()
                    } else {
                        self.session_info(&place)
                            .map_or_else(|| info.dots(), |found| found.dots())
                    };
                    let marks: Vec<(ratatui::style::Color, String)> = sidebar::agent_dots(&dots)
                        .into_iter()
                        .filter_map(|(style, dot)| Some((style.fg?, dot)))
                        .collect();
                    // How long its agents have been quiet: "2h ago".
                    let mut counts = String::new();
                    if let Some(quiet) = quiet.filter(|&q| q >= 60) {
                        let ago = sidebar::age(Duration::from_secs(quiet));
                        counts = format!("{ago} ago");
                    }
                    let hint = match (counts.is_empty(), hint.is_empty()) {
                        (true, _) => hint,
                        (false, true) => counts,
                        (false, false) => format!("{counts} · {hint}"),
                    };
                    // Under its orchestrator the arrow says it; a session
                    // whose orchestrator sits elsewhere or is gone says so.
                    let by = by.filter(|_| depth == 0).map(|by| {
                        let boss = bosses.get(&by).cloned().unwrap_or(Boss::Unknown);
                        Self::by_label(&by, &boss)
                    });
                    let hint = match (by, hint.is_empty()) {
                        (None, _) => hint,
                        (Some(by), true) => by,
                        (Some(by), false) => format!("{hint} · {by}"),
                    };
                    let under = "  ".repeat(depth);
                    let arrow = if depth > 0 { "↳ " } else { "" };
                    let elsewhere = if place.host == *group {
                        String::new()
                    } else {
                        format!(" · {}", self.machine_word(place.host.as_deref()))
                    };
                    let keeper = keepers.contains(&place);
                    let arrow = if keeper {
                        format!("{arrow}{} ", crate::keeper::MARK)
                    } else {
                        arrow.to_owned()
                    };
                    // A machine that runs nothing has no session to name: the
                    // entry is the way to start one there, not a "default"
                    // that looks as if it had been made already (#1362).
                    let shown = if empty.contains(&place) {
                        NEW_SESSION_ENTRY.to_owned()
                    } else {
                        place.name.clone()
                    };
                    let item = menu::MenuItem {
                        key: if i < 9 {
                            char::from_digit(i as u32 + 1, 10).unwrap_or(' ')
                        } else {
                            ' '
                        },
                        title: match urgent {
                            Some(state) => {
                                format!("{} {under}{arrow}{shown}{elsewhere}", state.symbol())
                            }
                            None => format!("  {under}{arrow}{shown}{elsewhere}"),
                        },
                        hint,
                        danger: false,
                        apart: false,
                        color: urgent
                            .and_then(|state| sidebar::state_style(state).fg)
                            .or_else(|| keeper.then(|| theme::current().accent)),
                        group: None,
                        marks,
                    };
                    (place, item)
                },
            )
            .unzip();
        // Grouped by machine under its name, which leaves the hints; what
        // does not run is a group of its own at the end.
        let mut grouped: Vec<(Place, menu::MenuItem)> = places
            .into_iter()
            .zip(items)
            .zip(groups)
            .map(|((place, mut item), group)| {
                let asleep = item.title.starts_with('◌');
                let machine = self.machine_label(group.as_deref());
                let archive = archive_view
                    .then(|| {
                        archive_of
                            .get(&(
                                place.host.clone(),
                                place.name.clone(),
                                place.archive.clone(),
                            ))
                            .cloned()
                    })
                    .flatten();
                if let Some(group) = archive {
                    item.group = Some(group);
                } else if asleep {
                    item.group = Some("◌ not running".into());
                } else if let Some(machine) = machine {
                    // Its own machine as well: a worker from another one
                    // names it in the title already (#9621).
                    let own = self.machine_label(place.host.as_deref());
                    for label in std::iter::once(&machine).chain(own.as_ref()) {
                        item.hint = item
                            .hint
                            .replace(&format!(" · {label}"), "")
                            .replace(label.as_str(), "")
                            .trim_start_matches(" · ")
                            .to_owned();
                    }
                    item.group = Some(machine);
                }
                (place, item)
            })
            .collect();
        // Running, then not running, then the archive, which keeps its order.
        grouped.sort_by_key(|(_, item)| {
            let archived = item.group.as_deref().is_some_and(|g| g.starts_with('▣'));
            (item.title.starts_with('◌'), archived)
        });
        let (places, mut items): (Vec<Place>, Vec<menu::MenuItem>) = grouped
            .into_iter()
            .enumerate()
            .map(|(i, (place, mut item))| {
                item.key = list_key_char(i);
                (place, item)
            })
            .unzip();
        if hidden > 0 {
            items.push(menu::MenuItem {
                key: 'o',
                title: format!("{hidden} old hidden"),
                hint: "not running, Enter on one brings it back".into(),
                danger: false,
                apart: true,
                color: Some(theme::current().muted),
                group: None,
                marks: Vec::new(),
            });
        }
        if archive_view {
            if places.is_empty() {
                items.push(menu::MenuItem {
                    key: ' ',
                    title: "the archive is empty".into(),
                    hint: "sessions come here once more than ten have ended".into(),
                    danger: false,
                    apart: true,
                    color: Some(theme::current().muted),
                    group: None,
                    marks: Vec::new(),
                });
            }
            items.push(menu::MenuItem {
                key: 'a',
                title: "back to the sessions".into(),
                hint: String::new(),
                danger: false,
                apart: true,
                color: Some(theme::current().muted),
                group: None,
                marks: Vec::new(),
            });
            return (places, items);
        }
        items.push(menu::MenuItem {
            key: 'a',
            title: format!("archive ({archived_count})"),
            hint: "ended before the ten in `last`, by hive".into(),
            danger: false,
            apart: true,
            color: Some(theme::current().muted),
            group: None,
            marks: Vec::new(),
        });
        items.push(menu::MenuItem {
            key: 'n',
            title: "new session…".into(),
            hint: "`imkr -s NAME` does the same".into(),
            danger: false,
            apart: true,
            color: None,
            group: None,
            marks: Vec::new(),
        });
        (places, items)
    }

    /// Where the user sits, as their client says: the active client's, if
    /// it tells everything, else that of a client that does. A client from
    /// before tells only session names and would make the sidebar poorer.
    fn newest_origin(&self) -> Option<protocol::Origin> {
        let full = |o: &protocol::Origin| o.via.is_some();
        let active = self.active_caps().and_then(|caps| caps.origin);
        if active.as_ref().is_some_and(full) {
            return active;
        }
        self.clients
            .iter()
            .filter_map(|c| c.caps.origin.clone())
            .find(full)
            .or(active)
    }

    /// What the client whose input is handled now can do.
    fn active_caps(&self) -> Option<Caps> {
        let client = match self.active {
            Some(id) => self.clients.iter().find(|c| c.id == id),
            None => None,
        };
        client.or(self.clients.first()).map(|c| c.caps.clone())
    }

    /// Asks where a new session goes when other machines are known, else
    /// straight for its name.
    fn new_session(&mut self) {
        self.hosting = false;
        let (machines, _) = self.machine_choices();
        if machines.len() > 1 {
            self.mode = Mode::NewSessionWhere(0);
        } else {
            self.ask_session_name(None);
        }
    }

    fn ask_session_name(&mut self, host: Option<String>) {
        self.prompt = Some(Prompt {
            purpose: PromptFor::NewSession(host),
            text: String::new(),
        });
        self.mode = Mode::Prompt;
    }

    /// The machines a session can be started on: this one, the one the
    /// user sits at if that is another, and every other one that answers.
    fn machine_choices(&self) -> (Vec<Option<String>>, Vec<menu::MenuItem>) {
        let mut machines: Vec<Option<String>> = vec![None];
        if let Some(origin) = &self.origin {
            machines.push(Some(origin.host.clone()));
        }
        // Every machine of the user's, also one that does not answer or
        // was not reached yet: listed with why, not left out.
        let reasons = self.empty_hosts();
        for host in self
            .known_hosts()
            .into_iter()
            .map(|(h, _)| h)
            .chain(self.places.lock_ok().unreached.clone())
        {
            if !machines.contains(&Some(host.clone())) {
                machines.push(Some(host));
            }
        }
        // Machines of the tailnet not known yet, as suggestions after them.
        let known: Vec<String> = self.known_hosts().into_iter().map(|(h, _)| h).collect();
        let here = protocol::machine_name().to_lowercase();
        let suggested: Vec<String> = self
            .places
            .lock()
            .unwrap()
            .tailnet
            .iter()
            .filter(|peer| **peer != here && !known.contains(peer))
            .filter(|peer| !machines.contains(&Some((*peer).clone())))
            .cloned()
            .collect();
        let first_suggested = machines.len();
        machines.extend(suggested.into_iter().map(Some));
        // No NetBird peers: that network is shared with other people's
        // machines, and nobody installing imkr may see them all (#9648).
        let items = machines
            .iter()
            .enumerate()
            .map(|(i, host)| {
                let label = self
                    .machine_label(host.as_deref())
                    .unwrap_or_else(|| format!("⌂ {}", protocol::machine_name()));
                menu::MenuItem {
                    key: char::from_digit((i as u32 + 1) % 10, 10).unwrap_or(' '),
                    title: label,
                    hint: if host.is_none() {
                        "this machine".into()
                    } else if let Some((_, why)) =
                        reasons.iter().find(|(h, _)| host.as_ref() == Some(h))
                    {
                        why.clone()
                    } else if i >= first_suggested {
                        "in your tailnet, not used with imkr yet".into()
                    } else {
                        String::new()
                    },
                    danger: false,
                    apart: false,
                    color: None,
                    group: if i >= first_suggested {
                        Some("Tailscale".to_owned())
                    } else {
                        None
                    },
                    marks: Vec::new(),
                }
            })
            .collect();
        (machines, items)
    }

    /// A new window in the chosen session: here right away, elsewhere after
    /// switching there, which the client asks for with `#new`.
    fn new_window_where_key(&mut self, key: KeyEvent, selected: usize) -> Result<()> {
        let (places, _) = self.session_items();
        let count = places.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return Ok(());
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::NewWindowWhere((selected + count - 1) % count);
                return Ok(());
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::NewWindowWhere((selected + 1) % count);
                return Ok(());
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c @ '1'..='9') => c as usize - '1' as usize,
            _ => return Ok(()),
        };
        self.mode = Mode::Normal;
        let Some(place) = places.get(pick) else {
            return Ok(());
        };
        if place.host.is_none() && place.name == protocol::session_name() {
            return self.run_command(Command::NewWorkspace);
        }
        if !self.active_caps().is_some_and(|caps| caps.windows) {
            self.flash = Some("this terminal's imkr is too old for that, it updates itself".into());
            return Ok(());
        }
        if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
            return Ok(());
        }
        self.switch_session(format!("{}#new", place.target()));
        Ok(())
    }

    /// The templates a new session can start from: this machine's, then
    /// those of the user's own machine it does not have. "empty" first.
    fn templates(&self) -> Vec<crate::template::Template> {
        let mut all = crate::template::load().0;
        if let Some(origin) = &self.origin {
            for template in &origin.templates {
                if !all.iter().any(|t| t.name == template.name) {
                    all.push(template.clone());
                }
            }
        }
        all
    }

    fn template_choices(&self) -> (Vec<NewStart>, Vec<menu::MenuItem>) {
        let mut templates = vec![NewStart::Shell];
        templates.extend(self.templates().into_iter().map(NewStart::Template));
        // Last: Enter on "empty" stays what starts without a choice.
        if self.offer_keeper {
            templates.push(NewStart::Keeper);
        }
        let items = templates
            .iter()
            .enumerate()
            .map(|(i, start)| menu::MenuItem {
                key: char::from_digit((i as u32 + 1) % 10, 10).unwrap_or(' '),
                title: match start {
                    NewStart::Shell => "empty".into(),
                    NewStart::Template(t) => t.title().to_owned(),
                    NewStart::Keeper => format!("{} keeper", crate::keeper::MARK),
                },
                hint: match start {
                    NewStart::Shell => "one shell".into(),
                    NewStart::Template(t) => t.summary(),
                    NewStart::Keeper => "an agent that steers bees, with the keeper skill".into(),
                },
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            })
            .collect();
        (templates, items)
    }

    /// Asks for the template of the new session `place` when there are
    /// any, else goes there right away.
    fn choose_template(&mut self, mut place: Place) {
        // A name is a label (#10630): a new session never opens another one
        // that had the name. One running under it gives the new one a
        // number; one that does not run is asked about.
        if self.session_runs(&place) {
            let free = self.free_session_name(&place);
            self.flash = Some(format!(
                "{} runs already: the new session is {free}",
                place.name
            ));
            place.name = free;
        } else if self.name_used(&place) {
            self.reuse = Some(place);
            self.mode = Mode::Confirm(Action::ReuseName);
            return;
        }
        self.choose_template_for(place);
    }

    /// Whether session `place` runs, not only is known: stopped, closed and
    /// archived ones do not hold their name (#10630).
    fn session_runs(&self, place: &Place) -> bool {
        let runs = |infos: &[protocol::SessionInfo]| {
            infos
                .iter()
                .any(|s| s.name == place.name && s.dormant.is_none())
        };
        let places = self.places.lock_ok();
        match &place.host {
            None => place.name == protocol::session_name() || runs(&places.local),
            Some(host) => places
                .hosts
                .iter()
                .any(|(h, sessions)| h == host && sessions.as_ref().is_ok_and(|s| runs(s))),
        }
    }

    /// Whether a session that does not run has the name of `place`:
    /// stopped, closed, or here also in the archive.
    fn name_used(&self, place: &Place) -> bool {
        self.dormant_of(place).is_some()
            || (place.host.is_none() && persist::archived().iter().any(|a| a.name == place.name))
    }

    /// `place`'s name, or with `-2`, `-3` … the first no session there has,
    /// running or not; the archive does not count.
    fn free_session_name(&self, place: &Place) -> String {
        crate::keeper::free_name(&place.name, |name| {
            let other = Place {
                host: place.host.clone(),
                name: name.to_owned(),
                ..Default::default()
            };
            self.session_exists(&other) || self.session_runs(&other)
        })
    }

    /// `Action::ReuseName` answered: `fresh` starts a new session under the
    /// name, the old one going into the archive here; on another machine,
    /// whose imkr may not know an archive by id, under a free name instead.
    /// Not `fresh` brings the old one back, as picking it in the list does.
    fn reuse_name(&mut self, fresh: bool) {
        let Some(mut place) = self.reuse.take() else {
            return;
        };
        if !fresh {
            self.go_to(&place);
            return;
        }
        match place.host {
            None => match persist::set_aside(&place.name) {
                Ok(moved) => {
                    if !moved.is_empty() {
                        self.flash = Some(format!(
                            "the old {} is in the archive (Ctrl+B S, a), this one starts anew",
                            place.name
                        ));
                    }
                }
                Err(e) => {
                    self.flash = Some(format!("{} cannot be set aside: {e:#}", place.name));
                    return;
                }
            },
            Some(_) => {
                let free = self.free_session_name(&place);
                self.flash = Some(format!(
                    "{} stays as it was there: the new session is {free}",
                    place.name
                ));
                place.name = free;
            }
        }
        self.choose_template_for(place);
    }

    /// The templates for new session `place`, or straight to its directory.
    fn choose_template_for(&mut self, place: Place) {
        // Offered where its skill is, that is where someone uses keepers;
        // looked up once here, the list is drawn every frame.
        self.offer_keeper = crate::keeper::has_skill_here(&self.config.default_agent);
        if self.templates().is_empty() && !self.offer_keeper {
            self.ask_session_dir(place, NewStart::Shell);
            return;
        }
        self.new_session = Some(place);
        self.mode = Mode::NewSessionTemplate(0);
    }

    /// Whether session `place` runs already, as far as this server knows.
    fn session_exists(&self, place: &Place) -> bool {
        let places = self.places.lock_ok();
        match &place.host {
            None => {
                place.name == protocol::session_name()
                    || places.local.iter().any(|s| s.name == place.name)
            }
            Some(host) => places.hosts.iter().any(|(h, sessions)| {
                h == host
                    && sessions
                        .as_ref()
                        .is_ok_and(|s| s.iter().any(|s| s.name == place.name))
            }),
        }
    }

    fn new_session_template_key(&mut self, key: KeyEvent, selected: usize) {
        let (templates, _) = self.template_choices();
        let count = templates.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.new_session = None;
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::NewSessionTemplate((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::NewSessionTemplate((selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c @ '1'..='9') => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        let Some(place) = self.new_session.take() else {
            return;
        };
        if let Some(start) = templates.get(pick).cloned() {
            self.ask_session_dir(place, start);
        }
    }

    /// Asks where session `place` starts, suggesting the template's root,
    /// else where the user is here, else the home directory there.
    fn ask_session_dir(&mut self, place: Place, start: NewStart) {
        let root = match &start {
            NewStart::Template(t) => t.root.as_ref(),
            _ => None,
        };
        let suggested = match (root, &place.host) {
            (Some(root), _) => root.replace("{session}", &place.name),
            (None, None) => self
                .panes
                .get(&self.ws.focus)
                .and_then(|p| p.cwd())
                .map_or("~".into(), |cwd| crate::template::with_tilde(&cwd)),
            (None, Some(_)) => "~".into(),
        };
        self.prompt = Some(Prompt {
            purpose: PromptFor::SessionDir(place, start),
            text: suggested,
        });
        self.dir_pick = None;
        // Directories there may have changed since the last time.
        self.dir_lists.lock_ok().clear();
        self.mode = Mode::Prompt;
    }

    /// The directories where the directory prompt's text is typed, on the
    /// machine the session starts on; `None` while another machine is
    /// still asked, through ssh in the background.
    fn dir_names(&self) -> Option<Vec<String>> {
        let Some(Prompt {
            purpose: PromptFor::SessionDir(place, _),
            text,
        }) = &self.prompt
        else {
            return Some(Vec::new());
        };
        let parent = crate::template::split_dir(text).0.to_owned();
        let Some(host) = place.host.clone() else {
            return Some(crate::template::subdirs(&parent).unwrap_or_default());
        };
        let key = (host.clone(), parent.clone());
        let mut lists = self.dir_lists.lock_ok();
        if let Some(listed) = lists.get(&key) {
            return listed.clone();
        }
        lists.insert(key.clone(), None);
        let lists = Arc::clone(&self.dir_lists);
        let events = self.events.clone();
        thread::spawn(move || {
            let names = crate::client::remote_output(&host, &["dirs"], &parent)
                .ok()
                .and_then(|out| serde_json::from_str::<Vec<String>>(&out).ok())
                .unwrap_or_default();
            lists.lock_ok().insert(key, Some(names));
            // Draws the list.
            let _ = events.send(AppEvent::PtyOutput);
        });
        None
    }

    /// The directories the directory prompt's text may complete to.
    fn dir_choices(&self) -> Option<Vec<String>> {
        let names = self.dir_names()?;
        let text = self.prompt.as_ref().map_or("", |p| p.text.as_str());
        let prefix = crate::template::split_dir(text).1;
        Some(
            crate::template::matching(&names, prefix)
                .into_iter()
                .cloned()
                .collect(),
        )
    }

    /// Tab and the arrows in the directory prompt: the arrows choose from
    /// the directories under it, Tab takes the chosen one, else completes
    /// like a shell; Enter takes the chosen one and then starts. False for
    /// keys the prompt handles itself.
    fn dir_key(&mut self, key: KeyEvent) -> bool {
        let Some(Prompt {
            purpose: PromptFor::SessionDir(..),
            ..
        }) = &self.prompt
        else {
            return false;
        };
        match key.code {
            KeyCode::Up | KeyCode::Down => {
                let count = self.dir_choices().map_or(0, |c| c.len().min(DIR_ROWS));
                self.dir_pick = match (self.dir_pick, key.code) {
                    _ if count == 0 => None,
                    (None, KeyCode::Down) => Some(0),
                    (None, _) => Some(count - 1),
                    (Some(i), KeyCode::Down) => Some((i + 1) % count),
                    (Some(i), _) => Some((i + count - 1) % count),
                };
                true
            }
            KeyCode::Tab => {
                let picked = self
                    .dir_pick
                    .and_then(|i| self.dir_choices()?.into_iter().nth(i));
                let names = self.dir_names();
                if let Some(prompt) = &mut self.prompt {
                    let parent = crate::template::split_dir(&prompt.text).0.to_owned();
                    match (picked, names) {
                        (Some(name), _) => prompt.text = format!("{parent}{name}/"),
                        (None, Some(names)) => {
                            prompt.text = crate::template::complete_with(&prompt.text, &names)
                        }
                        (None, None) => {}
                    }
                }
                self.dir_pick = None;
                true
            }
            KeyCode::Enter => {
                // A chosen directory is the one meant, then Enter starts as usual.
                let picked = self
                    .dir_pick
                    .and_then(|i| self.dir_choices()?.into_iter().nth(i));
                if let (Some(name), Some(prompt)) = (picked, &mut self.prompt) {
                    let parent = crate::template::split_dir(&prompt.text).0.to_owned();
                    prompt.text = format!("{parent}{name}");
                }
                self.dir_pick = None;
                false
            }
            _ => {
                // Typing changes what is listed.
                self.dir_pick = None;
                false
            }
        }
    }

    /// Starts session `place` from `template` and goes there: here right
    /// away, on another machine once it runs there.
    fn start_from_template(&mut self, place: Place, template: &crate::template::Template) {
        // Without a root of its own it starts where the user is, on this
        // machine; elsewhere that directory means nothing.
        let here = match place.host {
            None => self.panes.get(&self.ws.focus).and_then(|p| p.cwd()),
            Some(_) => None,
        };
        let saved = template.to_saved(&place.name, here.as_deref());
        match place.host.clone() {
            None => match crate::client::start_from(&place.name, saved) {
                Ok(_) => self.go_to(&place),
                // Names the session and why, see `client::restore_sessions`.
                Err(e) => self.flash = Some(format!("{e:#}")),
            },
            Some(host) => {
                if !self.active_caps().is_some_and(|caps| caps.hosts) {
                    self.go_to(&place);
                    return;
                }
                self.flash = Some(format!("starting {} on {host} …", place.name));
                let socket = self.socket.clone();
                let target = place.target();
                thread::spawn(move || {
                    let request = match crate::client::start_from_on(&host, &place.name, saved) {
                        Ok(_) => Request::Go { target },
                        Err(e) => Request::Flash {
                            text: format!("{} did not start on {host}: {e:#}", place.name),
                        },
                    };
                    let _ = crate::client::request_at(&socket, request);
                });
            }
        }
    }

    fn new_session_where_key(&mut self, key: KeyEvent, selected: usize) {
        let (machines, _) = self.machine_choices();
        let count = machines.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::NewSessionWhere((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::NewSessionWhere((selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c @ '1'..='9') => c as usize - '1' as usize,
            _ => return,
        };
        if let Some(Some(host)) = machines.get(pick)
            && self.places.lock_ok().unreached.contains(host)
        {
            crate::machines::reach_registered(host);
        }
        match machines.get(pick).cloned() {
            Some(host) if self.hosting => {
                self.mode = Mode::Normal;
                match host {
                    Some(host) => self.hosted_window(host),
                    None => self.switch_workspace(self.free_workspace().unwrap_or(9)),
                }
            }
            Some(host) => self.ask_session_name(host),
            None => {}
        }
    }

    /// Opens a window whose program runs on `host`, see `cli::new_hosted`,
    /// in the background: ssh may take a while.
    fn hosted_window(&mut self, host: String) {
        let Ok(exe) = crate::protocol::own_exe() else {
            return;
        };
        let socket = self.socket.clone();
        self.flash = Some(format!("opening a window on {host}…"));
        let _ = thread::Builder::new()
            .name("hosted-window".into())
            .spawn(move || {
                let output = std::process::Command::new(exe)
                    .args(["--host", &host, "new", "--focus"])
                    .env("IMKR_SOCKET", &socket)
                    .env_remove("IMKR_SESSION")
                    .stdin(std::process::Stdio::null())
                    .output();
                let message = match output {
                    Ok(o) if o.status.success() => return,
                    Ok(o) => String::from_utf8_lossy(&o.stderr).trim().to_owned(),
                    Err(e) => e.to_string(),
                };
                let _ = crate::client::request_at(
                    &socket,
                    Request::Flash {
                        text: format!("no window on {host}: {message}"),
                    },
                );
            });
    }

    /// Marks the focused pane for Alt+1 … Alt+9, after the marks there are.
    fn mark_focused(&mut self) {
        let id = self.ws.focus;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let session = protocol::session_name();
        if self
            .marks
            .iter()
            .any(|m| m.host.is_none() && m.session == session && m.pane == id)
        {
            self.flash = Some("marked already, Ctrl+B M lists the marks".into());
            return;
        }
        if self.marks.len() >= 9 {
            self.flash = Some("9 marks already, Ctrl+B M to remove one".into());
            return;
        }
        let label = pane
            .name
            .clone()
            .or_else(|| pane.program())
            .unwrap_or_else(|| "pane".into());
        self.marks.push(Mark {
            host: None,
            session,
            pane: id,
            window: self.workspace,
            label: label.clone(),
            agent: pane.session.clone(),
        });
        self.save_marks();
        self.flash = Some(format!("{label} is Alt+{}", self.marks.len()));
    }

    /// Marks the agent chosen in the agent list, wherever it runs.
    fn mark_agent(&mut self, at: Option<AgentAt>) {
        let mark = match at {
            Some(AgentAt::Here(id)) => {
                let Some(pane) = self.panes.get(&id) else {
                    return;
                };
                Mark {
                    host: None,
                    session: protocol::session_name(),
                    pane: id,
                    window: self.workspace_of(id).unwrap_or(self.workspace),
                    label: pane
                        .name
                        .clone()
                        .or_else(|| pane.program())
                        .unwrap_or_default(),
                    agent: pane.session.clone(),
                }
            }
            Some(AgentAt::Other(i)) => {
                let Some((place, agent)) = self.other_agents().into_iter().nth(i) else {
                    return;
                };
                Mark {
                    host: place.host,
                    session: place.name,
                    pane: agent.pane,
                    window: agent.workspace,
                    label: agent.program,
                    agent: None,
                }
            }
            None => return,
        };
        let known = self
            .marks
            .iter()
            .any(|m| m.host == mark.host && m.session == mark.session && m.pane == mark.pane);
        if known {
            self.flash = Some("marked already".into());
        } else if self.marks.len() >= 9 {
            self.flash = Some("9 marks already, Ctrl+B M to remove one".into());
        } else {
            let label = mark.label.clone();
            self.marks.push(mark);
            self.save_marks();
            self.flash = Some(format!("{label} is Alt+{}", self.marks.len()));
        }
    }

    fn save_marks(&mut self) {
        let Some(path) = marks_path() else {
            return;
        };
        let written = serde_json::to_string_pretty(&self.marks)
            .map_err(anyhow::Error::from)
            .and_then(|json| persist::write(&path, &json));
        if let Err(e) = written {
            self.flash = Some(format!("marks not saved: {e:#}"));
        }
    }

    /// Goes to mark `i`: a pane here, in another session or on another
    /// machine. A pane here that got another id since, after a restart, is
    /// found by its agent's session or by its name in its window.
    fn jump_to_mark(&mut self, i: usize) {
        let Some(mark) = self.marks.get(i).cloned() else {
            self.flash = Some(format!("no mark {}, Ctrl+B m marks a pane", i + 1));
            return;
        };
        let here = mark.host.is_none() && mark.session == protocol::session_name();
        if !here {
            let place = Place {
                host: mark.host.clone(),
                name: mark.session.clone(),
                ..Default::default()
            };
            if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
                self.flash =
                    Some("this terminal's imkr is too old for other machines, reattach".into());
                return;
            }
            self.switch_session(format!("{}#{}", place.target(), mark.pane));
            return;
        }
        let found = if self.panes.contains_key(&mark.pane) && self.workspace_of(mark.pane).is_some()
        {
            Some(mark.pane)
        } else {
            let by_agent = mark.agent.as_ref().and_then(|agent| {
                self.panes
                    .iter()
                    .find(|(_, p)| p.session.as_ref() == Some(agent))
                    .map(|(&id, _)| id)
            });
            by_agent.or_else(|| {
                self.panes
                    .iter()
                    .find(|&(&id, p)| {
                        self.workspace_of(id) == Some(mark.window)
                            && p.name.clone().or_else(|| p.program()).as_ref() == Some(&mark.label)
                    })
                    .map(|(&id, _)| id)
            })
        };
        match found {
            Some(id) => {
                if id != mark.pane {
                    self.marks[i].pane = id;
                    self.save_marks();
                }
                self.reveal(id);
            }
            None => self.flash = Some(format!("{} is gone, Ctrl+B M to remove it", mark.label)),
        }
    }

    /// The marks for their list, each with where it runs.
    fn mark_items(&self) -> Vec<menu::MenuItem> {
        self.marks
            .iter()
            .enumerate()
            .map(|(i, mark)| {
                let machine = match self.machine_label(mark.host.as_deref()) {
                    Some(machine) => format!("{machine} · "),
                    None => String::new(),
                };
                // Its window by name while it is in this session.
                let here = mark.host.is_none() && mark.session == protocol::session_name();
                let window = here
                    .then(|| self.window_name_of(mark.pane))
                    .flatten()
                    .map_or(mark.window.to_string(), |name| {
                        format!(
                            "{} {name}",
                            self.workspace_of(mark.pane).unwrap_or(mark.window)
                        )
                    });
                menu::MenuItem {
                    key: char::from_digit(i as u32 + 1, 10).unwrap_or(' '),
                    title: format!("{window} › {}", mark.label),
                    hint: format!("Alt+{} · {machine}{}", i + 1, mark.session),
                    danger: false,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                }
            })
            .collect()
    }

    /// Enter or a digit goes to a mark, J and K move it, x removes it.
    fn marks_key(&mut self, key: KeyEvent, selected: usize) {
        let count = self.marks.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Marks((selected + count - 1) % count);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Marks((selected + 1) % count);
            }
            KeyCode::Char('K') if selected > 0 && selected < self.marks.len() => {
                self.marks.swap(selected, selected - 1);
                self.save_marks();
                self.mode = Mode::Marks(selected - 1);
            }
            KeyCode::Char('J') if selected + 1 < self.marks.len() => {
                self.marks.swap(selected, selected + 1);
                self.save_marks();
                self.mode = Mode::Marks(selected + 1);
            }
            KeyCode::Char('x') if selected < self.marks.len() => {
                self.marks.remove(selected);
                self.save_marks();
                let last = self.marks.len().saturating_sub(1);
                self.mode = Mode::Marks(selected.min(last));
            }
            KeyCode::Enter => {
                self.mode = Mode::Normal;
                self.jump_to_mark(selected);
            }
            KeyCode::Char(c @ '1'..='9') => {
                self.mode = Mode::Normal;
                self.jump_to_mark(c as usize - '1' as usize);
            }
            _ => {}
        }
    }

    /// Every agent, those that need the user first and among them the
    /// longest waiting: this session's, then by where they run. Each with
    /// where it is, for `agents_key`.
    fn agent_choices(&self) -> (Vec<AgentAt>, Vec<menu::MenuItem>) {
        self.agent_entries()
            .into_iter()
            .map(|(_, at, item)| (at, item))
            .unzip()
    }

    /// `agent_choices` with each agent's state.
    fn agent_entries(&self) -> Vec<(AgentState, AgentAt, menu::MenuItem)> {
        let now = Instant::now();
        let mut all: Vec<AgentEntry> = Vec::new();
        let here = self.machine_label(None);
        for (&id, &(_, since)) in &self.agents {
            let (Some(pane), Some(state), Some(n)) = (
                self.panes.get(&id),
                self.shown_state(id),
                self.workspace_of(id),
            ) else {
                continue;
            };
            let program = pane
                .name
                .clone()
                .or_else(|| pane.program())
                .unwrap_or_default();
            let dir = self.window_name_of(id).unwrap_or_else(|| {
                pane.cwd()
                    .and_then(|c| c.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_default()
            });
            let program = with_title(format!("{n} {dir} › {program}"), &pane.title());
            let mut place = match pane.meta() {
                Some(meta) => format!("this session · {}", meta.label()),
                None => "this session".into(),
            };
            if self.keeper {
                place = format!("{} {place}", crate::keeper::MARK);
            }
            all.push((
                state,
                now - since,
                AgentAt::Here(id),
                program,
                place,
                here.clone(),
            ));
        }
        let keepers = self.keeper_places(&self.places.lock_ok().clone());
        for (i, (place, agent)) in self.other_agents().into_iter().enumerate() {
            let Some(state) = AgentState::from_name(&agent.state) else {
                continue;
            };
            let keeper = keepers.contains(&place);
            let group = self.machine_label(place.host.as_deref());
            let program = with_title(
                format!("{} {} › {}", agent.workspace, agent.dir, agent.program),
                &agent.title,
            );
            let since = Duration::from_secs(agent.since);
            let mut place = if agent.meta.is_empty() {
                place.name
            } else {
                format!("{} · {}", place.name, agent.meta)
            };
            if keeper {
                place = format!("{} {place}", crate::keeper::MARK);
            }
            all.push((state, since, AgentAt::Other(i), program, place, group));
        }
        // By machine, this one first, and within each those waiting first.
        let mut machines: Vec<Option<String>> = Vec::new();
        for entry in &all {
            if !machines.contains(&entry.5) {
                machines.push(entry.5.clone());
            }
        }
        all.sort_by_key(|(state, since, .., group)| {
            (
                machines.iter().position(|m| m == group),
                sidebar::urgency(*state),
                std::cmp::Reverse(*since),
            )
        });
        all.into_iter()
            .enumerate()
            .map(|(i, (state, since, at, program, place, group))| {
                let item = menu::MenuItem {
                    key: if i < 9 {
                        char::from_digit(i as u32 + 1, 10).unwrap_or(' ')
                    } else {
                        ' '
                    },
                    title: format!("{} {program}", state.symbol()),
                    hint: match (state, &at) {
                        (AgentState::Failed, AgentAt::Here(id)) => format!(
                            "{place} · {} · {}",
                            self.panes.get(id).map_or("error", Pane::failure_reason),
                            sidebar::age(since)
                        ),
                        _ => format!("{place} · {}", sidebar::age(since)),
                    },
                    danger: state == AgentState::Blocked,
                    apart: false,
                    color: sidebar::state_style(state).fg,
                    group,
                    marks: Vec::new(),
                };
                (state, at, item)
            })
            .collect()
    }

    /// The inbox: the agents everywhere that wait for the user, then those
    /// done, by machine like `agent_choices`, each with the bottom of its
    /// screen.
    fn inbox_items(&self) -> (Vec<(InboxAt, String, InboxId)>, Vec<menu::MenuItem>) {
        // Contacts' messages first: nothing reaches its agent until accepted.
        let (mut targets, mut items): (Vec<_>, Vec<_>) = crate::contacts::waiting()
            .into_iter()
            .map(|m| {
                let age = std::time::Duration::from_secs(crate::web::now().saturating_sub(m.at));
                let item = menu::MenuItem {
                    key: ' ',
                    title: format!("✉ {}", m.from),
                    hint: format!("to {} · {}", m.to, sidebar::age(age)),
                    danger: false,
                    apart: false,
                    color: Some(theme::current().accent),
                    group: Some("Messages from contacts".into()),
                    marks: Vec::new(),
                };
                (
                    (InboxAt::Message(m.id), m.text, InboxId::Message(m.id)),
                    item,
                )
            })
            .unzip();
        let (agents, agent_items) = self.inbox_agents();
        targets.extend(agents);
        items.extend(agent_items);
        (targets, items)
    }

    /// The inbox's agents: those waiting for the user, then those done.
    fn inbox_agents(&self) -> (Vec<(InboxAt, String, InboxId)>, Vec<menu::MenuItem>) {
        let others = self.other_agents();
        let mut entries: Vec<_> = self
            .agent_entries()
            .into_iter()
            .filter(|(state, ..)| {
                matches!(
                    state,
                    AgentState::Blocked | AgentState::Done | AgentState::Failed
                )
            })
            .collect();
        // Machines in the order of `agent_entries`, those waiting first in
        // each.
        let mut groups: Vec<Option<String>> = Vec::new();
        for (_, _, item) in &entries {
            if !groups.contains(&item.group) {
                groups.push(item.group.clone());
            }
        }
        entries.sort_by_key(|(state, _, item)| {
            (
                groups.iter().position(|g| *g == item.group),
                sidebar::urgency(*state),
            )
        });
        entries
            .into_iter()
            .map(|(_, at, mut item)| {
                let (tail, id) = match at {
                    AgentAt::Here(id) => (
                        self.panes
                            .get(&id)
                            .map(|pane| agent::tail(pane.screen().screen(), INBOX_LINES))
                            .unwrap_or_default(),
                        InboxId::Agent(None, protocol::session_name(), id),
                    ),
                    AgentAt::Other(i) => match others.get(i) {
                        Some((place, agent)) => (
                            agent.tail.clone(),
                            InboxId::Agent(place.host.clone(), place.name.clone(), agent.pane),
                        ),
                        None => (String::new(), InboxId::Agent(None, String::new(), 0)),
                    },
                };
                item.key = ' ';
                ((InboxAt::Agent(at), tail, id), item)
            })
            .unzip()
    }

    /// Where the agent selected in the inbox is now, `None` once it left
    /// the list; the one at `fallback` before anything was selected.
    fn inbox_selected(
        &self,
        targets: &[(InboxAt, String, InboxId)],
        fallback: usize,
    ) -> Option<usize> {
        match &self.inbox_on {
            Some(on) => targets.iter().position(|(_, _, id)| id == on),
            None => (!targets.is_empty()).then(|| fallback.min(targets.len() - 1)),
        }
    }

    /// Up and down choose an agent, a digit chooses that option of its
    /// question, typed text and Enter answer it, Enter alone goes there.
    /// Answers are always the user's own: the inbox only carries them, and
    /// only to the agent whose question is shown.
    fn inbox_key(&mut self, key: KeyEvent, fallback: usize) {
        let (targets, items) = self.inbox_items();
        let count = targets.len().max(1);
        let selected = self.inbox_selected(&targets, fallback);
        let at = selected.map(|i| targets[i].0);
        let message = match at {
            Some(InboxAt::Message(id)) => Some(id),
            _ => None,
        };
        let agent_at = match at {
            Some(InboxAt::Agent(at)) => Some(at),
            _ => None,
        };
        let waiting = selected.is_some_and(|i| items[i].danger);
        let select = |app: &mut Self, i: usize| {
            app.inbox_answer.clear();
            app.inbox_on = targets.get(i).map(|(_, _, id)| id.clone());
            app.mode = Mode::Inbox(i);
        };
        let here = selected.unwrap_or(fallback.min(count - 1));
        match key.code {
            KeyCode::Esc if !self.inbox_answer.is_empty() => self.inbox_answer.clear(),
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::BackTab => select(self, (here + count - 1) % count),
            KeyCode::Down | KeyCode::Tab => select(self, (here + 1) % count),
            // A contact's message: only taken or thrown away, never answered
            // here, the agent it is for answers.
            KeyCode::Enter if let Some(id) = message => self.accept_message(id),
            KeyCode::Char('x') | KeyCode::Delete if let Some(id) = message => {
                self.flash = Some(match crate::contacts::decline(id) {
                    Ok(()) => "message thrown away".into(),
                    Err(e) => format!("{e:#}"),
                });
            }
            KeyCode::Char(_) | KeyCode::Backspace if message.is_some() => {}
            KeyCode::Backspace => {
                self.inbox_answer.pop();
            }
            // Gone from the list: say so, and show the one now in its place.
            KeyCode::Enter | KeyCode::Char('1'..='9') if at.is_none() && !targets.is_empty() => {
                select(self, here);
                self.flash = Some("that agent no longer waits, nothing sent".into());
            }
            KeyCode::Enter if self.inbox_answer.is_empty() => {
                self.mode = Mode::Normal;
                match agent_at {
                    Some(AgentAt::Here(id)) => self.reveal(id),
                    Some(AgentAt::Other(i)) => self.go_to_other_agent(i),
                    None => {}
                }
            }
            KeyCode::Enter => {
                let text = std::mem::take(&mut self.inbox_answer);
                if let Some(at) = agent_at {
                    self.answer(at, &text, true);
                }
            }
            KeyCode::Char(c @ '1'..='9') if waiting && self.inbox_answer.is_empty() => {
                if let Some(at) = agent_at {
                    self.answer(at, &c.to_string(), false);
                }
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.inbox_answer.push(c);
            }
            _ => {}
        }
    }

    /// The orchestration view's rows: each pane here that messaged agents
    /// or got messages from them, then those agents, wherever they run,
    /// newest exchange first. The orchestrators (panes that sent) lead.
    fn crew_rows(&self) -> Vec<CrewRow> {
        let others = self.other_agents();
        // The worker sessions, by the pane here they work for (#9087).
        let commissioned = self.commissioned();
        let mut mine: Vec<(PaneId, usize)> = Vec::new();
        let mut elsewhere: Vec<usize> = Vec::new();
        for (i, (by, ..)) in commissioned.iter().enumerate() {
            match self.pane_of_address(by) {
                Some(id) => mine.push((id, i)),
                None => elsewhere.push(i),
            }
        }
        // The bees this session keeps (`imkr spawn`): their task and briefing.
        let bees = crate::keeper::dir(&protocol::session_name())
            .map(|dir| crate::keeper::bees(&dir))
            .unwrap_or_default();
        let mut panes: Vec<(bool, u64, PaneId)> = Vec::new();
        for note in self.mail_log.iter().rev().filter(|n| exchanged(n)) {
            if !self.panes.contains_key(&note.pane) {
                continue;
            }
            match panes.iter_mut().find(|(_, _, p)| *p == note.pane) {
                Some(entry) => entry.0 |= note.sent,
                None => panes.push((note.sent, note.at, note.pane)),
            }
        }
        // A pane that started sessions orchestrates, whether or not it has
        // sent a message yet.
        for (id, _) in &mine {
            match panes.iter_mut().find(|(_, _, p)| p == id) {
                Some(entry) => entry.0 = true,
                None => panes.push((true, 0, *id)),
            }
        }
        panes.sort_by_key(|(sent, at, _)| (!*sent, std::cmp::Reverse(*at)));
        let now = crate::persist::now();
        let ago = |at: u64| sidebar::age(Duration::from_secs(now.saturating_sub(at)));
        let mut rows = Vec::new();
        for (sent, _, id) in panes {
            let (state, label, tail) = self.crew_here(id);
            let notes: Vec<&protocol::MailNote> = self
                .mail_log
                .iter()
                .filter(|n| n.pane == id && exchanged(n))
                .collect();
            let mut peers: Vec<&str> = Vec::new();
            for note in notes.iter().rev() {
                if !peers.contains(&note.peer.as_str()) {
                    peers.push(&note.peer);
                }
            }
            let sessions: Vec<usize> = mine
                .iter()
                .filter(|(pane, _)| *pane == id)
                .map(|(_, i)| *i)
                .collect();
            let mut told = notes
                .iter()
                .filter(|n| n.sent)
                .map(|n| n.peer.clone())
                .collect::<std::collections::BTreeSet<_>>();
            for i in &sessions {
                told.insert(commissioned[*i].1.name.clone());
            }
            let workers = told.len();
            let group = Some(if sent {
                format!("{label} · orchestrates {workers}")
            } else {
                format!("{label} · works for others")
            });
            rows.push(CrewRow {
                at: Some(AgentAt::Here(id)),
                preview: tail,
                item: crew_item(state, label, String::from("itself"), group.clone()),
            });
            for peer in peers {
                let (at, state, label, tail) = self.crew_peer(peer, &others);
                let last = |sent: bool| {
                    notes
                        .iter()
                        .rev()
                        .find(|n| n.peer == peer && n.sent == sent)
                };
                let mut hint = Vec::new();
                let mut talk = Vec::new();
                for (arrow, note) in [("↑", last(true)), ("↓", last(false))] {
                    if let Some(note) = note {
                        let short: String = note.text.chars().take(40).collect();
                        hint.push(format!("{arrow} {} {short}", ago(note.at)));
                    }
                }
                let with_peer: Vec<_> = notes.iter().filter(|n| n.peer == peer).collect();
                for note in &with_peer[with_peer.len().saturating_sub(4)..] {
                    let arrow = if note.sent { "↑ sent" } else { "↓ got" };
                    talk.push(format!("{arrow} {}: {}", ago(note.at), note.text));
                }
                let mut preview = if tail.is_empty() {
                    talk.join("\n")
                } else {
                    format!("{tail}\n\n{}", talk.join("\n"))
                };
                if let Some(bee) = crate::keeper::bee_at(&bees, peer) {
                    let task = bee
                        .task
                        .map(|t| format!("task #{t} · "))
                        .unwrap_or_default();
                    preview = format!("{task}briefing {}\n\n{preview}", bee.brief);
                    if let Some(t) = bee.task {
                        hint.insert(0, format!("#{t}"));
                    }
                }
                rows.push(CrewRow {
                    at,
                    preview,
                    item: crew_item(state, format!("  {label}"), hint.join("  "), group.clone()),
                });
            }
            // The sessions this pane had started, under it.
            for i in sessions {
                let (_, place, info) = &commissioned[i];
                let mut row = self.crew_session(place, info, &others);
                row.item.group = group.clone();
                rows.push(row);
            }
        }
        // Sessions whose orchestrator is not a pane here: a group of its
        // own, headed by whoever it works for, wherever that is.
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for i in elsewhere {
            let by = commissioned[i].0.clone();
            match groups
                .iter_mut()
                .find(|(other, _)| crate::cli::same_address(other, &by))
            {
                Some((_, found)) => found.push(i),
                None => groups.push((by, vec![i])),
            }
        }
        for (by, found) in groups {
            let (at, state, label, tail) = self.crew_peer(&by, &others);
            let gone = self.boss(&by) == Boss::Gone;
            let label = if gone {
                format!("{label} — gone")
            } else {
                label
            };
            let group = Some(format!("{label} · orchestrates {}", found.len()));
            rows.push(CrewRow {
                at,
                preview: tail,
                item: crew_item(state, label, String::from("itself"), group.clone()),
            });
            for i in found {
                let (_, place, info) = &commissioned[i];
                let mut row = self.crew_session(place, info, &others);
                row.item.group = group.clone();
                rows.push(row);
            }
        }
        rows
    }

    /// The pane of this session an address names, by number, name or
    /// program — `None` when it names another session or is not here.
    fn pane_of_address(&self, address: &str) -> Option<PaneId> {
        let (machine, session, who) = crate::cli::parse_address(address).ok()?;
        if machine.is_some() || session.is_some_and(|s| s != protocol::session_name()) {
            return None;
        }
        let wanted = who.to_lowercase();
        who.parse::<PaneId>()
            .ok()
            .filter(|id| self.panes.contains_key(id))
            .or_else(|| {
                self.panes.iter().find_map(|(&id, pane)| {
                    let name = pane.name.clone().or_else(|| pane.program())?;
                    (name.to_lowercase() == wanted).then_some(id)
                })
            })
    }

    /// Every session, here and elsewhere, that was started for a pane
    /// (`imkr new --by`): the address it works for and where it is
    /// (#9087). This session with its own mark among them.
    fn commissioned(&self) -> Vec<(String, Place, protocol::SessionInfo)> {
        let places = self.places.lock_ok().clone();
        let mut out: Vec<(String, Place, protocol::SessionInfo)> = Vec::new();
        let mut take = |host: Option<String>, info: &protocol::SessionInfo| {
            if info.by.is_empty() || info.dormant.is_some() {
                return;
            }
            out.push((
                info.by.clone(),
                Place {
                    host,
                    name: info.name.clone(),
                    ..Default::default()
                },
                info.clone(),
            ));
        };
        for info in &places.local {
            take(None, info);
        }
        if let Some(origin) = &self.origin {
            for info in &origin.infos {
                take(Some(origin.host.clone()), info);
            }
        }
        for (host, sessions) in &self.known_hosts() {
            for info in sessions.iter().flatten() {
                take(Some(host.clone()), info);
            }
        }
        // This session's own mark comes from this server; the poll leaves
        // its own session out.
        if let Some(by) = &self.by {
            let mut own = protocol::SessionInfo {
                name: protocol::session_name(),
                panes: self.panes.len(),
                windows: 1 + self.hidden.len(),
                by: by.clone(),
                ..Default::default()
            };
            for id in self.panes.keys() {
                if let Some(state) = self.shown_state(*id) {
                    *own.agents.entry(state.name().to_owned()).or_default() += 1;
                }
            }
            out.push((
                by.clone(),
                Place {
                    host: None,
                    name: own.name.clone(),
                    ..Default::default()
                },
                own,
            ));
        }
        out
    }

    /// One worker session in the orchestration view: where it is, what
    /// its agents do, and the agent to jump to.
    fn crew_session(
        &self,
        place: &Place,
        info: &protocol::SessionInfo,
        others: &[(Place, protocol::AgentInfo)],
    ) -> CrewRow {
        let machine = self
            .machine_label(place.host.as_deref())
            .or_else(|| place.host.clone())
            .unwrap_or_else(protocol::machine_name);
        let own = place.host.is_none() && place.name == protocol::session_name();
        let mut hint = info
            .counts()
            .into_iter()
            .map(|(state, n)| format!("{}{n}", state.symbol()))
            .collect::<Vec<_>>()
            .join(" ");
        if own {
            hint = format!("this session  {hint}");
        }
        if let Some(quiet) = info.quiet_for().filter(|&q| q >= 60) {
            let ago = sidebar::age(Duration::from_secs(quiet));
            hint = format!("{hint}  {ago} ago");
        }
        // Enter goes to the agent that needs the user first.
        let at = others
            .iter()
            .enumerate()
            .filter(|(_, (there, _))| there == place)
            .min_by_key(|(_, (_, agent))| {
                AgentState::from_name(&agent.state).map_or(9, sidebar::urgency)
            })
            .map(|(i, _)| AgentAt::Other(i));
        CrewRow {
            at,
            preview: String::new(),
            item: crew_item(
                info.urgent().map(|(state, _)| state),
                format!("  ↳ {machine} › {}", place.name),
                hint.trim().to_owned(),
                None,
            ),
        }
    }

    /// A pane here as the orchestration view shows it: state, where it is
    /// and what is at the bottom of its screen.
    fn crew_here(&self, id: PaneId) -> (Option<AgentState>, String, String) {
        let Some(pane) = self.panes.get(&id) else {
            return (None, format!("pane {id}"), String::new());
        };
        let program = pane
            .name
            .clone()
            .or_else(|| pane.program())
            .unwrap_or_default();
        let window = self
            .workspace_of(id)
            .map(|n| n.to_string())
            .unwrap_or_default();
        let label = with_title(
            format!(
                "{} › {} › {window} {program}",
                self.machine_label(None)
                    .unwrap_or_else(protocol::machine_name),
                protocol::session_name()
            ),
            &pane.title(),
        );
        let tail = agent::tail(pane.screen().screen(), INBOX_LINES);
        (self.shown_state(id), label, tail)
    }

    /// The agent `address` (as `imkr msg` takes it) means: a pane here, an
    /// agent of `others`, or none known, with its state, label and screen.
    fn crew_peer(
        &self,
        address: &str,
        others: &[(Place, protocol::AgentInfo)],
    ) -> (Option<AgentAt>, Option<AgentState>, String, String) {
        let unknown = (
            None,
            None,
            address.to_owned(),
            "not seen from here".to_owned(),
        );
        let Ok((machine, session, who)) = crate::cli::parse_address(address) else {
            return unknown;
        };
        let here = protocol::session_name();
        if machine.is_none() && session.as_deref().is_none_or(|s| s == here) {
            let wanted = who.to_lowercase();
            let id = who
                .parse::<PaneId>()
                .ok()
                .filter(|id| self.panes.contains_key(id))
                .or_else(|| {
                    self.panes.iter().find_map(|(&id, pane)| {
                        let name = pane.name.clone().or_else(|| pane.program())?;
                        (name.to_lowercase() == wanted).then_some(id)
                    })
                });
            let Some(id) = id else { return unknown };
            let (state, label, tail) = self.crew_here(id);
            return (Some(AgentAt::Here(id)), state, label, tail);
        }
        let session = session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned());
        let found = others.iter().enumerate().find(|(_, (place, agent))| {
            place.name == session
                && place.host == machine
                && (agent.pane.to_string() == who || agent.program.eq_ignore_ascii_case(&who))
        });
        let Some((i, (place, agent))) = found else {
            return unknown;
        };
        let label = with_title(
            format!(
                "{} › {} › {} {}",
                self.machine_label(place.host.as_deref())
                    .or_else(|| place.host.clone())
                    .unwrap_or_else(protocol::machine_name),
                place.name,
                agent.workspace,
                agent.program
            ),
            &agent.title,
        );
        (
            Some(AgentAt::Other(i)),
            AgentState::from_name(&agent.state),
            label,
            agent.tail.clone(),
        )
    }

    /// Up and down choose, Enter goes to the agent, Esc closes.
    fn crew_key(&mut self, key: KeyEvent, selected: usize) {
        let rows = self.crew_rows();
        let count = rows.len().max(1);
        let here = selected.min(count - 1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => {
                self.mode = Mode::Crew((here + count - 1) % count);
            }
            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => {
                self.mode = Mode::Crew((here + 1) % count);
            }
            KeyCode::Enter => match rows.get(here).and_then(|row| row.at) {
                Some(AgentAt::Here(id)) => {
                    self.mode = Mode::Normal;
                    self.reveal(id);
                }
                Some(AgentAt::Other(i)) => {
                    self.mode = Mode::Normal;
                    self.go_to_other_agent(i);
                }
                None => self.flash = Some("that agent is not seen from here".into()),
            },
            _ => {}
        }
    }

    /// Accepts a contact's message: typed into its pane in the background,
    /// as the session it is for may be this one.
    fn accept_message(&mut self, id: u64) {
        self.flash = Some("accepted, typing it in".into());
        let socket = self.socket.clone();
        thread::spawn(move || {
            let text = match crate::contacts::accept(id) {
                Ok(done) => format!("message {done}"),
                Err(e) => format!("message kept, not delivered: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Types `text` into the agent at `at`, then Enter if `enter`: here
    /// directly, in another session through its socket, on another machine
    /// through ssh. Waits for neither, failures show in the control bar.
    fn answer(&mut self, at: AgentAt, text: &str, enter: bool) {
        let (place, pane) = match at {
            AgentAt::Here(id) => {
                if let Err(e) = self.type_into(id, text, enter) {
                    self.flash = Some(format!("could not answer: {e}"));
                }
                return;
            }
            AgentAt::Other(i) => match self.other_agents().into_iter().nth(i) {
                Some((place, agent)) => (place, agent.pane),
                None => return,
            },
        };
        self.flash = Some(format!("answered {}", place.name));
        let text = text.to_owned();
        let socket = self.socket.clone();
        thread::spawn(move || {
            let result = match &place.host {
                None => protocol::session_socket(&place.name).and_then(|path| {
                    crate::client::request_at(
                        &path,
                        Request::Send {
                            pane,
                            text,
                            enter,
                            guard: false,
                            clear: false,
                            // The user answers: theirs to give.
                            no_rights: false,
                            from: Some(format!("the user at {}", protocol::machine_name())),
                        },
                    )
                }),
                Some(host) => {
                    let pane = pane.to_string();
                    // `--append` as above, for an answer the user wrote in
                    // the inbox (idea #641).
                    let from = format!("the user at {}", protocol::machine_name());
                    let mut args = vec![
                        "-s",
                        &place.name,
                        "send",
                        "--stdin",
                        "--append",
                        "--for-the-user",
                        "--from",
                        &from,
                        "--pane",
                        &pane,
                    ];
                    if !enter {
                        args.push("--no-enter");
                    }
                    crate::client::remote_output(host, &args, &text)
                        .map(|_| serde_json::Value::Null)
                }
            };
            if let Err(e) = result {
                let text = format!("could not answer {}: {e:#}", place.name);
                let _ = crate::client::request_at(&socket, Request::Flash { text });
            }
        });
    }

    /// The panes of every other session, here and on the other machines,
    /// with where they are. Sessions from versions before list only their
    /// agents.
    fn other_panes(&self) -> Vec<(Place, protocol::AgentInfo)> {
        let local = self.places.lock_ok().local.clone();
        let hosts = self.known_hosts();
        let mut groups: Vec<(Option<String>, protocol::SessionInfo)> =
            local.into_iter().map(|s| (None, s)).collect();
        if let Some(origin) = &self.origin {
            for session in &origin.infos {
                groups.push((Some(origin.host.clone()), session.clone()));
            }
        }
        for (host, sessions) in hosts {
            for session in sessions.into_iter().flatten() {
                groups.push((Some(host.clone()), session));
            }
        }
        let mut out = Vec::new();
        for (host, session) in groups {
            let panes = if session.all_panes.is_empty() {
                session.agent_panes.clone()
            } else {
                session.all_panes.clone()
            };
            for pane in panes {
                let place = Place {
                    host: host.clone(),
                    name: session.name.clone(),
                    ..Default::default()
                };
                out.push((place, pane));
            }
        }
        out
    }

    /// Every window everywhere: this session's first, then those of the
    /// other sessions on every machine. Each with what its agents do, in
    /// the sidebar's colours, and its programs.
    fn window_items(&self) -> (Vec<Spot>, Vec<menu::MenuItem>) {
        let mut entries: Vec<WindowEntry> = Vec::new();
        for n in self.workspaces() {
            let Some(ws) = self.workspace_ref(n) else {
                continue;
            };
            let panes = ws.panes();
            let name = ws
                .name
                .clone()
                .or_else(|| {
                    let cwd = self.panes.get(&ws.focus)?.cwd()?;
                    Some(cwd.file_name()?.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            let states = panes
                .iter()
                .filter_map(|&id| self.shown_state(id))
                .collect();
            let programs = panes
                .iter()
                .filter_map(|id| {
                    let pane = self.panes.get(id)?;
                    pane.name.clone().or_else(|| pane.program())
                })
                .collect();
            let at = if n == self.workspace {
                "shown".to_owned()
            } else {
                "this session".to_owned()
            };
            entries.push(WindowEntry {
                spot: Spot::Window(n),
                number: n,
                name,
                states,
                programs,
                at,
                group: self.machine_label(None),
            });
        }
        let mut groups: Vec<(Place, u8, Vec<protocol::AgentInfo>)> = Vec::new();
        for (place, pane) in self.other_panes() {
            match groups
                .iter_mut()
                .find(|(p, n, _)| *p == place && *n == pane.workspace)
            {
                Some((_, _, panes)) => panes.push(pane),
                None => groups.push((place, pane.workspace, vec![pane])),
            }
        }
        for (place, n, panes) in groups {
            let states = panes
                .iter()
                .filter_map(|p| AgentState::from_name(&p.state))
                .collect();
            let programs = panes.iter().map(|p| p.program.clone()).collect();
            entries.push(WindowEntry {
                at: place.name.clone(),
                group: self.machine_label(place.host.as_deref()),
                spot: Spot::Elsewhere(place, panes[0].pane),
                number: n,
                name: panes[0].dir.clone(),
                states,
                programs,
            });
        }
        entries
            .into_iter()
            .enumerate()
            .map(|(i, entry)| {
                let WindowEntry {
                    spot,
                    number: n,
                    name,
                    states,
                    programs,
                    at,
                    group,
                } = entry;
                let urgent = states.iter().copied().min_by_key(|s| sidebar::urgency(*s));
                let mut hint = vec![at];
                let counts = state_counts(&states);
                if !counts.is_empty() {
                    hint.push(counts);
                }
                hint.push(programs.join(", "));
                let item = menu::MenuItem {
                    key: list_key_char(i),
                    title: match urgent {
                        Some(state) => format!("{} {n} {name}", state.symbol()),
                        None => format!("  {n} {name}"),
                    },
                    hint: hint.join(" · "),
                    danger: false,
                    apart: false,
                    color: urgent.and_then(|state| sidebar::state_style(state).fg),
                    group,
                    marks: Vec::new(),
                };
                (spot, item)
            })
            .unzip()
    }

    /// Every pane everywhere: this session's, then those of the other
    /// sessions on every machine, each after its window.
    fn pane_items(&self) -> (Vec<Spot>, Vec<menu::MenuItem>) {
        let mut entries: Vec<PaneEntry> = Vec::new();
        let here = self.machine_label(None);
        for n in self.workspaces() {
            let Some(ws) = self.workspace_ref(n) else {
                continue;
            };
            for id in ws.panes() {
                let Some(pane) = self.panes.get(&id) else {
                    continue;
                };
                let program = pane
                    .name
                    .clone()
                    .or_else(|| pane.program())
                    .unwrap_or_default();
                let window = self.window_name_of(id).unwrap_or_default();
                let dir = pane.cwd().map(|c| tilde(&c)).unwrap_or_default();
                entries.push((
                    Spot::Pane(id),
                    format!("{n} {window} › {program}"),
                    self.shown_state(id),
                    format!("this session · pane {id} · {dir}"),
                    here.clone(),
                ));
            }
        }
        for (place, pane) in self.other_panes() {
            let group = self.machine_label(place.host.as_deref());
            entries.push((
                Spot::Elsewhere(place.clone(), pane.pane),
                format!("{} {} › {}", pane.workspace, pane.dir, pane.program),
                AgentState::from_name(&pane.state),
                place.name,
                group,
            ));
        }
        entries
            .into_iter()
            .enumerate()
            .map(|(i, (spot, label, state, hint, group))| {
                let item = menu::MenuItem {
                    key: list_key_char(i),
                    title: match state {
                        Some(state) => format!("{} {label}", state.symbol()),
                        None => format!("  {label}"),
                    },
                    hint,
                    danger: false,
                    apart: false,
                    color: state.and_then(|state| sidebar::state_style(state).fg),
                    group,
                    marks: Vec::new(),
                };
                (spot, item)
            })
            .unzip()
    }

    /// Keys of the window and pane lists: Enter or a digit goes there.
    fn spot_list_key(&mut self, key: KeyEvent, selected: usize, panes: bool) {
        let spots = if panes {
            self.pane_items().0
        } else {
            self.window_items().0
        };
        let mode = |i| {
            if panes {
                Mode::Panes(i)
            } else {
                Mode::Windows(i)
            }
        };
        let count = spots.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = mode((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = mode((selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c @ '1'..='9') => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        if let Some(spot) = spots.into_iter().nth(pick) {
            self.go_spot(spot);
        }
    }

    fn go_spot(&mut self, spot: Spot) {
        match spot {
            Spot::Window(n) => self.switch_workspace(n),
            Spot::Pane(id) => self.reveal(id),
            Spot::Elsewhere(place, pane) => {
                if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
                    self.flash =
                        Some("this terminal's imkr is too old for other machines, reattach".into());
                } else if self.active_caps().is_some_and(|caps| caps.panes) {
                    self.switch_session(format!("{}#{pane}", place.target()));
                } else {
                    self.switch_session(place.target());
                }
            }
        }
    }

    /// Enter or a digit goes to that agent, here or wherever it runs.
    fn agents_key(&mut self, key: KeyEvent, selected: usize) {
        let (targets, _) = self.agent_choices();
        let count = targets.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Agents((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Agents((selected + 1) % count);
                return;
            }
            KeyCode::Char('m') => {
                self.mark_agent(targets.get(selected).copied());
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        match targets.get(pick) {
            Some(AgentAt::Here(id)) => self.reveal(*id),
            Some(AgentAt::Other(i)) => self.go_to_other_agent(*i),
            None => {}
        }
    }

    /// Where a window can move: every other running session, then a new
    /// one.
    fn move_to_items(&self) -> (Vec<String>, Vec<menu::MenuItem>) {
        let current = protocol::session_name();
        let names: Vec<String> = protocol::sessions()
            .into_iter()
            .filter(|name| *name != current)
            .collect();
        let mut items: Vec<menu::MenuItem> = names
            .iter()
            .enumerate()
            .map(|(i, name)| menu::MenuItem {
                key: char::from_digit((i as u32 + 1) % 10, 10).unwrap_or(' '),
                title: name.clone(),
                hint: String::new(),
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            })
            .collect();
        items.push(menu::MenuItem {
            key: 'n',
            title: "new session…".into(),
            hint: "started for this window".into(),
            danger: false,
            apart: true,
            color: None,
            group: None,
            marks: Vec::new(),
        });
        (names, items)
    }

    /// Enter or a digit moves window `window` to that session, n asks for
    /// the name of a new one.
    fn move_to_key(&mut self, key: KeyEvent, window: u8, selected: usize) {
        let (names, items) = self.move_to_items();
        // The arrows stay on the running sessions: a new one takes n.
        let count = items.iter().filter(|item| !item.apart).count().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::MoveTo(window, (selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::MoveTo(window, (selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c) => match items.iter().position(|item| item.key == c) {
                Some(i) => i,
                None => return,
            },
            _ => return,
        };
        self.mode = Mode::Normal;
        match names.get(pick) {
            Some(name) => {
                if let Err(e) = self.move_window(window, &name.clone()) {
                    self.flash = Some(e);
                }
            }
            None => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::MoveWindow(window),
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
            }
        }
    }

    /// The hives menu's entries: every hive with its sessions and age.
    fn hive_items(&self) -> (Vec<String>, Vec<menu::MenuItem>) {
        let infos = persist::hive_infos();
        let running = protocol::sessions();
        let active = persist::active_hive();
        let items = infos
            .iter()
            .enumerate()
            .map(|(i, info)| {
                let age = persist::now().saturating_sub(info.saved_at);
                let age = crate::sidebar::age(Duration::from_secs(age));
                let mut sessions: Vec<String> = info
                    .sessions
                    .iter()
                    .map(|s| {
                        if running.contains(s) {
                            format!("{s}●")
                        } else {
                            s.clone()
                        }
                    })
                    .collect();
                if !info.elsewhere.is_empty() {
                    sessions.push(format!("⇄ {}", info.elsewhere.join(", ")));
                }
                let auto = if info.name == persist::LAST {
                    " · ended sessions"
                } else {
                    ""
                };
                let title = if active.as_deref() == Some(info.name.as_str()) {
                    format!("{} ● active", info.name)
                } else {
                    info.name.clone()
                };
                menu::MenuItem {
                    key: char::from_digit((i as u32 + 1) % 10, 10).unwrap_or(' '),
                    title,
                    hint: format!("{} · {age} ago{auto}", sessions.join(", ")),
                    danger: false,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                }
            })
            .collect();
        (infos.into_iter().map(|i| i.name).collect(), items)
    }

    /// The session switcher: arrows or j/k choose, Enter or the digit
    /// switches, n starts a new session.
    fn sessions_key(&mut self, key: KeyEvent, selected: usize) {
        let (places, items) = self.session_items();
        // Ending and renaming reach only the sessions on this machine.
        let names: Vec<String> = places
            .iter()
            .map(|p| match p.host {
                None => p.name.clone(),
                Some(_) => String::new(),
            })
            .collect();
        // The arrows stay on what runs: a new session takes n or a click.
        let count = items.iter().filter(|item| !item.apart).count().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.show_archive = false;
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Sessions((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Sessions((selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char('n') => names.len(),
            KeyCode::Char('o') => {
                self.hide_old = !self.hide_old;
                self.mode = Mode::Sessions(0);
                return;
            }
            KeyCode::Char('a') => {
                self.show_archive = !self.show_archive;
                self.mode = Mode::Sessions(0);
                return;
            }
            KeyCode::Char('x')
                if self.show_archive && places.get(selected).is_some_and(|p| p.host.is_some()) =>
            {
                if let Some(place) = places.get(selected) {
                    self.forget_elsewhere(place);
                }
                return;
            }
            KeyCode::Char('x') => {
                if let Some(name) = names.get(selected).filter(|n| !n.is_empty()) {
                    let place = Place {
                        host: None,
                        name: name.clone(),
                        ..Default::default()
                    };
                    let archived = !self.session_exists(&place)
                        && persist::archived().iter().any(|a| a.name == *name);
                    let asleep = self.dormant_of(&place).is_some() || archived;
                    self.confirm_target = Some(name.clone());
                    // In the archive: that entry, not every one of the name.
                    self.confirm_archive = places
                        .get(selected)
                        .filter(|_| self.show_archive)
                        .and_then(|p| p.archive.clone());
                    self.mode = Mode::Confirm(if asleep {
                        Action::ForgetSession
                    } else {
                        Action::EndSession
                    });
                }
                return;
            }
            KeyCode::Char('s') => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::SaveHive,
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
                return;
            }
            KeyCode::Char('h') => {
                self.mode = Mode::Hives(0);
                return;
            }
            // The flag ⚑ on or off, the list stays open (#9291).
            KeyCode::Char('f') if !self.show_archive => {
                if let Some(place) = places.get(selected).cloned() {
                    self.toggle_keeper(&place);
                    // Keepers come first: the selection goes along.
                    if let Some(i) = self.session_items().0.iter().position(|p| *p == place) {
                        self.mode = Mode::Sessions(i);
                    }
                }
                return;
            }
            KeyCode::Char('r') => {
                if let Some(name) = names.get(selected).filter(|n| !n.is_empty()) {
                    self.prompt = Some(Prompt {
                        purpose: PromptFor::RenameSession(name.clone()),
                        text: name.clone(),
                    });
                    self.mode = Mode::Prompt;
                }
                return;
            }
            KeyCode::Char(c) => match items.iter().position(|item| item.key == c) {
                Some(i) => i,
                None => return,
            },
            _ => return,
        };
        // In the archive only its entries are picked, nothing starts anew.
        let in_archive = self.show_archive;
        if in_archive && places.get(pick).is_none() {
            return;
        }
        self.mode = Mode::Normal;
        self.show_archive = false;
        match places.get(pick) {
            Some(place) if in_archive && place.host.is_some() => self.revive_elsewhere(place),
            Some(place) if place.host.is_none() && place.name == protocol::session_name() => {}
            // Nothing runs there: ask for a name, as `n` does, instead of
            // starting the stand-in's "default" (#1362).
            Some(place)
                if place.name == protocol::DEFAULT_SESSION
                    && self
                        .empty_hosts()
                        .iter()
                        .any(|(host, _)| place.host.as_ref() == Some(host)) =>
            {
                self.ask_session_name(place.host.clone());
            }
            Some(place) => self.go_to(place),
            None if pick == places.len() => {
                self.new_session();
            }
            None => {}
        }
    }

    /// The hives menu: Enter or the digit brings a hive back, s saves the
    /// running sessions as a new one, u over the selected one, r renames,
    /// x deletes.
    fn hives_key(&mut self, key: KeyEvent, selected: usize) {
        let (names, _) = self.hive_items();
        let count = names.len().max(1);
        let selected = selected.min(count - 1);
        let chosen = names.get(selected).cloned();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Hives((selected + count - 1) % count);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Hives((selected + 1) % count);
            }
            KeyCode::Char('s') => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::SaveHive,
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
            }
            KeyCode::Char('u') => {
                if let Some(name) = chosen {
                    self.confirm_target = Some(name);
                    self.mode = Mode::Confirm(Action::OverwriteHive);
                }
            }
            KeyCode::Char('r') => {
                if let Some(name) = chosen {
                    self.prompt = Some(Prompt {
                        purpose: PromptFor::RenameHive(name.clone()),
                        text: name,
                    });
                    self.mode = Mode::Prompt;
                }
            }
            KeyCode::Char('x') => {
                if let Some(name) = chosen {
                    self.confirm_target = Some(name);
                    self.mode = Mode::Confirm(Action::DeleteHive);
                }
            }
            KeyCode::Char('w') => {
                if let Some(name) = chosen {
                    self.confirm_list = self.hive_switch_ends(&name);
                    self.confirm_target = Some(name);
                    self.mode = Mode::Confirm(Action::SwitchHive);
                }
            }
            KeyCode::Enter => {
                if let Some(name) = chosen {
                    self.mode = Mode::Normal;
                    self.restore_hive(&name);
                }
            }
            KeyCode::Char(c) => {
                if let Some(i) = c.to_digit(10)
                    && let Some(name) = names.get((i as usize + 9) % 10)
                {
                    let name = name.clone();
                    self.mode = Mode::Normal;
                    self.restore_hive(&name);
                }
            }
            _ => {}
        }
    }

    /// What switching to hive `name` would end, as the session lists know
    /// it now: running sessions of its machines that it does not have. The
    /// switch itself asks the machines again.
    fn hive_switch_ends(&self, name: &str) -> Vec<String> {
        let Ok(Some(hive)) = persist::load_hive(name) else {
            return Vec::new();
        };
        let machines: Vec<(bool, Vec<String>, String)> = crate::client::hive_machines(hive)
            .into_iter()
            .map(|m| {
                let here = crate::client::is_this_machine(&m);
                (here, m.sessions.keys().cloned().collect(), m.name)
            })
            .collect();
        let in_hive_here: Vec<String> = machines
            .iter()
            .filter(|m| m.0)
            .flat_map(|m| m.1.clone())
            .collect();
        let mut ends = Vec::new();
        let own = protocol::session_name();
        if !in_hive_here.contains(&own) {
            ends.push(format!("{own} (this one)"));
        }
        let places = self.places.lock_ok().clone();
        for session in places.local.iter().filter(|s| s.dormant.is_none()) {
            if !in_hive_here.contains(&session.name) {
                ends.push(session.name.clone());
            }
        }
        for (_, sessions, host) in machines.iter().filter(|m| !m.0) {
            if let Some((_, Ok(running))) = places.hosts.iter().find(|(h, _)| h == host) {
                for session in running.iter().filter(|s| s.dormant.is_none()) {
                    if !sessions.contains(&session.name) {
                        ends.push(format!("{host}: {}", session.name));
                    }
                }
            }
        }
        ends
    }

    /// Switches to hive `name`: brings it back, ends what is not in it,
    /// this session last, on a thread that says how it went.
    fn switch_hive(&mut self, name: &str) {
        let socket = self.socket.clone();
        let own = protocol::session_name();
        // This session's layout from here, as `save_hive` takes it.
        let layout = self.saved();
        let name = name.to_owned();
        self.flash = Some(format!("switching to hive {name}…"));
        thread::spawn(move || {
            let result = crate::client::hive_outsiders(&name).and_then(|outsiders| {
                let lines = crate::client::switch_hive(
                    &name,
                    &outsiders,
                    Some(&own),
                    Some((own.as_str(), layout)),
                )?;
                let ends_here = outsiders.iter().any(|(h, s)| h.is_none() && *s == own);
                Ok((lines, ends_here))
            });
            match result {
                Ok((lines, ends_here)) => {
                    let text = format!("hive {name}: {}", lines.join(" · "));
                    let _ = crate::client::request_at(&socket, Request::Flash { text });
                    // Its clients go on to a session of the hive.
                    if ends_here {
                        let _ = crate::client::kill_server_at(&socket);
                    }
                }
                Err(e) => {
                    let text = format!("not switched: {e:#}");
                    let _ = crate::client::request_at(&socket, Request::Flash { text });
                }
            }
        });
    }

    /// Brings hive `name` back on every machine in it, see
    /// `client::restore_hive`. Machines take a moment to answer, so it runs
    /// on a thread, which says how it went through the socket.
    fn restore_hive(&mut self, name: &str) {
        let socket = self.socket.clone();
        let name = name.to_owned();
        self.flash = Some(format!("bringing back hive {name}…"));
        thread::spawn(move || {
            let text = match crate::client::restore_hive(&name, None, None) {
                Ok(lines) => format!("hive {name}: {}", lines.join(" · ")),
                Err(e) => format!("not restored: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Saves every running session as hive `name`, here and on every known
    /// machine, this one from memory: asking its own socket would wait on
    /// itself. Asking the other machines takes a moment, so it happens on
    /// a thread, which says how it went through the socket.
    fn save_hive(&mut self, name: &str) {
        let own = (protocol::session_name(), self.saved());
        let socket = self.socket.clone();
        let name = name.to_owned();
        self.flash = Some(format!("saving hive {name}…"));
        thread::spawn(move || {
            let previous = persist::load_hive(&name).ok().flatten();
            let result = crate::client::snapshot_everywhere(
                Some((own.0.as_str(), own.1)),
                previous.as_ref(),
            )
            .and_then(|hive| {
                persist::write_hive(&name, &hive)?;
                // Every machine gets it, to bring back from anywhere.
                if name != persist::LAST {
                    crate::client::push_hive(&name, &hive);
                    persist::set_active_hive(Some(&name))?;
                }
                Ok(hive)
            });
            let text = match result {
                Ok(hive) => {
                    let elsewhere: usize = hive.machines.iter().map(|m| m.sessions.len()).sum();
                    format!(
                        "hive {name} saved: {} here, {elsewhere} on {} other machines",
                        hive.sessions.len(),
                        hive.machines.len()
                    )
                }
                Err(e) => format!("not saved: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Ends session `name`: this one like the quit menu does, another one
    /// through its socket. Either way it lands in the hive `last`.
    fn end_session(&mut self, name: &str) {
        if name == protocol::session_name() {
            self.quit = true;
            return;
        }
        match protocol::session_socket(name) {
            Ok(socket) => {
                // Waiting for it to go would hold up this session's loop.
                thread::spawn(move || crate::client::kill_server_at(&socket));
                self.flash = Some(format!("session {name} ended, ^B H brings it back"));
            }
            Err(e) => self.flash = Some(format!("not ended: {e:#}")),
        }
    }

    /// Renames this session: its socket and saved state move to the new
    /// name, the old socket name stays as a link for the panes' hooks.
    fn rename_session(&mut self, name: &str) -> std::result::Result<(), String> {
        if !protocol::valid_session_name(name) {
            return Err("session names use letters, digits, - and _".into());
        }
        if name == protocol::session_name() {
            return Ok(());
        }
        if std::env::var_os("IMKR_SOCKET").is_some() {
            return Err("a session on a socket from IMKR_SOCKET has no name to change".into());
        }
        let socket = protocol::session_socket(name).map_err(|e| e.to_string())?;
        if UnixStream::connect(&socket).is_ok() {
            return Err(format!("there is a session called {name} already"));
        }
        let old = self.socket.clone();
        std::fs::rename(&old, &socket).map_err(|e| format!("cannot rename the socket: {e}"))?;
        let _ = std::fs::rename(old.with_extension("log"), socket.with_extension("log"));
        if std::os::unix::fs::symlink(&socket, &old).is_ok() {
            self.old_sockets.push(old);
        }
        protocol::set_session_name(name);
        self.socket = socket;
        let state = persist::path().ok();
        if let (Some(from), Some(to)) = (&self.state_path, &state) {
            let _ = std::fs::rename(from, to);
            let _ = std::fs::rename(persist::scrollback_dir(from), persist::scrollback_dir(to));
        }
        self.state_path = state;
        self.last_saved.clear();
        Ok(())
    }

    /// Asks the server of session `old` to be called `name`.
    fn rename_other_session(&mut self, old: &str, name: &str) {
        let result = if old == protocol::session_name() {
            self.rename_session(name)
        } else {
            protocol::session_socket(old)
                .and_then(|socket| {
                    crate::client::request_at(
                        &socket,
                        Request::RenameSession {
                            name: name.to_owned(),
                        },
                    )
                })
                .map(|_| ())
                .map_err(|e| format!("{e:#}"))
        };
        self.flash = Some(match result {
            Ok(()) => format!("session {old} is now {name}"),
            Err(e) => format!("not renamed: {e}"),
        });
    }

    /// Opens the session list with this session selected.
    fn open_sessions(&mut self) {
        self.show_archive = false;
        let current = protocol::session_name();
        let selected = self
            .session_items()
            .0
            .iter()
            .position(|p| p.host.is_none() && p.name == current)
            .unwrap_or(0);
        self.mode = Mode::Sessions(selected);
    }

    /// Brings back `place`, archived on another machine: there if it
    /// answers, else it asks whether to start it here (#506).
    fn revive_elsewhere(&mut self, place: &Place) {
        let Some(host) = place.host.clone() else {
            return;
        };
        let answers = self
            .places
            .lock()
            .unwrap()
            .hosts
            .iter()
            .any(|(h, sessions)| *h == host && sessions.is_ok());
        if !answers {
            self.confirm_target = Some(format!("{host}:{}", place.name));
            self.mode = Mode::Confirm(Action::StartArchivedHere);
            return;
        }
        let socket = self.socket.clone();
        let (name, target) = (place.name.clone(), place.target());
        self.flash = Some(format!("bringing {name} back on {host} …"));
        thread::spawn(move || {
            let request = match crate::client::remote_output(&host, &["revive", &name], "") {
                Ok(_) => {
                    let _ = persist::drop_from_replica(&host, &name);
                    Request::Go { target }
                }
                Err(e) => Request::Flash {
                    text: format!("{name} cannot come back on {host}: {e:#}"),
                },
            };
            let _ = crate::client::request_at(&socket, request);
        });
    }

    /// Starts here the archived session `host:name` of a machine that does
    /// not answer, from the layout kept of its archive.
    fn start_archived_here(&mut self, target: &str) {
        let Some((host, name)) = target.split_once(':') else {
            return;
        };
        let entry = persist::replicas()
            .into_iter()
            .find(|r| r.host == host)
            .and_then(|r| r.sessions.into_iter().find(|a| a.name == name));
        let Some(entry) = entry else {
            self.flash = Some(format!("{name} is no longer in the archive of {host}"));
            return;
        };
        let here = Place {
            host: None,
            name: name.to_owned(),
            ..Default::default()
        };
        if self.session_exists(&here) || persist::archived().iter().any(|a| a.name == name) {
            self.flash = Some(format!("a session {name} is here already, rename it first"));
            return;
        }
        let socket = self.socket.clone();
        let (host, name) = (host.to_owned(), name.to_owned());
        self.flash = Some(format!("starting {name} here …"));
        thread::spawn(move || {
            let taken = entry.clone();
            let request = match crate::client::start_from(&name, entry.layout) {
                Ok(_) => {
                    // Its machine drops it from its archive once it answers.
                    let _ = persist::note_taken(&host, &taken);
                    let _ = persist::drop_from_replica(&host, &name);
                    Request::Go { target: name }
                }
                Err(e) => Request::Flash {
                    // Names the session and why, see `client::restore_sessions`.
                    text: format!("{e:#}"),
                },
            };
            let _ = crate::client::request_at(&socket, request);
        });
    }

    /// Forgets `place`, archived on another machine, there; that machine
    /// has to answer.
    fn forget_elsewhere(&mut self, place: &Place) {
        let Some(host) = place.host.clone() else {
            return;
        };
        let socket = self.socket.clone();
        let name = place.name.clone();
        self.flash = Some(format!("forgetting {name} on {host} …"));
        thread::spawn(move || {
            let text = match crate::client::remote_output(&host, &["forget", &name], "") {
                Ok(_) => {
                    let _ = persist::drop_from_replica(&host, &name);
                    format!("{name} forgotten on {host}")
                }
                Err(e) => format!("{name} stays: {host} does not answer ({e:#})"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// `f` in the session list: marks session `place` as a keeper's, or
    /// takes the mark off (`imkr keeper --mark|--unmark`); on another
    /// machine through ssh, in the background.
    fn toggle_keeper(&mut self, place: &Place) {
        let places = self.places.lock_ok().clone();
        let mark = !self.keeper_places(&places).contains(place);
        let said = move |name: &str| match mark {
            true => format!("{} {name} is marked as a keeper", crate::keeper::MARK),
            false => format!("{name} is no keeper any more"),
        };
        if self.dormant_of(place).is_some() {
            self.flash = Some(format!("{} does not run", place.name));
            return;
        }
        let Some(host) = place.host.clone() else {
            if place.name == protocol::session_name() {
                self.keeper = mark;
            } else {
                let sent = protocol::session_socket(&place.name)
                    .map_err(|e| format!("{e:#}"))
                    .and_then(|socket| {
                        crate::client::request_at(&socket, Request::Keeper { mark })
                            .map_err(|e| format!("{e:#}"))
                    });
                if let Err(e) = sent {
                    self.flash = Some(format!("{}: {e}", place.name));
                    return;
                }
                // Shown at once, not after the next look around.
                if let Some(info) = self
                    .places
                    .lock()
                    .unwrap()
                    .local
                    .iter_mut()
                    .find(|s| s.name == place.name)
                {
                    info.keeper = mark;
                }
            }
            self.flash = Some(said(&place.name));
            return;
        };
        let socket = self.socket.clone();
        let name = place.name.clone();
        let flag = if mark { "--mark" } else { "--unmark" };
        self.flash = Some(format!("{flag} {name} on {host} …"));
        thread::spawn(move || {
            let text = match crate::client::remote_output(&host, &["keeper", flag, &name], "") {
                Ok(_) => format!("{} on {host}", said(&name)),
                Err(e) => format!("{name} on {host}: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Sends the active client to `place`, on this machine or another.
    fn go_to(&mut self, place: &Place) {
        if let Some(id) = &place.archive {
            self.revive_archived(place, id);
            return;
        }
        if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
            self.flash =
                Some("this terminal's imkr is too old for other machines, reattach".into());
            return;
        }
        // A session closed on purpose comes back from the hive `last` first,
        // an older one from the archive; a stopped one brings its layout
        // back by itself when it starts.
        let archived = place.host.is_none()
            && !self.session_exists(place)
            && persist::archived().iter().any(|a| a.name == place.name);
        if archived || self.dormant_of(place).as_deref() == Some("closed") {
            match place.host.clone() {
                None => {
                    if let Err(e) = persist::revive(&place.name) {
                        self.flash = Some(format!("{} cannot come back: {e:#}", place.name));
                        return;
                    }
                }
                Some(host) => {
                    let socket = self.socket.clone();
                    let (name, target) = (place.name.clone(), place.target());
                    self.flash = Some(format!("bringing {name} back on {host} …"));
                    thread::spawn(move || {
                        let request =
                            match crate::client::remote_output(&host, &["revive", &name], "") {
                                Ok(_) => Request::Go { target },
                                Err(e) => Request::Flash {
                                    text: format!("{name} cannot come back: {e:#}"),
                                },
                            };
                        let _ = crate::client::request_at(&socket, request);
                    });
                    return;
                }
            }
        }
        self.switch_session(place.target());
    }

    /// Brings the entry `id` of this machine's archive back and goes there:
    /// under its name, or with a number when a session has that name now —
    /// it never takes another's place (#10630).
    fn revive_archived(&mut self, place: &Place, id: &str) {
        let wanted = Place {
            archive: None,
            ..place.clone()
        };
        let name = self.free_session_name(&wanted);
        if let Err(e) = persist::revive_archived(id, &name) {
            self.flash = Some(format!("{} cannot come back: {e:#}", place.name));
            return;
        }
        if name != place.name {
            self.flash = Some(format!(
                "a session {} is here already: the archived one comes back as {name}",
                place.name
            ));
        }
        self.switch_session(name);
    }

    /// The session info of `place` as this server last heard of it.
    fn session_info(&self, place: &Place) -> Option<protocol::SessionInfo> {
        let find =
            |infos: &[protocol::SessionInfo]| infos.iter().find(|s| s.name == place.name).cloned();
        match &place.host {
            None => find(&self.places.lock_ok().local),
            Some(host) => {
                if let Some(origin) = self.origin.as_ref().filter(|o| o.host == *host)
                    && let Some(info) = find(&origin.infos)
                {
                    return Some(info);
                }
                self.known_hosts()
                    .into_iter()
                    .find(|(h, _)| h == host)
                    .and_then(|(_, sessions)| find(&sessions.ok()?))
            }
        }
    }

    /// The session an address names, as a place in the lists here, also on
    /// another machine (#9621); see `by_place_from`.
    fn by_place(&self, by: &str, host: Option<&str>) -> Option<Place> {
        let own = self.own_name();
        by_place_from(by, host, |m| {
            m == protocol::machine_name() || m == protocol::hostname() || m == own
        })
    }

    /// A machine's name for a line in a list: the host as the lists know
    /// it, or this machine as the user knows it.
    fn machine_word(&self, host: Option<&str>) -> String {
        host.map_or_else(|| self.own_name(), str::to_owned)
    }

    /// `by laptop:imker/0`, without this machine's name when it is this
    /// one, and said to be gone when the orchestrator is not there any
    /// more (#9087).
    fn by_label(by: &str, boss: &Boss) -> String {
        let short = by
            .strip_prefix(&format!("{}:", protocol::machine_name()))
            .unwrap_or(by);
        match boss {
            Boss::Gone => format!("by {short} — gone"),
            _ => format!("by {short}"),
        }
    }

    /// Looks `boss` up once per address, for a list that asks about the
    /// same orchestrator in every row and is drawn every frame.
    fn boss_map<'a>(&self, addresses: impl Iterator<Item = &'a str>) -> HashMap<String, Boss> {
        let mut map: HashMap<String, Boss> = HashMap::new();
        for by in addresses {
            if !map.contains_key(by) {
                map.insert(by.to_owned(), self.boss(by));
            }
        }
        map
    }

    /// Whether the session that had `by` started it is still there
    /// (#9087). A session is never ended over this — the mark only says
    /// that nobody is waiting for its work any more.
    fn boss(&self, by: &str) -> Boss {
        let Ok((machine, session, who)) = crate::cli::parse_address(by) else {
            return Boss::Unknown;
        };
        let place = Place {
            host: machine,
            name: session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned()),
            ..Default::default()
        };
        let named = |name: Option<String>| name.is_some_and(|name| name.eq_ignore_ascii_case(&who));
        // This session answers for itself: its panes are right here.
        if place.host.is_none() && place.name == protocol::session_name() {
            let here = who
                .parse::<PaneId>()
                .is_ok_and(|id| self.panes.contains_key(&id))
                || self
                    .panes
                    .values()
                    .any(|p| named(p.name.clone().or_else(|| p.program())));
            return if here {
                Boss::Running(place)
            } else {
                Boss::Gone
            };
        }
        match &place.host {
            // Nothing asked yet is not the same as nothing running.
            None if !self.places.lock_ok().polled => return Boss::Unknown,
            None => {}
            // A machine that does not answer keeps its sessions to itself.
            Some(host) => {
                let answers = self
                    .known_hosts()
                    .into_iter()
                    .any(|(h, sessions)| h == *host && sessions.is_ok())
                    || self
                        .origin
                        .as_ref()
                        .is_some_and(|o| o.host == *host && !o.infos.is_empty());
                if !answers {
                    return Boss::Unknown;
                }
            }
        }
        let Some(info) = self.session_info(&place) else {
            return Boss::Gone;
        };
        if info.dormant.is_some() {
            return Boss::Gone;
        }
        // Versions before list no panes at all: that the session runs is
        // everything they say, and it is enough not to call it gone.
        if info.all_panes.is_empty() {
            return Boss::Running(place);
        }
        let there = info
            .all_panes
            .iter()
            .any(|p| p.pane.to_string() == who || p.program.eq_ignore_ascii_case(&who));
        if there {
            Boss::Running(place)
        } else {
            Boss::Gone
        }
    }

    /// `stopped` or `closed` when session `place` does not run.
    fn dormant_of(&self, place: &Place) -> Option<String> {
        self.session_info(place)?.dormant
    }

    /// Sends the active client on to session `name`; it starts it if
    /// needed. The other clients stay.
    fn switch_session(&mut self, name: String) {
        let Some(id) = self.active else {
            return;
        };
        if let Some(mut client) = self.take_client(id) {
            let _ = client.send(&ServerMsg::Switch(name));
            self.fit_screen(false);
        }
    }

    /// Typing filters, arrows or Ctrl-N/P move, Enter goes to the pane.
    fn picker_key(&mut self, key: KeyEvent) {
        let Some(picker) = &mut self.picker else {
            self.mode = Mode::Normal;
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.picker = None;
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => {
                let selected = picker.selected;
                let found = self.found().into_iter().nth(selected);
                self.picker = None;
                self.mode = Mode::Normal;
                if let Some(found) = found {
                    self.go(found.go);
                }
            }
            KeyCode::Down | KeyCode::Tab => picker.selected += 1,
            KeyCode::Char('n' | 'j') if ctrl => picker.selected += 1,
            KeyCode::Up | KeyCode::BackTab => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Char('p' | 'k') if ctrl => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Char('u' | 'w') if ctrl => {
                picker.query.clear();
                picker.selected = 0;
            }
            KeyCode::Backspace => {
                picker.query.pop();
                picker.selected = 0;
            }
            KeyCode::Char(c) if !ctrl => {
                picker.query.push(c);
                picker.selected = 0;
            }
            _ => {}
        }
        // Keep the selection on an entry.
        if self.picker.is_some() {
            let count = self.found().len();
            if let Some(picker) = &mut self.picker {
                picker.selected = picker.selected.min(count.saturating_sub(1));
            }
        }
    }

    /// What the picker shows for its query: the panes, or with `global`
    /// everything there is to go to, words in any order.
    fn found(&self) -> Vec<Found> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let panes = self.picker_entries(&picker.query).into_iter().map(|entry| {
            let state = entry
                .state
                .map(|s| format!("  {} {}", s.symbol(), s.name()))
                .unwrap_or_default();
            Found {
                kind: if picker.global { "pane" } else { "" },
                label: format!(
                    "{} {} › {}{state}",
                    entry.workspace,
                    self.window_name_of(entry.pane).unwrap_or_default(),
                    entry.label
                ),
                hint: format!("pane {} · {}", entry.pane, entry.dir),
                style: entry.state.map(state_style).unwrap_or_default(),
                go: Go::Pane(entry.pane),
            }
        });
        if !picker.global {
            return panes.collect();
        }
        let mut all: Vec<Found> = Vec::new();
        for n in self.workspaces() {
            if let Some(ws) = self.workspace_ref(n) {
                all.push(Found {
                    kind: "window",
                    label: tab_label(n, ws).trim().to_owned(),
                    hint: format!("{} panes", ws.panes().len()),
                    style: Style::new().fg(theme::current().blue),
                    go: Go::Window(n),
                });
            }
        }
        let (places, items) = self.session_items();
        let current = protocol::session_name();
        for (place, item) in places.into_iter().zip(items) {
            if item.apart || (place.host.is_none() && place.name == current) {
                continue;
            }
            all.push(Found {
                kind: "session",
                label: item.title,
                hint: item.hint,
                style: Style::new().fg(theme::current().magenta),
                go: Go::Place(place),
            });
        }
        let (agents, items) = self.agent_choices();
        for (at, item) in agents.into_iter().zip(items) {
            if let AgentAt::Other(i) = at {
                all.push(Found {
                    kind: "agent",
                    label: item.title,
                    hint: item.hint,
                    style: item.color.map(|c| Style::new().fg(c)).unwrap_or_default(),
                    go: Go::Agent(i),
                });
            }
        }
        for plugin in self.plugins.lock_ok().iter() {
            all.push(Found {
                kind: "plugin",
                label: plugin.title().to_owned(),
                hint: plugin.key.map(|k| format!("^B p {k}")).unwrap_or_default(),
                style: Style::new().fg(theme::current().magenta),
                go: Go::Plugin(plugin.name.clone()),
            });
        }
        for (i, mark) in self.marks.iter().enumerate() {
            all.push(Found {
                kind: "mark",
                label: mark.label.clone(),
                hint: format!("Alt+{} · {}", i + 1, mark.session),
                style: Style::new().fg(theme::current().magenta),
                go: Go::Mark(i),
            });
        }
        for hive in &picker.hives {
            let mut sessions = hive.sessions.clone();
            sessions.extend(hive.elsewhere.iter().cloned());
            all.push(Found {
                kind: "hive",
                label: hive.name.clone(),
                hint: format!("bring back {}", sessions.join(", ")),
                style: Style::new().fg(theme::current().orange),
                go: Go::Hive(hive.name.clone()),
            });
        }
        for binding in bindings::BINDINGS {
            // Keys for one command each; ranges like 1-9 are not one.
            let [(_, command)] = binding.keys else {
                continue;
            };
            if *command == Command::Search {
                continue;
            }
            let path = binding.group.menu().path();
            let keys = if path.is_empty() {
                format!("^B {}", binding.label)
            } else {
                format!("^B {path} {}", binding.label)
            };
            all.push(Found {
                kind: "command",
                label: binding.description.trim_end_matches('…').to_owned(),
                hint: keys,
                style: Style::new().fg(theme::current().cyan),
                go: Go::Command(*command),
            });
        }
        let words: Vec<String> = picker
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        all.retain(|found| {
            let haystack = format!("{} {} {}", found.kind, found.label, found.hint).to_lowercase();
            words.iter().all(|w| haystack.contains(w))
        });
        panes.chain(all).collect()
    }

    /// Goes where a found thing is, or does it.
    fn go(&mut self, go: Go) {
        match go {
            Go::Pane(id) => self.reveal(id),
            Go::Window(n) => self.switch_workspace(n),
            Go::Place(place) => self.go_to(&place),
            Go::Agent(i) => self.go_to_other_agent(i),
            Go::Plugin(name) => {
                let plugin = self
                    .plugins
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|p| p.name == name)
                    .cloned();
                if let Some(plugin) = plugin {
                    self.run_plugin(&plugin);
                }
            }
            Go::Hive(name) => self.restore_hive(&name),
            Go::Mark(i) => self.jump_to_mark(i),
            Go::Command(command) => {
                if let Err(e) = self.run_command(command) {
                    self.flash = Some(format!("{e:#}"));
                }
            }
        }
    }

    /// The picker in the middle of the screen.
    fn draw_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = &self.picker else { return };
        let entries = self.found();
        let accent = theme::current().accent;
        let dim = Style::new().add_modifier(Modifier::DIM);
        let width = area.width.saturating_sub(4).min(90);
        let rows = usize::from(area.height.saturating_sub(8)).max(3);
        let inner_width = usize::from(width.saturating_sub(6));

        let mut lines = vec![
            Line::from(vec![
                Span::styled("› ", Style::new().fg(accent).add_modifier(Modifier::BOLD)),
                Span::raw(picker.query.clone()),
            ]),
            Line::default(),
        ];
        // Scroll the list so the selection stays visible.
        let first = picker.selected.saturating_sub(rows - 1);
        for (i, entry) in entries.iter().enumerate().skip(first).take(rows) {
            let kind = if entry.kind.is_empty() {
                String::new()
            } else {
                format!("{:<8}", entry.kind)
            };
            let label: String = entry
                .label
                .chars()
                .take(inner_width.saturating_sub(kind.chars().count() + 2))
                .collect();
            let used = kind.chars().count() + label.chars().count() + 2;
            let hint = shorten(&entry.hint, inner_width.saturating_sub(used));
            let pad = inner_width.saturating_sub(used + hint.chars().count());
            let mut line = Line::from(vec![
                Span::styled(kind, dim),
                Span::styled(label, entry.style),
                Span::raw("  "),
                Span::raw(" ".repeat(pad)),
                Span::styled(hint, dim),
            ]);
            if i == picker.selected {
                line = line.patch_style(Style::new().bg(theme::current().subtle));
            }
            lines.push(line);
        }
        if entries.is_empty() {
            lines.push(Line::styled(
                if picker.global {
                    "nothing matches"
                } else {
                    "no pane matches"
                },
                dim,
            ));
        }
        lines.push(Line::default());
        lines.push(Line::styled(
            "type to filter · ↑↓ choose · Enter go · Esc cancel",
            dim,
        ));

        let popup = centered(area, width, lines.len() as u16 + 2);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(accent))
            .title(Span::styled(
                if picker.global {
                    format!(" Search · {} ", entries.len())
                } else {
                    format!(" Go to pane · {} ", entries.len())
                },
                Style::new().fg(accent).add_modifier(Modifier::BOLD),
            ))
            .padding(Padding::horizontal(2));
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(Paragraph::new(lines).block(block), popup);
        let x = inner.x + 2 + picker.query.chars().count() as u16;
        frame.set_cursor_position(Position::new(
            x.min(inner.right().saturating_sub(1)),
            inner.y,
        ));
    }

    fn sidebar_focused(&self) -> bool {
        matches!(self.mode, Mode::Sidebar(_))
    }

    /// Gives the sidebar the keyboard, with the row of the focused pane's
    /// agent, or else the active workspace, selected.
    fn focus_sidebar(&mut self) {
        let targets = sidebar::targets(&self.sidebar_data());
        let selected = targets
            .iter()
            .position(|t| *t == sidebar::Target::Pane(self.ws.focus))
            .or_else(|| {
                targets
                    .iter()
                    .position(|t| *t == sidebar::Target::Workspace(self.workspace))
            })
            .unwrap_or(0);
        self.mode = Mode::Sidebar(selected);
    }

    /// The sidebar with the keyboard: j/k move, Enter goes there, r names
    /// the row's workspace or pane, x closes the row's pane, Esc leaves. In
    /// the file tree Enter opens a folder or a file, h closes the folder, f
    /// jumps there.
    fn sidebar_key(&mut self, key: KeyEvent, selected: usize) {
        let targets = sidebar::targets(&self.sidebar_data());
        if targets.is_empty() {
            self.mode = Mode::Normal;
            return;
        }
        let selected = selected.min(targets.len() - 1);
        let target = targets[selected];
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'e') => self.mode = Mode::Normal,
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Sidebar((selected + 1) % targets.len());
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                self.mode = Mode::Sidebar((selected + targets.len() - 1) % targets.len());
            }
            KeyCode::Char('g') | KeyCode::Home => self.mode = Mode::Sidebar(0),
            KeyCode::Char('G') | KeyCode::End => self.mode = Mode::Sidebar(targets.len() - 1),
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                self.mode = Mode::Normal;
                match target {
                    sidebar::Target::Workspace(n) => self.switch_workspace(n),
                    sidebar::Target::Session(i) => self.go_to_row(i),
                    sidebar::Target::Popup(i) => self.toggle_popup_at(i),
                    sidebar::Target::OtherAgent(i) => self.go_to_other_agent(i),
                    sidebar::Target::Pane(id) => self.reveal(id),
                    sidebar::Target::Change(i) => self.open_change(i, false),
                    sidebar::Target::File(i) => {
                        if self.open_file(i) {
                            self.mode = Mode::Sidebar(selected);
                        }
                    }
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if let sidebar::Target::File(i) = target
                    && let Some(to) = self.files.collapse(i)
                {
                    let row = targets
                        .iter()
                        .position(|t| *t == sidebar::Target::File(to))
                        .unwrap_or(selected);
                    self.mode = Mode::Sidebar(row);
                }
            }
            KeyCode::Char('f') => {
                if let Some(row) = targets
                    .iter()
                    .position(|t| matches!(t, sidebar::Target::File(_)))
                {
                    self.mode = Mode::Sidebar(row);
                }
            }
            KeyCode::Char('o') => {
                if let sidebar::Target::Change(i) = target {
                    self.mode = Mode::Normal;
                    self.open_change(i, true);
                }
            }
            KeyCode::Char('r') => match target {
                sidebar::Target::Workspace(n) => self.start_prompt(RenameTarget::Workspace(n)),
                sidebar::Target::Pane(id) => self.start_prompt(RenameTarget::Pane(id)),
                sidebar::Target::Change(_)
                | sidebar::Target::File(_)
                | sidebar::Target::Session(_)
                | sidebar::Target::Popup(_)
                | sidebar::Target::OtherAgent(_) => {}
            },
            KeyCode::Char('x') => match target {
                sidebar::Target::Pane(id) => self.mode = Mode::Confirm(Action::ClosePane(id)),
                sidebar::Target::Popup(i) => {
                    let name = self
                        .popup_entries()
                        .into_iter()
                        .nth(i)
                        .map(|(name, _)| name);
                    if let Some(popup) = name.and_then(|name| self.popups.get(&name)) {
                        self.mode = Mode::Confirm(Action::ClosePane(popup.pane));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Opens the name prompt for `target`, filled with its current name.
    fn start_prompt(&mut self, target: RenameTarget) {
        let text = self.name_of(target).unwrap_or_default();
        self.prompt = Some(Prompt {
            purpose: PromptFor::Rename(target),
            text,
        });
        self.mode = Mode::Prompt;
    }

    fn name_of(&self, target: RenameTarget) -> Option<String> {
        match target {
            RenameTarget::Pane(id) => self.panes.get(&id)?.name.clone(),
            RenameTarget::Workspace(n) => self.workspace_ref(n)?.name.clone(),
        }
    }

    fn workspace_ref(&self, n: u8) -> Option<&Workspace> {
        if n == self.workspace {
            Some(&self.ws)
        } else {
            self.hidden.get(&n)
        }
    }

    /// Typing a name: Enter saves it, an empty name clears it, Esc cancels.
    fn prompt_key(&mut self, key: KeyEvent) {
        if self.dir_key(key) {
            return;
        }
        let Some(prompt) = &mut self.prompt else {
            self.mode = Mode::Normal;
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                let searching = matches!(prompt.purpose, PromptFor::Search { .. });
                let noting = prompt.purpose == PromptFor::ReviewNote;
                let purpose = self.prompt.take().map(|p| p.purpose);
                self.mode = if searching {
                    Mode::Copy
                } else if noting {
                    Mode::Review
                } else {
                    Mode::Normal
                };
                if let Some(PromptFor::NewWindow { pane, back, .. }) = purpose {
                    self.cancel_new_window(pane, back);
                }
            }
            KeyCode::Enter => {
                let Prompt { purpose, text } = self.prompt.take().expect("checked above");
                self.mode = Mode::Normal;
                match purpose {
                    PromptFor::NewWindow { window, .. } => {
                        let name = Some(text).filter(|t| !t.trim().is_empty());
                        if let Err(e) = self.rename(RenameTarget::Workspace(window), name) {
                            self.flash = Some(e);
                        }
                    }
                    PromptFor::Rename(target) => {
                        let name = Some(text).filter(|t| !t.trim().is_empty());
                        if let Err(e) = self.rename(target, name) {
                            self.flash = Some(e);
                        }
                    }
                    PromptFor::RenameSession(old) => {
                        self.mode = Mode::Normal;
                        self.rename_other_session(&old, text.trim());
                    }
                    PromptFor::MoveWindow(n) => {
                        if let Err(e) = self.move_window(n, text.trim()) {
                            self.flash = Some(e);
                        }
                    }
                    PromptFor::Worktree => {
                        if let Err(e) = self.worktree_window(text.trim(), &[], None, false) {
                            self.flash = Some(e);
                        }
                    }
                    PromptFor::SaveLayout => {
                        if let Err(e) = self.layout(text.trim(), true) {
                            self.flash = Some(e);
                        }
                    }
                    PromptFor::ReviewNote => {
                        self.mode = Mode::Review;
                        if let Some(review) = &mut self.review
                            && let Some(line) = review.lines.get(review.cursor)
                        {
                            review.notes.retain(|n| !n.is_on(line));
                            if !text.trim().is_empty() {
                                let note = crate::review::Note::on(line, text.trim().to_owned());
                                review.notes.push(note);
                            }
                        }
                    }
                    PromptFor::SessionDir(place, start) => {
                        let dir = text.trim();
                        let dir = if dir.is_empty() { "~" } else { dir };
                        let start_keeper = start == NewStart::Keeper;
                        let mut template = match start {
                            NewStart::Template(template) => template,
                            // One shell, in that directory.
                            _ => crate::template::Template {
                                windows: vec![crate::template::Window::default()],
                                ..Default::default()
                            },
                        };
                        template.root = Some(dir.to_owned());
                        if start_keeper {
                            self.start_keeper(place, dir);
                        } else {
                            self.start_from_template(place, &template);
                        }
                    }
                    PromptFor::NewSession(host) => {
                        let name = text.trim().to_owned();
                        if protocol::valid_session_name(&name) {
                            self.choose_template(Place {
                                host,
                                name,
                                ..Default::default()
                            });
                        } else {
                            self.flash = Some("session names use letters, digits, - and _".into());
                        }
                    }
                    PromptFor::SaveHive => {
                        let name = text.trim().to_owned();
                        if !protocol::valid_session_name(&name) {
                            self.flash = Some("hive names use letters, digits, - and _".into());
                        } else if persist::hive_infos().iter().any(|h| h.name == name) {
                            // Saving over a hive is what u is for, confirmed.
                            self.confirm_target = Some(name);
                            self.mode = Mode::Confirm(Action::OverwriteHive);
                        } else {
                            self.save_hive(&name);
                        }
                    }
                    PromptFor::RenameHive(old) => {
                        let name = text.trim();
                        self.flash = Some(match persist::rename_hive(&old, name) {
                            Ok(()) => format!("hive {old} is now {name}"),
                            Err(e) => format!("not renamed: {e:#}"),
                        });
                    }
                    PromptFor::Search { forward } => {
                        self.mode = Mode::Copy;
                        if !text.is_empty() {
                            self.search = Some((text, forward));
                            self.search_next(false);
                        }
                    }
                }
            }
            KeyCode::Char('w') if ctrl && matches!(prompt.purpose, PromptFor::SessionDir(..)) => {
                // Back to the directory above, as Ctrl+W does for a word.
                let trimmed = prompt.text.trim_end_matches('/');
                let cut = trimmed.rfind('/').map_or(0, |i| i + 1);
                prompt.text.truncate(cut);
            }
            KeyCode::Char(c)
                if !ctrl
                    && matches!(prompt.purpose, PromptFor::SessionDir(..))
                    && prompt.text.len() < MAX_PATH =>
            {
                prompt.text.push(c);
            }
            KeyCode::Backspace if ctrl => prompt.text.clear(),
            KeyCode::Char('u' | 'w') if ctrl => prompt.text.clear(),
            KeyCode::Backspace => {
                prompt.text.pop();
            }
            KeyCode::Char(c) if !ctrl && prompt.text.chars().count() < MAX_NAME => {
                prompt.text.push(c);
            }
            _ => {}
        }
    }

    /// Names a pane or a workspace, or clears the name with `None`.
    fn rename(&mut self, target: RenameTarget, name: Option<String>) -> Reply {
        let name = name
            .map(|n| {
                n.chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_NAME)
                    .collect::<String>()
            })
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty());
        match target {
            RenameTarget::Pane(id) => {
                let pane = self.panes.get_mut(&id).ok_or(format!("no pane {id}"))?;
                pane.name = name.clone();
            }
            RenameTarget::Workspace(n) => {
                let ws = if n == self.workspace {
                    &mut self.ws
                } else {
                    self.hidden.get_mut(&n).ok_or(format!("no window {n}"))?
                };
                ws.name = name.clone();
            }
        }
        Ok(serde_json::json!({ "name": name }))
    }

    /// Whether images are shown: an attached client whose terminal can, and
    /// the setting on.
    fn graphics_enabled(&self) -> bool {
        self.config.images && self.graphics_caps().is_some()
    }

    /// What the first client that shows images can do. Programs are told
    /// its cell size, the others may scale a little differently.
    fn graphics_caps(&self) -> Option<Caps> {
        self.clients
            .iter()
            .map(|c| &c.caps)
            .find(|c| c.graphics)
            .cloned()
    }

    /// Tells every pane whether to handle images and the cell size, and
    /// writes the answers to programs' graphics queries.
    fn sync_graphics(&mut self) {
        let enabled = self.graphics_enabled();
        let caps = self.graphics_caps().unwrap_or_default();
        let cell = (caps.cell_width, caps.cell_height);
        for pane in self.panes.values_mut() {
            let replies = {
                let mut g = pane.graphics.lock_ok();
                g.enabled = enabled;
                g.cell = cell;
                std::mem::take(&mut g.replies)
            };
            for reply in replies {
                let _ = pane.write(&reply);
            }
        }
    }

    /// What every client that shows images needs after a frame: the new
    /// image data, every image with `resend`, and where the images go, see
    /// `placements`. Images show only in panes nothing is drawn over.
    fn image_state(&self, enabled: bool, resend: bool) -> (Vec<u8>, Placements) {
        let mut out = Vec::new();
        for pane in self.panes.values() {
            let mut g = pane.graphics.lock_ok();
            if enabled && resend {
                g.resend();
            }
            for command in g.outbox.drain(..) {
                if enabled {
                    out.extend_from_slice(&command);
                }
            }
        }

        (out, self.image_places(enabled))
    }

    /// Where the images of the shown window go, see `image_state`.
    fn image_places(&self, enabled: bool) -> Placements {
        let mut wanted: Placements = HashMap::new();
        // Nothing may be drawn over them, a popup included.
        let quiet = matches!(self.mode, Mode::Normal | Mode::Repeat(..) | Mode::Copy)
            && self.shown_popup().is_none();
        if enabled && quiet {
            let rects = self.rects_of(&self.ws);
            for (i, &(id, rect)) in rects.iter().enumerate() {
                // Anything drawn later, i.e. a floating pane, hides it.
                if rects[i + 1..].iter().any(|(_, r)| r.intersects(rect)) {
                    continue;
                }
                let Some(pane) = self.panes.get(&id) else {
                    continue;
                };
                let inner = pane_inner(rect);
                let top = (pane.history_len() - pane.scroll_offset()) as i64;
                let placements = pane.graphics.lock_ok().placements.clone();
                for p in placements {
                    let row = p.row as i64 - top;
                    let fits = row >= 0
                        && row + i64::from(p.rows) <= i64::from(inner.height)
                        && p.col + p.cols <= inner.width;
                    if fits {
                        let at = (inner.x + p.col, inner.y + row as u16, p.cols, p.rows);
                        wanted.insert((p.image, p.id), at);
                    }
                }
            }
        }
        wanted
    }

    /// `imkr · 2 api · claude`: the workspace, then the focused pane.
    fn window_title_text(&self) -> String {
        let ws = match &self.ws.name {
            Some(name) => format!("{} {name}", self.workspace),
            None => self.workspace.to_string(),
        };
        let pane = self
            .panes
            .get(&self.ws.focus)
            .and_then(|p| p.name.clone().or_else(|| p.program()))
            .unwrap_or_default();
        if self.keeper {
            // Which terminal window is the one to talk to (#9133).
            return format!(
                "imkr {} {} · {ws} · {pane}",
                crate::keeper::MARK,
                protocol::session_name()
            );
        }
        format!("imkr · {ws} · {pane}")
    }

    /// Moves window `n` with its running panes to session `to`, started
    /// if needed. The processes go on there, untouched: their ptys are
    /// passed over the session's socket.
    fn move_window(&mut self, n: u8, to: &str) -> Reply {
        if !self.workspace_exists(n) {
            return Err(format!("no window {n}"));
        }
        if !protocol::valid_session_name(to) {
            return Err(format!(
                "{to:?} is no session name: letters, digits, - and _ only"
            ));
        }
        if to == protocol::session_name() {
            return Err(format!("window {n} is in session {to} already"));
        }
        let socket = protocol::session_socket(to).map_err(|e| format!("{e:#}"))?;
        let (stream, fresh) = match UnixStream::connect(&socket) {
            Ok(stream) => (stream, false),
            Err(_) => (
                crate::client::start_server(&socket, Some(to)).map_err(|e| format!("{e:#}"))?,
                true,
            ),
        };
        let ws = if n == self.workspace {
            self.ws.clone()
        } else {
            self.hidden[&n].clone()
        };
        let ids = ws.panes();

        // Nothing may be read from the ptys here anymore: what comes next
        // is the other session's to read.
        for id in &ids {
            if let Some(pane) = self.panes.get_mut(id) {
                pane.stop_reading();
            }
        }
        let mut panes = BTreeMap::new();
        let mut fds = Vec::new();
        for id in &ids {
            let handed = self.panes.get(id).and_then(|pane| {
                let mut handed = pane.handover()?;
                fds.push(handed.fd);
                handed.fd = (fds.len() - 1) as RawFd;
                Some(upgrade::MovedPane {
                    pane: handed,
                    name: pane.name.clone(),
                    session: pane.session.clone(),
                    notes: pane.notes.clone(),
                })
            });
            match handed {
                Some(handed) => {
                    panes.insert(*id, handed);
                }
                None => {
                    self.read_on(&ids);
                    return Err(format!("pane {id} cannot be moved"));
                }
            }
        }
        let window = upgrade::MovedWindow {
            number: n,
            workspace: ws,
            panes,
            fresh,
        };
        let sent = (|| -> Result<serde_json::Value> {
            let mut stream = stream;
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            ClientMsg::Move(serde_json::to_vec(&window)?).write_to(&mut stream)?;
            crate::fdpass::send(&stream, &fds)?;
            loop {
                match ServerMsg::read_from(&mut stream)? {
                    Some(ServerMsg::Reply(Ok(value))) => return Ok(value),
                    Some(ServerMsg::Reply(Err(message))) => anyhow::bail!(message),
                    Some(_) => {}
                    None => anyhow::bail!("session {to} closed the connection"),
                }
            }
        })();
        let reply = match sent {
            Ok(reply) => reply,
            Err(e) => {
                self.read_on(&ids);
                return Err(format!("not moved: {e:#}"));
            }
        };

        // The panes live on there. Here they only go away.
        let new_ids: HashMap<PaneId, PaneId> =
            serde_json::from_value(reply["panes"].clone()).unwrap_or_default();
        for id in &ids {
            if let Some(pane) = self.panes.get_mut(id) {
                pane.release();
            }
            if let Some(&there) = new_ids.get(id) {
                self.moved.insert(*id, (socket.clone(), there));
            }
            self.close(*id);
        }
        let there = reply["window"].as_u64().unwrap_or(0);
        self.flash = Some(format!("window {n} is now window {there} of session {to}"));
        Ok(serde_json::json!({ "window": n, "to": to, "as": there, "panes": new_ids }))
    }

    /// Reads the ptys of `ids` again, after a move that did not happen.
    fn read_on(&mut self, ids: &[PaneId]) {
        for id in ids {
            if let Some(pane) = self.panes.get_mut(id)
                && let Err(e) = pane.read_on()
            {
                eprintln!("pane {id} cannot be read anymore: {e:#}");
            }
        }
    }

    /// Takes in a window another session moved here, keeping its number
    /// and its panes' ids where they are free.
    fn move_in(&mut self, window: upgrade::MovedWindow, fds: Vec<OwnedFd>) -> Reply {
        let keep = (1..=9).contains(&window.number) && !self.workspace_exists(window.number);
        let Some(n) = keep
            .then_some(window.number)
            .or_else(|| self.free_workspace())
        else {
            return Err(format!(
                "session {} has all 9 windows in use",
                protocol::session_name()
            ));
        };
        if fds.len() != window.panes.len() {
            return Err("the panes' terminals did not all arrive".into());
        }
        let mut new_ids: HashMap<PaneId, PaneId> = HashMap::new();
        for &old in window.panes.keys() {
            let taken = |id: PaneId, new_ids: &HashMap<PaneId, PaneId>| {
                self.panes.contains_key(&id) || new_ids.values().any(|&v| v == id)
            };
            let mut new = old;
            if taken(new, &new_ids) {
                new = self.next_id;
                while taken(new, &new_ids) {
                    new += 1;
                }
            }
            new_ids.insert(old, new);
        }
        self.next_id = self
            .next_id
            .max(new_ids.values().max().map_or(0, |id| id + 1));

        let first_shell = self
            .first_shell
            .filter(|_| window.fresh && self.panes.len() == 1);
        let mut fds: Vec<Option<OwnedFd>> = fds.into_iter().map(Some).collect();
        let mut ws = window.workspace;
        ws.renumber(&|id| new_ids.get(&id).copied().unwrap_or(id));
        for (old, mut moved) in window.panes {
            let new = new_ids[&old];
            let fd = usize::try_from(moved.pane.fd)
                .ok()
                .and_then(|i| fds.get_mut(i)?.take());
            let Some(fd) = fd else {
                ws.remove(new);
                continue;
            };
            moved.pane.fd = fd.into_raw_fd();
            match Pane::take_over(new, &moved.pane, self.events.clone()) {
                Ok(mut pane) => {
                    pane.name = moved.name;
                    pane.session = moved.session;
                    pane.notes = moved.notes;
                    self.panes.insert(new, pane);
                }
                Err(e) => {
                    eprintln!("could not take over pane {old}: {e:#}");
                    ws.remove(new);
                }
            }
        }
        if ws.is_empty() {
            return Err("no pane could be taken over".into());
        }
        self.hidden.insert(n, ws);
        // Started for this window: its own first shell makes way.
        if let Some(id) = first_shell {
            self.close(id);
        }
        self.first_shell = None;
        Ok(serde_json::json!({ "window": n, "panes": new_ids }))
    }

    /// Draws with the configured theme from now on. When it follows
    /// Omarchy, remembers which Omarchy theme that was.
    fn apply_theme(&mut self) {
        agent::configure(&self.config.extra_agents, &self.config.question_phrases);
        sidebar::set_nerd_font(self.config.nerd_font);
        crate::pane::set_tmux_shim(if self.config.tmux_shim {
            crate::tmux::shim_dir().ok()
        } else {
            None
        });
        self.followed = theme::omarchy_stamp();
        theme::set(theme::load(&self.config.theme));
    }

    /// Writes or removes the unit that brings the sessions back at boot,
    /// as `revive_at_boot` says (`boot::sync`), and flashes what changed
    /// or what this machine lacks for it. Never in a test world: its unit
    /// would land in the real `~/.config/systemd`.
    fn sync_boot(&mut self) {
        if cfg!(test) || crate::protocol::test_socket().is_some() {
            return;
        }
        let on = self.config.revive_at_boot;
        if let Some(told) = crate::boot::told(on, &crate::boot::sync(on)) {
            self.flash = Some(told);
        }
    }

    /// Picks up a theme switch on the desktop when following Omarchy.
    fn follow_omarchy(&mut self) {
        if self.config.theme == theme::FOLLOW && theme::omarchy_stamp() != self.followed {
            self.apply_theme();
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::ClosePane(id) => self.close(id),
            Action::CloseWorkspace(n) => self.close_workspace(n),
            Action::KillServer => self.quit = true,
            Action::EndSession => {
                if let Some(name) = self.confirm_target.take() {
                    self.end_session(&name);
                }
            }
            Action::ForgetSession => {
                if let Some(id) = self.confirm_archive.take() {
                    let name = self.confirm_target.take().unwrap_or_default();
                    self.flash = Some(match persist::forget_archived(&id) {
                        Ok(true) => format!("{name} forgotten, the others of that name stay"),
                        Ok(false) => format!("{name} is no longer in the archive"),
                        Err(e) => format!("not forgotten: {e:#}"),
                    });
                } else if let Some(name) = self.confirm_target.take() {
                    self.flash = Some(match persist::forget(&name) {
                        Ok(_) => format!("{name} forgotten"),
                        Err(e) => format!("not forgotten: {e:#}"),
                    });
                }
            }
            Action::DeleteHive => {
                if let Some(name) = self.confirm_target.take() {
                    self.flash = Some(match persist::delete_hive(&name) {
                        Ok(()) => format!("hive {name} deleted"),
                        Err(e) => format!("not deleted: {e:#}"),
                    });
                }
            }
            Action::OverwriteHive => {
                if let Some(name) = self.confirm_target.take() {
                    self.save_hive(&name);
                }
            }
            Action::SwitchHive => {
                if let Some(name) = self.confirm_target.take() {
                    self.switch_hive(&name);
                }
            }
            Action::StartArchivedHere => {
                if let Some(target) = self.confirm_target.take() {
                    self.start_archived_here(&target);
                }
            }
            Action::AllowScreen => self.allow_screen(),
            Action::ReuseName => self.reuse_name(true),
        }
    }

    /// Splits the focused pane and focuses the new one. Does nothing if the
    /// pane floats or is too small to be split.
    fn split(&mut self, axis: Axis) {
        let Some((_, rect)) = self
            .ws
            .layout
            .rects(self.body)
            .into_iter()
            .find(|(id, _)| *id == self.ws.focus)
        else {
            return;
        };
        let room = match axis {
            Axis::Row => rect.width,
            Axis::Column => rect.height,
        };
        if room < 2 * MIN_PANE_SIZE {
            return;
        }

        let cwd = self.focused_cwd();
        let id = self.next_id;
        self.next_id += 1;
        self.ws.split(axis, id);
        self.spawn_into_ws(id, cwd, &[]);
    }

    /// Runs `script` with `sh -c` in a new floating pane, in `cwd`. When it
    /// fails, the pane stays until Enter, so the error can be read.
    fn float_script(&mut self, name: &str, script: &str, args: &[&str], cwd: Option<PathBuf>) {
        let wrapped = format!(
            "{script}\nstatus=$?\nif [ $status -ne 0 ]; then printf '\\n[exited with %s, Enter closes]' $status; read _; fi"
        );
        let mut command = vec!["sh".to_owned(), "-c".to_owned(), wrapped, "sh".to_owned()];
        command.extend(args.iter().map(|a| a.to_string()));
        let id = self.next_id;
        self.next_id += 1;
        self.ws.add_float(id, self.body);
        self.spawn_into_ws(id, cwd, &command);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.name = Some(name.to_owned());
        }
    }

    /// Runs the user's command bound to `key` in the commands menu.
    fn run_user_command(&mut self, key: char) {
        let Some(command) = self.config.commands.iter().find(|c| c.key == key).cloned() else {
            return;
        };
        let cwd = self.focused_cwd();
        if command.float {
            self.float_script(&command.name, &command.command, &[], cwd);
            return;
        }
        let id = self.next_id;
        if !self.ws.split(Axis::Row, id) {
            return;
        }
        self.next_id += 1;
        let script = vec!["sh".to_owned(), "-c".to_owned(), command.command.clone()];
        self.spawn_into_ws(id, cwd, &script);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.name = Some(command.name);
        }
    }

    /// The diff of changed file `i` in a floating pane, or with `editor` the
    /// file itself in `$EDITOR`.
    fn open_change(&mut self, i: usize, editor: bool) {
        let Some(git) = &self.git else { return };
        let Some(change) = git.changes.get(i) else {
            return;
        };
        let (root, path) = (git.root.clone(), change.path.clone());
        if editor {
            let name = format!("edit {path}");
            self.float_script(&name, "\"${EDITOR:-nvim}\" \"$1\"", &[&path], Some(root));
        } else {
            let name = format!("diff {path}");
            self.float_script(&name, DIFF_SCRIPT, &[&path], Some(root));
        }
    }

    /// The focused pane's whole history in `$EDITOR`, like herdr's prefix+e.
    fn scrollback_in_editor(&mut self) {
        let id = self.ws.focus;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let text = pane.read(Some(usize::MAX));
        let dir = self
            .socket
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let file = dir.join(format!("scrollback-{id}.txt"));
        if let Err(e) = std::fs::write(&file, text + "\n") {
            self.flash = Some(format!("cannot write the scrollback: {e}"));
            return;
        }
        let file = file.to_string_lossy().into_owned();
        self.float_script(
            &format!("history {id}"),
            "\"${EDITOR:-less}\" \"$1\"; rm -f \"$1\"",
            &[&file],
            self.focused_cwd(),
        );
    }

    /// Keeps the focused pane's `git status` for the sidebar, at most every
    /// two seconds and only while the sidebar shows.
    fn refresh_git(&mut self) {
        if self.sidebar.is_none() {
            return;
        }
        let cwd = self.focused_cwd();
        let fresh = self.git.as_ref().is_some_and(|g| {
            Some(&g.cwd) == cwd.as_ref() && g.at.elapsed() < Duration::from_secs(2)
        });
        if fresh {
            return;
        }
        self.git = cwd.and_then(|cwd| git_state(&cwd));
    }

    /// Starts a shell in a new floating pane in the middle of the screen.
    fn new_float(&mut self) {
        let cwd = self.focused_cwd();
        let id = self.next_id;
        self.next_id += 1;
        self.ws.add_float(id, self.body);
        self.spawn_into_ws(id, cwd, &[]);
    }

    /// Starts the shell for pane `id`, which was just added to the active
    /// workspace, sized to the area it got there. Takes the pane out again
    /// if the shell cannot be started.
    fn spawn_into_ws(&mut self, id: PaneId, cwd: Option<PathBuf>, command: &[String]) {
        let rect = self
            .ws
            .rects(self.body)
            .into_iter()
            .find_map(|(pane, rect)| (pane == id).then_some(rect))
            .unwrap_or(self.body);
        let inner = pane_inner(rect);
        let spawned = Pane::spawn(
            Spawn {
                id,
                rows: inner.height,
                cols: inner.width,
                cwd: cwd.as_deref(),
                command,
                socket: &self.socket,
                accounts: &self.accounts,
            },
            self.events.clone(),
        );
        match spawned {
            Ok(pane) => {
                self.panes.insert(id, pane);
            }
            Err(e) => {
                eprintln!("failed to start a shell: {e:#}");
                self.ws.remove(id);
            }
        }
    }

    /// The working directory of the focused pane, where new panes start.
    fn focused_cwd(&self) -> Option<PathBuf> {
        self.panes.get(&self.ws.focus).and_then(Pane::cwd)
    }

    /// Removes pane `id`, killing its process if it still runs. A workspace
    /// without panes disappears. When the active one does, another one is
    /// shown, and when none is left, imkr quits.
    /// Esc on a new window's name: it was not wanted after all. Back to the
    /// window it was opened from, then its shell goes.
    fn cancel_new_window(&mut self, pane: PaneId, back: u8) {
        if self.workspace_exists(back) {
            self.switch_workspace(back);
        }
        self.close(pane);
    }

    /// Closes window `n` with every pane in it, ending their programs.
    fn close_workspace(&mut self, n: u8) {
        let Some(panes) = self.workspace_ref(n).map(Workspace::panes) else {
            return;
        };
        // The session ends with this window: keep all of it, not just the
        // pane closed last.
        let other_windows =
            self.hidden.keys().filter(|&&k| k != n).count() + usize::from(self.workspace != n);
        if other_windows == 0 {
            self.keep_final_layout();
        }
        for id in panes {
            self.close(id);
        }
    }

    /// Notes the layout as it is now, once, for `last` when the session
    /// ends without panes.
    fn keep_final_layout(&mut self) {
        if self.final_layout.is_none() {
            self.final_layout = Some(self.saved());
        }
    }

    fn close(&mut self, id: PaneId) {
        let popup = self.popups.values().any(|p| p.pane == id);
        let others = self
            .panes
            .keys()
            .filter(|&&other| other != id && !self.popups.values().any(|p| p.pane == other))
            .count();
        if !popup && others == 0 && self.panes.contains_key(&id) {
            self.keep_final_layout();
        }
        if self.panes.remove(&id).is_none() {
            return;
        }
        // A popup whose program ended goes with it.
        if let Some(name) = self
            .popups
            .iter()
            .find_map(|(name, p)| (p.pane == id).then(|| name.clone()))
        {
            self.popups.remove(&name);
            if self.popup.as_deref() == Some(name.as_str()) {
                self.popup = self.popups.keys().next().cloned();
                self.popup_shown = false;
            }
            return;
        }
        self.unplace(id);
    }

    /// Takes pane `id` out of its window, which goes when it is empty; the
    /// pane itself stays. With no window left the session ends.
    fn unplace(&mut self, id: PaneId) {
        if !self.ws.contains(id) {
            let Some(n) = self
                .hidden
                .iter()
                .find_map(|(n, ws)| ws.contains(id).then_some(*n))
            else {
                return;
            };
            let ws = self.hidden.get_mut(&n).expect("found above");
            ws.remove(id);
            if ws.is_empty() {
                self.hidden.remove(&n);
            }
            return;
        }

        self.ws.remove(id);
        if self.ws.is_empty() {
            // Show the nearest remaining workspace, preferring a lower number.
            let current = self.workspace;
            let nearest = self
                .hidden
                .keys()
                .copied()
                .min_by_key(|n| (n.abs_diff(current), *n > current));
            match nearest {
                Some(n) => self.show(n),
                None => self.quit = true,
            }
        }
    }

    /// Moves the focused pane into window `to`, made if needed, or into the
    /// first free one, and shows it there. Its program runs on; the window
    /// it leaves goes if that was its last pane.
    fn pane_to_window(&mut self, to: Option<u8>) {
        if self.shown_popup().is_some() {
            self.flash = Some("a popup becomes a window with Ctrl+B !".into());
            return;
        }
        let id = self.ws.focus;
        if !self.panes.contains_key(&id) {
            return;
        }
        let Some(n) = to.or_else(|| self.free_workspace()) else {
            self.flash = Some("all 9 windows are in use".into());
            return;
        };
        if n == self.workspace {
            self.flash = Some(format!("the pane is in window {n} already"));
            return;
        }
        if !self.hidden.contains_key(&n) && self.ws.panes().len() == 1 {
            self.flash = Some("it is the only pane of its window".into());
            return;
        }
        // Into the target first, so the session never looks empty.
        let floating = self.ws.is_floating(id);
        let body = self.body;
        match self.hidden.get_mut(&n) {
            Some(ws) if floating => ws.add_float(id, body),
            Some(ws) => {
                if !ws.split(Axis::Row, id) {
                    ws.add_float(id, body);
                }
            }
            None => {
                self.hidden.insert(n, Workspace::new(id));
            }
        }
        self.unplace(id);
        self.switch_workspace(n);
        self.ws.focus(id);
    }

    fn workspace_exists(&self, n: u8) -> bool {
        n == self.workspace || self.hidden.contains_key(&n)
    }

    /// Numbers of all workspaces that have panes, in order.
    fn workspaces(&self) -> Vec<u8> {
        let mut all: Vec<u8> = self.hidden.keys().copied().collect();
        all.push(self.workspace);
        all.sort_unstable();
        all
    }

    /// Makes workspace `n` the active one. An empty workspace gets a new
    /// shell, like an empty workspace in i3.
    fn switch_workspace(&mut self, n: u8) {
        if n == self.workspace {
            return;
        }
        if self.hidden.contains_key(&n) {
            self.show(n);
            return;
        }

        let cwd = self.focused_cwd();
        let id = self.next_id;
        let inner = pane_inner(self.body);
        let spawned = Pane::spawn(
            Spawn {
                id,
                rows: inner.height,
                cols: inner.width,
                cwd: cwd.as_deref(),
                command: &[],
                socket: &self.socket,
                accounts: &self.accounts,
            },
            self.events.clone(),
        );
        let pane = match spawned {
            Ok(pane) => pane,
            Err(e) => {
                eprintln!("failed to start a shell for window {n}: {e:#}");
                return;
            }
        };
        self.next_id += 1;
        self.panes.insert(id, pane);
        self.stash();
        self.workspace = n;
        self.ws = Workspace::new(id);
    }

    /// Goes to the next or previous workspace that exists, wrapping around.
    fn step_workspace(&mut self, forward: bool) {
        let all = self.workspaces();
        let Some(i) = all.iter().position(|&n| n == self.workspace) else {
            return;
        };
        let len = all.len();
        let next = if forward {
            (i + 1) % len
        } else {
            (i + len - 1) % len
        };
        self.switch_workspace(all[next]);
    }

    /// Brings hidden workspace `n` to the front, hiding the active one unless
    /// it is empty.
    fn show(&mut self, n: u8) {
        let Some(ws) = self.hidden.remove(&n) else {
            return;
        };
        self.stash();
        self.workspace = n;
        self.ws = ws;
    }

    /// The popup shown now, if any.
    fn shown_popup(&self) -> Option<PaneId> {
        let name = self.popup.as_ref().filter(|_| self.popup_shown)?;
        self.popups.get(name).map(|p| p.pane)
    }

    /// The pane that keys and pastes go to: the shown popup, else the
    /// focused pane.
    fn input_pane(&self) -> PaneId {
        self.shown_popup().unwrap_or(self.ws.focus)
    }

    /// Where a popup is drawn: most of the panes' area, centred, or with
    /// `popup_full` the panes' area and the sidebar's.
    fn popup_rect(&self) -> Rect {
        let area = self.body;
        if self.popup_full {
            return match self.sidebar {
                Some(sidebar) => area.union(sidebar),
                None => area,
            };
        }
        let width = (area.width * 17 / 20).max(20).min(area.width);
        let height = (area.height * 17 / 20).max(6).min(area.height);
        Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        )
    }

    /// Shows popup `name`, or hides it if it is shown. The first time it
    /// starts `command` in the focused pane's directory, or in `cwd`.
    fn toggle_popup(
        &mut self,
        name: &str,
        title: Option<String>,
        command: &[String],
        cwd: Option<&std::path::Path>,
    ) -> Result<()> {
        if self.popups.contains_key(name) {
            let same = self.popup.as_deref() == Some(name);
            self.popup_shown = !(same && self.popup_shown);
            self.popup = Some(name.to_owned());
            return Ok(());
        }
        let inner = pane_inner(self.popup_rect());
        let id = self.next_id;
        let here = self.focused_cwd();
        let pane = Pane::spawn(
            Spawn {
                id,
                rows: inner.height,
                cols: inner.width,
                cwd: cwd.or(here.as_deref()),
                command,
                socket: &self.socket,
                accounts: &self.accounts,
            },
            self.events.clone(),
        )?;
        self.next_id += 1;
        self.panes.insert(id, pane);
        let title = title.unwrap_or_else(|| name.to_owned());
        self.popups
            .insert(name.to_owned(), Popup { pane: id, title });
        self.popup = Some(name.to_owned());
        self.popup_shown = true;
        Ok(())
    }

    /// Turns the shown popup into the only pane of a new window, named
    /// after it and shown. Its program runs on.
    fn break_popup(&mut self) {
        let Some(id) = self.shown_popup() else {
            self.flash = Some("no popup is shown".into());
            return;
        };
        let Some(n) = self.free_workspace() else {
            self.flash = Some("all 9 windows are in use".into());
            return;
        };
        let Some(name) = self.popup.take() else {
            return;
        };
        let title = self.popups.remove(&name).map(|p| p.title);
        self.popup = self.popups.keys().next().cloned();
        self.popup_shown = false;
        let mut ws = Workspace::new(id);
        ws.name = title;
        self.hidden.insert(n, ws);
        self.switch_workspace(n);
    }

    /// Shows the popup at index `i` of the sidebar, or hides it if shown.
    fn toggle_popup_at(&mut self, i: usize) {
        let Some((name, plugin)) = self.popup_entries().into_iter().nth(i) else {
            return;
        };
        // A plugin not running yet starts.
        if let Some(plugin) = plugin
            && !self.popups.contains_key(&name)
        {
            self.run_plugin(&plugin);
            if matches!(self.mode, Mode::Sidebar(_)) {
                self.mode = Mode::Normal;
            }
            return;
        }
        let shown = self.popup_shown && self.popup.as_deref() == Some(name.as_str());
        self.popup = Some(name);
        self.popup_shown = !shown;
        // The keys go to the popup, not on in the sidebar.
        if self.popup_shown && matches!(self.mode, Mode::Sidebar(_)) {
            self.mode = Mode::Normal;
        }
    }

    /// Reads the plugin files again.
    fn load_plugins(&mut self) {
        let (plugins, broken) = crate::plugin::load();
        self.own_plugins = plugins;
        self.broken_plugins = broken;
        self.merge_plugins();
    }

    /// The plugins shown: this machine's, then those of the user's own
    /// machine that it has not of the same name.
    fn merge_plugins(&mut self) {
        let mut all = self.own_plugins.clone();
        if let Some(origin) = &self.origin {
            for plugin in &origin.plugins {
                if !all.iter().any(|p| p.name == plugin.name) {
                    all.push(crate::plugin::Plugin {
                        from: Some(origin.host.clone()),
                        ..plugin.clone()
                    });
                }
            }
        }
        let mut shared = self.plugins.lock_ok();
        if *shared != all {
            *shared = all;
        }
    }

    /// Opens plugin `plugin` as a popup, starting it the first time, or
    /// hides it if it is shown.
    fn run_plugin(&mut self, plugin: &crate::plugin::Plugin) {
        // Brought along from the user's machine: it runs here, if it can.
        if !self.popups.contains_key(&plugin.name) && !plugin.installed() {
            let program = plugin.command.split_whitespace().next().unwrap_or("");
            self.flash = Some(format!(
                "{program} is not installed on {}, plugin {} cannot start here",
                self.own_name(),
                plugin.title()
            ));
            return;
        }
        let command = vec!["sh".to_owned(), "-c".to_owned(), plugin.command.clone()];
        let title = Some(plugin.title().to_owned());
        match self.toggle_popup(&plugin.name, title, &command, None) {
            Ok(()) if self.popup_shown => {
                self.popup_full = plugin.mode == crate::plugin::Mode::Fullscreen;
            }
            Ok(()) => {}
            Err(e) => self.flash = Some(format!("plugin {}: {e:#}", plugin.name)),
        }
    }

    /// Runs an action of `plugin`: in a popup of its own, or in the
    /// background with what it did said in the control bar.
    fn run_plugin_action(
        &mut self,
        plugin: &crate::plugin::Plugin,
        action: &crate::plugin::Action,
    ) {
        let title = format!("{} › {}", plugin.title(), action.title);
        if action.popup {
            let name = format!("{}-{}", plugin.name, action.key);
            let command = vec!["sh".to_owned(), "-c".to_owned(), action.run.clone()];
            if let Err(e) = self.toggle_popup(&name, Some(title), &command, None) {
                self.flash = Some(format!("{}: {e:#}", plugin.name));
            }
            return;
        }
        let spawned = std::process::Command::new("sh")
            .arg("-c")
            .arg(&action.run)
            .env("IMKR_PLUGIN", &plugin.name)
            .env("IMKR_SOCKET", &self.socket)
            .current_dir(self.focused_cwd().unwrap_or_else(|| PathBuf::from("/")))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn();
        let events = self.socket.clone();
        match spawned {
            Ok(child) => {
                self.flash = Some(format!("{title} …"));
                // Says when it is done, or why it failed.
                thread::spawn(move || {
                    let Ok(output) = child.wait_with_output() else {
                        return;
                    };
                    let text = if output.status.success() {
                        format!("{title} done")
                    } else {
                        let why = String::from_utf8_lossy(&output.stderr);
                        format!(
                            "{title} failed: {}",
                            why.lines().last().unwrap_or("").trim()
                        )
                    };
                    let _ = crate::client::request_at(&events, Request::Flash { text });
                });
            }
            Err(e) => self.flash = Some(format!("{title}: {e}")),
        }
    }

    /// What the sidebar lists under plugins: every plugin, running or not,
    /// then the popups opened by hand. Names, with the plugin if it is one.
    fn popup_entries(&self) -> Vec<(String, Option<crate::plugin::Plugin>)> {
        let plugins = self.plugins.lock_ok().clone();
        let mut entries: Vec<(String, Option<crate::plugin::Plugin>)> = plugins
            .iter()
            .map(|p| (p.name.clone(), Some(p.clone())))
            .collect();
        for name in self.popups.keys() {
            if !plugins.iter().any(|p| p.name == *name) {
                entries.push((name.clone(), None));
            }
        }
        entries
    }

    /// The sidebar's rows for `popup_entries`, broken plugin files last.
    fn popup_rows(&self) -> Vec<sidebar::PopupRow> {
        let statuses = self.plugin_status.lock_ok().clone();
        let mut rows: Vec<sidebar::PopupRow> = self
            .popup_entries()
            .into_iter()
            .map(|(name, plugin)| sidebar::PopupRow {
                title: match (&plugin, self.popups.get(&name)) {
                    (Some(plugin), _) => plugin.title().to_owned(),
                    (None, Some(popup)) => popup.title.clone(),
                    (None, None) => name.clone(),
                },
                shown: self.popup_shown && self.popup.as_ref() == Some(&name),
                running: self.popups.contains_key(&name),
                plugin: plugin.is_some(),
                key: plugin.as_ref().and_then(|p| {
                    let key = format!("^B p {}", p.key?);
                    // Brought along from the user's own machine.
                    Some(match p.from {
                        Some(_) => format!("⌂ {key}"),
                        None => key,
                    })
                }),
                status: statuses.get(&name).cloned().unwrap_or_default(),
            })
            .collect();
        for broken in &self.broken_plugins {
            rows.push(sidebar::PopupRow {
                title: format!("{} (broken)", broken.name),
                shown: false,
                running: false,
                plugin: true,
                key: None,
                status: vec![broken.problem.clone()],
            });
        }
        rows
    }

    /// Turns the focused pane into a popup, shown, named after its window if
    /// it is alone there, else after itself. Its program runs on.
    fn pane_to_popup(&mut self) {
        let id = self.ws.focus;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        if self.panes.keys().filter(|id| !popups.contains(id)).count() < 2 {
            self.flash = Some("the last pane cannot become a popup".into());
            return;
        }
        let title = match &self.ws.name {
            Some(name) if self.ws.panes().len() == 1 => name.clone(),
            _ => pane
                .name
                .clone()
                .or_else(|| pane.program())
                .unwrap_or_else(|| "popup".into()),
        };
        let mut name = title.to_lowercase();
        let mut n = 2;
        while self.popups.contains_key(&name) {
            name = format!("{}-{n}", title.to_lowercase());
            n += 1;
        }
        self.unplace(id);
        self.popups.insert(name.clone(), Popup { pane: id, title });
        self.popup = Some(name);
        self.popup_shown = true;
        // Back as a popup should look like one, not fill the screen like
        // the window it was.
        self.popup_full = false;
    }

    /// Draws the shown popup over the panes, with the cursor in it.
    fn draw_popup(&self, frame: &mut Frame) {
        let Some(id) = self.shown_popup() else {
            return;
        };
        let (Some(pane), Some(name)) = (self.panes.get(&id), &self.popup) else {
            return;
        };
        let rect = self.popup_rect();
        let inner = pane_inner(rect);
        let t = theme::current();
        let title = self
            .popups
            .get(name)
            .map_or(name.as_str(), |p| p.title.as_str());
        frame.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(t.accent))
            // Full size it could pass for a window: it says what it is.
            .title(Line::from(vec![
                Span::styled(
                    format!(" ◆ {title} "),
                    Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    if self.popup_full {
                        "popup · full "
                    } else {
                        "popup "
                    },
                    Style::new().fg(t.muted),
                ),
            ]))
            .title_bottom(
                Line::styled(
                    if self.popup_full {
                        " ^B Space hide · z/! smaller "
                    } else {
                        " ^B Space hide · z full · ! window "
                    },
                    Style::new().fg(t.muted),
                )
                .right_aligned(),
            );
        frame.render_widget(block, rect);
        let parser = pane.screen();
        let view = ScreenView::new(parser.screen());
        let cursor = view.cursor(inner);
        frame.render_widget(view, inner);
        if matches!(self.mode, Mode::Normal | Mode::Repeat(..))
            && let Some(position) = cursor
        {
            frame.set_cursor_position(position);
        }
    }

    /// Numbers the windows 1, 2, 3 … in their order, closing gaps. Whatever
    /// refers to a window by number follows. False if nothing changed.
    fn renumber_windows(&mut self) -> bool {
        let old = self.workspaces();
        let map: HashMap<u8, u8> = old.iter().zip(1..).map(|(&o, n)| (o, n)).collect();
        if map.iter().all(|(o, n)| o == n) {
            return false;
        }
        let new = |n: u8| map.get(&n).copied().unwrap_or(n);
        self.hidden = std::mem::take(&mut self.hidden)
            .into_iter()
            .map(|(n, ws)| (new(n), ws))
            .collect();
        self.workspace = new(self.workspace);
        for client in &mut self.clients {
            client.workspace = new(client.workspace);
        }
        if let Mode::MoveTo(window, _) = &mut self.mode {
            *window = new(*window);
        }
        if let Some(prompt) = &mut self.prompt {
            match &mut prompt.purpose {
                PromptFor::MoveWindow(window)
                | PromptFor::Rename(RenameTarget::Workspace(window)) => *window = new(*window),
                PromptFor::NewWindow { window, back, .. } => {
                    *window = new(*window);
                    *back = new(*back);
                }
                _ => {}
            }
        }
        true
    }

    /// Moves the active workspace into `hidden`, if it has any panes.
    fn stash(&mut self) {
        let ws = std::mem::replace(&mut self.ws, Workspace::empty());
        if !ws.is_empty() {
            self.hidden.insert(self.workspace, ws);
        }
    }

    /// An image from the clipboard of the machine the terminal is on,
    /// pasted into the focused pane as a file here (#8581): an agent takes
    /// a pasted image path as the image. Files older than three days go.
    fn paste_image(&mut self, data: &str, ending: &str) -> Reply {
        if !matches!(ending, "png" | "jpg" | "webp" | "gif") {
            return Err(format!("not an image ending: {ending}"));
        }
        let bytes = crate::clipboard::unbase64(data).ok_or("the image did not arrive whole")?;
        let dir = paste_dir().ok_or("no home directory")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let old = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(3 * 24 * 3600));
                if old {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let path = dir.join(format!("{stamp}.{ending}"));
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|e| e.to_string())?;
            file.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        let text = path.to_string_lossy().into_owned();
        self.paste(&text).map_err(|e| format!("{e:#}"))?;
        self.flash = Some(format!(
            "image pasted ({} KB) as {}",
            bytes.len() / 1024,
            tilde(&path)
        ));
        Ok(serde_json::json!({ "path": text }))
    }

    fn paste(&mut self, text: &str) -> Result<()> {
        // Pasted into imkr's own lines, not the pane behind them.
        if self.mode == Mode::Notes
            && let Some(pad) = &mut self.notepad
            && let Some(pane) = self.panes.get_mut(&pad.pane)
        {
            // Terminals send line breaks of a paste as \r as well as \n.
            let lines: Vec<&str> = text
                .split(['\n', '\r'])
                .map(str::trim_end)
                .filter(|l| !l.is_empty())
                .collect();
            match lines.as_slice() {
                [] => {}
                [one] => pad.input.push_str(one),
                // Several lines: each one a note, the typed line first.
                many => {
                    let first = std::mem::take(&mut pad.input);
                    for (i, line) in many.iter().enumerate() {
                        let text = if i == 0 {
                            format!("{first}{line}")
                        } else {
                            (*line).to_owned()
                        };
                        if !text.trim().is_empty() {
                            pane.notes.push(crate::persist::Note {
                                text: text.trim().to_owned(),
                                sent: false,
                            });
                        }
                    }
                }
            }
            pad.selected = None;
            return Ok(());
        }
        if self.mode == Mode::Prompt
            && let Some(prompt) = &mut self.prompt
        {
            let joined: Vec<&str> = text
                .split(['\n', '\r'])
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            prompt.text.push_str(&joined.join(" "));
            return Ok(());
        }
        let target = self.input_pane();
        let Some(pane) = self.panes.get_mut(&target) else {
            return Ok(());
        };
        pane.note_input();
        let bracketed = pane.screen().screen().bracketed_paste();
        // A bracketed paste lands in the input line and is not sent,
        // however many lines it has; without it the newlines send it.
        pane.note_typed(if bracketed {
            b"pasted"
        } else {
            text.as_bytes()
        });
        if bracketed {
            pane.write(b"\x1b[200~")?;
            pane.write(text.as_bytes())?;
            pane.write(b"\x1b[201~")
        } else {
            pane.write(text.replace('\n', "\r").as_bytes())
        }
    }

    fn draw(&self, frame: &mut Frame) {
        let (screen, body, sidebar_area) = self.areas(frame.area());

        let mut rects = self.rects_of(&self.ws);
        let shared = self.config.shared_borders && self.ws.zoomed.is_none();
        if shared {
            // The focused tiled pane last, so its border colour wins where
            // it is shared; floating panes stay on top.
            rects.sort_by_key(|(id, _)| {
                (
                    self.ws.is_floating(*id),
                    *id == self.ws.focus && !self.ws.is_floating(*id),
                )
            });
        }
        // What the border joining leaves alone: floating panes, and what
        // programs draw inside panes, which may be boxes too.
        let keep_out: Vec<Rect> = rects
            .iter()
            .map(|(id, r)| {
                if self.ws.is_floating(*id) {
                    *r
                } else {
                    pane_inner(*r)
                }
            })
            .collect();
        for (id, rect) in rects {
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            let focused = id == self.ws.focus;
            let floating = self.ws.is_floating(id);
            let state = self.shown_state(id);
            let t = theme::current();
            // Floating panes get their own colour, so they stand apart from
            // the tiling even without focus.
            let border = match (focused, state) {
                (_, Some(AgentState::Blocked)) => Style::new().fg(t.danger),
                (_, Some(AgentState::Failed)) => Style::new().fg(t.magenta),
                (true, _) => Style::new().fg(t.accent),
                (false, _) if floating => Style::new().fg(t.cyan),
                (false, _) => Style::new().fg(t.subtle),
            };
            let label = pane
                .name
                .clone()
                .or_else(|| pane.program())
                .unwrap_or_else(|| self.title.clone());
            let label_style = if focused {
                Style::new().add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            let mut title = vec![
                Span::styled(format!(" {id} "), Style::new().fg(t.muted)),
                Span::styled(format!("{label} "), label_style),
            ];
            if let Some(state) = state {
                title.push(Span::styled(
                    format!("{} {} ", state.symbol(), state.name()),
                    state_style(state),
                ));
                // Which subscription and model it runs on: limits and
                // costs are theirs.
                let account = pane.shown_account.clone();
                let model = pane
                    .meta()
                    .map(|m| crate::agent::short_model(&m.model))
                    // A provider's account names its model already.
                    .filter(|m| !account.as_deref().is_some_and(|a| a.contains(m.as_str())));
                let about: Vec<String> = account.into_iter().chain(model).collect();
                if !about.is_empty() {
                    title.push(Span::styled(
                        format!("· {} ", about.join(" · ")),
                        Style::new().fg(t.muted),
                    ));
                }
            }
            // Thoughts waiting on its notepad (Ctrl+B t).
            let open_notes = pane.notes.iter().filter(|n| !n.sent).count();
            if open_notes > 0 {
                title.push(Span::styled(
                    format!("✎{open_notes} "),
                    Style::new().fg(t.warning),
                ));
            }
            if floating {
                title.push(Span::styled("⧉ ", Style::new().fg(t.cyan)));
            }
            if self.ws.zoomed == Some(id) {
                title.push(Span::styled(
                    "⤢ zoom ",
                    Style::new()
                        .fg(theme::current().accent)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            let offset = pane.scroll_offset();
            if offset > 0 {
                title.push(Span::styled(
                    format!("⇡{offset}/{} ", pane.history_len()),
                    Style::new().fg(t.magenta),
                ));
            }
            let inner = self.inner(rect);
            if floating {
                frame.render_widget(Clear, rect);
            }
            if !self.focus_mode {
                let block = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(border)
                    .title(Line::from(title));
                frame.render_widget(block, rect);
                draw_buttons(frame, &pane_buttons(rect, floating));
            }

            let selection = self.selection.filter(|s| s.pane == id).map(|s| {
                (
                    (self.to_view(id, s.anchor.0), s.anchor.1),
                    (self.to_view(id, s.head.0), s.head.1),
                )
            });
            let copy_cursor = self.copy.filter(|c| c.pane == id).and_then(|c| {
                let row = u16::try_from(self.to_view(id, c.pos.0)).ok()?;
                Some(Position::new(inner.x + c.pos.1, inner.y + row))
            });
            let parser = pane.screen();
            let view = ScreenView::new(parser.screen()).selection(selection);
            let cursor = copy_cursor.or_else(|| view.cursor(inner));
            frame.render_widget(view, inner);
            if focused
                && !matches!(
                    self.mode,
                    Mode::Confirm(_)
                        | Mode::Help(_)
                        | Mode::Menu(_)
                        | Mode::Settings(_)
                        | Mode::Prompt
                        | Mode::Sidebar(_)
                        | Mode::Picker
                        | Mode::Sessions(_)
                        | Mode::Hives(_)
                        | Mode::MoveTo(..)
                        | Mode::Agents(_)
                        | Mode::Inbox(_)
                        | Mode::Crew(_)
                        | Mode::Review
                        | Mode::Notes
                        | Mode::Layouts(_)
                        | Mode::Context(_)
                        | Mode::Recap(..)
                        | Mode::Windows(_)
                        | Mode::Panes(_)
                        | Mode::NewSessionWhere(_)
                        | Mode::NewSessionTemplate(_)
                        | Mode::NewWindowWhere(_)
                        | Mode::Marks(_)
                )
                && (self.mode != Mode::Copy || copy_cursor.is_some())
                && let Some(position) = cursor
            {
                frame.set_cursor_position(position);
            }
        }
        if shared {
            crate::render::join_borders(frame.buffer_mut(), body, &keep_out);
        }

        if let Some(area) = sidebar_area {
            let selected = match self.mode {
                Mode::Sidebar(i) => Some(i),
                _ => None,
            };
            sidebar::draw(
                frame,
                area,
                &self.sidebar_data(),
                selected,
                self.sidebar_scroll,
            );
            draw_buttons(frame, &sidebar_buttons(area));
        }
        if let Some(area) = screen.top {
            self.draw_bar(frame, area, Placement::Top);
        }
        if let Some(area) = screen.bottom {
            self.draw_bar(frame, area, Placement::Bottom);
        }
        self.draw_popup(frame);
        if self.focus_mode {
            self.draw_focus_overlay(frame, frame.area());
        }

        match self.mode {
            Mode::Prefix(menu) if self.config.which_key.enabled => {
                let commands = self.which_key_commands(menu);
                let side = self.config.which_key.position;
                menu::draw_which_key(frame, body, side, menu, &commands, None);
            }
            Mode::Copy if self.config.which_key.copy_mode => {
                let cursor = self.copy.and_then(|c| {
                    let inner = self.inner_of(c.pane)?;
                    let row = u16::try_from(self.to_view(c.pane, c.pos.0)).ok()?;
                    Some(inner.y + row)
                });
                menu::draw_copy_keys(frame, body, self.config.which_key.position, cursor);
            }
            Mode::Pick(menu, at) => {
                let commands = self.which_key_commands(menu);
                let side = self.config.which_key.position;
                menu::draw_which_key(frame, body, side, menu, &commands, Some(at));
            }
            Mode::Settings(selected) => menu::draw_settings(
                frame,
                body,
                &self.config,
                selected,
                self.config_note.as_deref(),
            ),
            Mode::Help(scroll) => menu::draw_help(frame, body, scroll),
            Mode::Menu(selected) => menu::draw_quit_menu(frame, body, &self.menu_items(), selected),
            Mode::Confirm(action) => self.draw_confirm(frame, body, action),
            Mode::Prompt => {
                if self
                    .prompt
                    .as_ref()
                    .is_some_and(|p| p.purpose == PromptFor::ReviewNote)
                {
                    self.draw_review(frame, body);
                }
                self.draw_prompt(frame, body)
            }
            Mode::Picker => self.draw_picker(frame, body),
            Mode::Sessions(selected) => {
                let (_, items) = self.session_items();
                let title = if self.show_archive {
                    " ⬢ Archive "
                } else {
                    " ⬢ Sessions "
                };
                self.draw_list(
                    frame,
                    body,
                    title,
                    &items,
                    selected,
                    bindings::SESSION_LIST_KEYS,
                );
            }
            Mode::NewWindowWhere(selected) => {
                let (_, mut items) = self.session_items();
                items.retain(|item| !item.apart);
                self.draw_list(
                    frame,
                    body,
                    " ⬢ New window in ",
                    &items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                );
            }
            Mode::NewSessionWhere(selected) => {
                let (_, items) = self.machine_choices();
                self.draw_list(
                    frame,
                    body,
                    if self.hosting {
                        " ⬢ New window running on "
                    } else {
                        " ⬢ New session on "
                    },
                    &items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                );
            }
            Mode::NewSessionTemplate(selected) => {
                let (_, items) = self.template_choices();
                let name = self.new_session.as_ref().map_or("", |p| p.name.as_str());
                self.draw_list(
                    frame,
                    body,
                    &format!(" ⬢ {name} starts with "),
                    &items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                );
            }
            Mode::Marks(selected) => {
                let mut items = self.mark_items();
                if items.is_empty() {
                    items.push(menu::MenuItem {
                        key: ' ',
                        title: "no marks yet".into(),
                        hint: "Ctrl+B m marks the focused pane".into(),
                        danger: false,
                        apart: false,
                        color: None,
                        group: None,
                        marks: Vec::new(),
                    });
                }
                self.draw_list(
                    frame,
                    body,
                    " ⬢ Marks · Alt+1 … 9 ",
                    &items,
                    selected,
                    bindings::MARK_LIST_KEYS,
                );
            }
            Mode::Windows(selected) => {
                let (_, items) = self.window_items();
                self.draw_list(
                    frame,
                    body,
                    " ⬢ Windows everywhere ",
                    &items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                );
            }
            Mode::Panes(selected) => {
                let (_, items) = self.pane_items();
                self.draw_list(
                    frame,
                    body,
                    " ⬢ Panes everywhere ",
                    &items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                );
            }
            Mode::Agents(selected) => {
                let (_, mut items) = self.agent_choices();
                if items.is_empty() {
                    items.push(menu::MenuItem {
                        key: ' ',
                        title: "no agents running".into(),
                        hint: "here or on any machine known".into(),
                        danger: false,
                        apart: false,
                        color: None,
                        group: None,
                        marks: Vec::new(),
                    });
                }
                self.draw_list(
                    frame,
                    body,
                    " ⬢ Agents ",
                    &items,
                    selected,
                    bindings::AGENT_LIST_KEYS,
                );
            }
            Mode::Inbox(selected) => self.draw_inbox(frame, body, selected),
            Mode::Crew(selected) => self.draw_crew(frame, body, selected),
            Mode::Review => self.draw_review(frame, body),
            Mode::Notes => self.draw_notes(frame, body),
            Mode::Context(selected) => self.draw_context(frame, selected),
            Mode::Layouts(selected) => {
                let (_, items) = self.layout_items();
                self.draw_list(
                    frame,
                    body,
                    &format!(" ⬢ Layout for window {} ", self.workspace),
                    &items,
                    selected.min(items.len() - 1),
                    bindings::LAYOUT_LIST_KEYS,
                );
            }
            Mode::Recap(since, selected) => {
                let (_, items) = self.recap_items(since);
                let when = protocol::chrono_like(since).unwrap_or_default();
                if !items.is_empty() {
                    self.draw_list(
                        frame,
                        body,
                        &format!(" ⬢ While you were away, since {when} "),
                        &items,
                        selected.min(items.len() - 1),
                        bindings::CHOOSE_LIST_KEYS,
                    );
                }
            }
            Mode::MoveTo(window, selected) => {
                let (_, items) = self.move_to_items();
                self.draw_list(
                    frame,
                    body,
                    &format!(" ⬢ Move window {window} to "),
                    &items,
                    selected,
                    bindings::MOVE_LIST_KEYS,
                );
            }
            Mode::Hives(selected) => {
                let (names, mut items) = self.hive_items();
                if names.is_empty() {
                    items.push(menu::MenuItem {
                        key: ' ',
                        title: "no hives yet".into(),
                        hint: "s saves the running sessions as one".into(),
                        danger: false,
                        apart: false,
                        color: None,
                        group: None,
                        marks: Vec::new(),
                    });
                }
                self.draw_list(
                    frame,
                    body,
                    " ⬢ Hives ",
                    &items,
                    selected.min(items.len() - 1),
                    bindings::HIVE_LIST_KEYS,
                );
            }
            Mode::Jump => self.draw_jump(frame),
            Mode::Accounts(selected) => {
                let (_, items) = self.account_items();
                self.draw_list(
                    frame,
                    body,
                    " ⬢ Accounts ",
                    &items,
                    selected.min(items.len().saturating_sub(1)),
                    bindings::ACCOUNT_LIST_KEYS,
                );
            }
            Mode::AgentAccount(selected) => {
                let title = match &self.agent_start {
                    Some(AgentStart {
                        keeper: Some((place, _)),
                        ..
                    }) => format!(
                        " {} Keeper {}: which account? ",
                        crate::keeper::MARK,
                        place.name
                    ),
                    Some(start) if !start.panes.is_empty() => {
                        format!(" ⬢ {} of the template: which account? ", start.tools[0])
                    }
                    _ if self.agent_in_pane() => {
                        " ⬢ New agent in this pane: which account? ".to_owned()
                    }
                    _ => " ⬢ New agent in a new window: which account? ".to_owned(),
                };
                let (_, items) = self.agent_start_items();
                self.draw_list(
                    frame,
                    body,
                    &title,
                    &items,
                    selected.min(items.len().saturating_sub(1)),
                    bindings::AGENT_START_KEYS,
                );
            }
            Mode::Prefix(_) | Mode::Normal | Mode::Repeat(..) | Mode::Copy | Mode::Sidebar(_) => {}
        }
        self.draw_banner(frame);
    }

    /// The session's name in the middle of the screen for a moment after a
    /// client switched here (`Caps::banner`), over everything else.
    fn draw_banner(&self, frame: &mut Frame) {
        let Some((text, at, since)) = &self.banner else {
            return;
        };
        if since.elapsed() >= BANNER_FOR {
            return;
        }
        let t = theme::current();
        let area = frame.area();
        let label = format!("⬢ {text}");
        let width = (label.chars().count() as u16 + 8).min(area.width);
        let height = 3.min(area.height);
        // The middle of the screen, or of its top or bottom third.
        let third = area.height / 3;
        let (top, span) = match at {
            crate::config::BannerAt::Middle => (area.y, area.height),
            crate::config::BannerAt::Top => (area.y, third),
            crate::config::BannerAt::Bottom => (area.bottom() - third, third),
        };
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            top + span.saturating_sub(height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(t.accent));
        frame.render_widget(
            Paragraph::new(Line::styled(
                label,
                Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
            ))
            .alignment(ratatui::layout::Alignment::Center)
            .block(block),
            rect,
        );
    }

    /// Reads the config and the plugins again; the control bar says how
    /// that went.
    fn reload_config(&mut self) {
        let (config, error) = Config::load();
        self.config = config;
        self.apply_theme();
        self.sync_boot();
        self.load_plugins();
        self.flash = Some(match (error, self.config.hook_problems()) {
            (Some(e), _) => format!("config has an error, using defaults: {e}"),
            (None, Some(problem)) => problem,
            (None, None) => "config reloaded".into(),
        });
    }

    /// Every account of every agent, grouped by agent, with what uses it:
    /// ● new shells of this session, ▸ the focused agent.
    fn account_items(&self) -> (Vec<crate::account::Account>, Vec<menu::MenuItem>) {
        let Ok(store) = crate::account::Store::here() else {
            return (Vec::new(), Vec::new());
        };
        let focused = self.panes.get(&self.ws.focus);
        // What each account has used, as last measured: read once here,
        // never per account, and never asked of Anthropic from the loop.
        let numbers = crate::usage::cached(ACCOUNTS_MEASURED).unwrap_or_default();
        let mut accounts = Vec::new();
        let mut items = Vec::new();
        for tool in crate::account::TOOLS {
            let default = store.default_of(tool);
            for account in store.listed(tool) {
                let session = self
                    .accounts
                    .get(*tool)
                    .map_or(account.name == default, |name| *name == account.name);
                let agent = focused.is_some_and(|pane| {
                    pane.program().as_deref() == Some(*tool)
                        && pane
                            .accounts
                            .get(*tool)
                            .map_or(account.is_standard(), |name| *name == account.name)
                });
                let mut hint = match (&account.url, store.identity(&account)) {
                    (None, Some(who)) => who.shown,
                    _ => account.kind(),
                };
                if !store.logged_in(&account) {
                    match store.last_identity(&account) {
                        Some(was) if hint != was.shown => {
                            hint = format!("{hint} · not logged in (was {})", was.shown);
                        }
                        _ => hint.push_str(" · not logged in"),
                    }
                }
                if let Some(ends) = crate::login::login_ends_soon(&store, &account) {
                    let when = crate::usage::reset_label(ends, crate::persist::now());
                    hint.push_str(&format!(" · login ends {when}"));
                }
                if let Some(window) = crate::usage::numbers_for(&numbers, tool, &account.name)
                    .and_then(crate::usage::deciding)
                {
                    hint.push_str(&format!(" · {}", crate::usage::window_label(window)));
                }
                if let Some(until) = store.used_up_until(&account) {
                    hint.push_str(&format!(" · used up until {until}"));
                }
                let marks = format!(
                    "{}{}",
                    if agent { "▸" } else { " " },
                    if session { "●" } else { " " }
                );
                items.push(menu::MenuItem {
                    key: char::from_digit((items.len() as u32 + 1) % 10, 10).unwrap_or(' '),
                    title: format!(
                        "{marks} {}{}",
                        store.label(&account),
                        if account.name == default {
                            " (standard)"
                        } else {
                            ""
                        }
                    ),
                    hint,
                    danger: false,
                    apart: false,
                    color: None,
                    group: Some((*tool).to_owned()),
                    marks: Vec::new(),
                });
                accounts.push(account);
            }
        }
        (accounts, items)
    }

    /// The account list: Enter puts the focused agent into the chosen
    /// account, starting a new conversation when changing agents. With
    /// a shell in front (and with `u`) it chooses for new shells; `d`
    /// makes it the standard of this machine (`imkr account default`).
    fn accounts_key(&mut self, key: KeyEvent, selected: usize) {
        let (accounts, _) = self.account_items();
        let count = accounts.len().max(1);
        let selected = selected.min(count - 1);
        let chosen = |i: usize| accounts.get(i).cloned();
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Accounts((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Accounts((selected + 1) % count);
                return;
            }
            KeyCode::Enter => chosen(selected).map(|a| (a, true)),
            KeyCode::Char('u') => chosen(selected).map(|a| (a, false)),
            KeyCode::Char('d') => {
                if let Some(account) = chosen(selected) {
                    self.mode = Mode::Normal;
                    self.flash = Some(set_machine_default(&account));
                }
                return;
            }
            KeyCode::Char(c) => c
                .to_digit(10)
                .and_then(|d| chosen((d as usize + 9) % 10))
                .map(|a| (a, true)),
            _ => None,
        };
        let Some((account, now)) = pick else {
            return;
        };
        self.mode = Mode::Normal;
        let focus = self.ws.focus;
        let runs_it = self.panes.get(&focus).is_some_and(|p| {
            p.program()
                .as_deref()
                .is_some_and(|tool| crate::account::TOOLS.contains(&tool))
        });
        let same_tool = self
            .panes
            .get(&focus)
            .is_some_and(|p| p.program().as_deref() == Some(account.tool.as_str()));
        let pane = (now && runs_it).then_some(focus);
        let request = Request::UseAccount {
            tool: account.tool.clone(),
            name: account.name.clone(),
            pane,
        };
        self.flash = Some(match self.request(request) {
            Ok(_) if pane.is_some() => {
                format!(
                    "starts {} in account {} ({})",
                    account.tool,
                    account.name,
                    if same_tool {
                        "same conversation"
                    } else {
                        "new conversation"
                    }
                )
            }
            Ok(_) => format!(
                "new shells of this session use {} account {}",
                account.tool, account.name
            ),
            Err(e) => e,
        });
    }

    /// `Ctrl+B k`: a new window with an agent. With more than one account
    /// logged in, asks which one; with one, starts it right away.
    fn new_agent(&mut self) {
        let tools: Vec<String> = crate::account::TOOLS
            .iter()
            .filter(|tool| on_path(tool))
            .map(|tool| (*tool).to_owned())
            .collect();
        if tools.is_empty() {
            self.flash = Some("neither claude nor codex is installed here".into());
            return;
        }
        self.ask_agent_account(AgentStart {
            tools,
            panes: Vec::new(),
            keeper: None,
        });
    }

    /// Asks which account `start` begins in (`Mode::AgentAccount`), with
    /// the default of its first agent selected; with only one account
    /// logged in, starts in it without asking.
    fn ask_agent_account(&mut self, start: AgentStart) {
        self.agent_start = Some(start);
        let (accounts, _) = self.agent_start_items();
        let Ok(store) = crate::account::Store::here() else {
            self.agent_start = None;
            return;
        };
        let usable: Vec<usize> = (0..accounts.len())
            .filter(|&i| store.logged_in(&accounts[i]))
            .collect();
        if let [only] = usable.as_slice() {
            let account = accounts[*only].clone();
            self.start_agent(&account);
            return;
        }
        let tool = self.agent_start.as_ref().map(|s| s.tools[0].clone());
        let default = tool.as_deref().map(|tool| store.default_of(tool));
        let selected = accounts
            .iter()
            .position(|a| Some(&a.tool) == tool.as_ref() && Some(&a.name) == default.as_ref())
            .unwrap_or(0);
        self.mode = Mode::AgentAccount(selected);
    }

    /// The accounts a waiting agent can start in, by agent: logged in ones
    /// as they are, the others with why not.
    fn agent_start_items(&self) -> (Vec<crate::account::Account>, Vec<menu::MenuItem>) {
        let (Some(start), Ok(store)) = (&self.agent_start, crate::account::Store::here()) else {
            return (Vec::new(), Vec::new());
        };
        let mut accounts = Vec::new();
        let mut items = Vec::new();
        for tool in &start.tools {
            let default = store.default_of(tool);
            for account in store.listed(tool) {
                let mut hint = match (&account.url, store.identity(&account)) {
                    (None, Some(who)) => who.shown,
                    (None, None) if account.is_standard() => format!("~/.{tool}"),
                    _ => account.kind(),
                };
                if store.login_dead(&account) {
                    hint.push_str(" · logged out");
                } else if !store.logged_in(&account) {
                    hint.push_str(" · not logged in");
                }
                if let Some(ends) = crate::login::login_ends_soon(&store, &account) {
                    let when = crate::usage::reset_label(ends, crate::persist::now());
                    hint.push_str(&format!(" · login ends {when}"));
                }
                if let Some(until) = store.used_up_until(&account) {
                    hint.push_str(&format!(" · used up until {until}"));
                }
                let name = store.label(&account);
                items.push(menu::MenuItem {
                    key: char::from_digit((items.len() as u32 + 1) % 10, 10).unwrap_or(' '),
                    title: format!(
                        "{name}{}",
                        if account.name == default {
                            " (standard)"
                        } else {
                            ""
                        }
                    ),
                    hint,
                    danger: false,
                    apart: false,
                    color: None,
                    group: Some(tool.clone()),
                    marks: Vec::new(),
                });
                accounts.push(account);
            }
        }
        (accounts, items)
    }

    /// The account choice for a waiting agent: Enter or its number starts
    /// it there; Esc drops a new window's, and starts a template's as the
    /// template says, in the default account.
    fn agent_account_key(&mut self, key: KeyEvent, selected: usize) {
        let (accounts, _) = self.agent_start_items();
        let count = accounts.len().max(1);
        let selected = selected.min(count - 1);
        let chosen = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                if let Some(start) = self.agent_start.take() {
                    for (id, command) in start.panes {
                        let _ = self.type_into(id, &command, true);
                    }
                }
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::AgentAccount((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::AgentAccount((selected + 1) % count);
                return;
            }
            // This pane or a new window, for a new agent; until imkr ends.
            KeyCode::Char('p') => {
                if self
                    .agent_start
                    .as_ref()
                    .is_some_and(|s| s.panes.is_empty() && s.keeper.is_none())
                {
                    let other = if self.agent_in_pane() {
                        "window"
                    } else {
                        "pane"
                    };
                    self.config.new_agent_in = other.into();
                }
                return;
            }
            KeyCode::Enter => accounts.get(selected).cloned(),
            KeyCode::Char(c) => c
                .to_digit(10)
                .and_then(|d| accounts.get((d as usize + 9) % 10).cloned()),
            _ => None,
        };
        if let Some(account) = chosen {
            self.mode = Mode::Normal;
            self.start_agent(&account);
        }
    }

    /// Starts the waiting agent in `account`: in a new window named after
    /// it, or in the template's panes of that agent. Typed into the shell
    /// as `imkr account run`, like a switch, so the pane notes the account.
    fn start_agent(&mut self, account: &crate::account::Account) {
        let Some(start) = self.agent_start.take() else {
            return;
        };
        if let Some((place, dir)) = start.keeper {
            self.launch_keeper(place, dir, Some(account));
            return;
        }
        let tool = account.tool.clone();
        let mut panes = start.panes;
        if panes.is_empty()
            && self.agent_in_pane()
            && let Some(id) = self.pane_for_agent()
        {
            panes.push((id, self.config.agent_command(&tool)));
        }
        if panes.is_empty() {
            let Some(n) = self.free_workspace() else {
                self.flash = Some("all 9 windows are in use".into());
                return;
            };
            self.switch_workspace(n);
            if self.workspace != n {
                return;
            }
            let _ = self.rename(RenameTarget::Workspace(n), Some(tool.clone()));
            panes.push((self.ws.focus, self.config.agent_command(&tool)));
        }
        for (id, command) in panes {
            if let Some(pane) = self.panes.get_mut(&id) {
                set_account(&mut pane.accounts, &tool, &account.name);
            }
            let line = format!(
                "{} account run {} -- {command}",
                crate::client::sh_quote(&imkr_path()),
                crate::client::sh_quote(&format!("{tool}:{}", account.name)),
            );
            let _ = self.type_into(id, &line, true);
        }
        self.flash = Some(format!(
            "{tool} starts in account {}",
            crate::account::Store::here()
                .map(|store| crate::account::shown(&store, account))
                .unwrap_or_else(|_| account.name.clone())
        ));
        // A template with another agent waiting: its account next.
        if let Some(rest) = self.waiting_agents.take() {
            self.ask_agent_account(rest);
        }
    }

    /// Starts keeper session `place` in `dir` (#9291): on this machine in
    /// the account chosen like for `Ctrl+B k` when more than one is logged
    /// in, elsewhere in the default one there.
    fn start_keeper(&mut self, place: Place, dir: &str) {
        let tool = self.config.default_agent.clone();
        if place.host.is_some() || !crate::account::TOOLS.contains(&tool.as_str()) {
            self.launch_keeper(place, dir.to_owned(), None);
            return;
        }
        self.ask_agent_account(AgentStart {
            tools: vec![tool],
            panes: Vec::new(),
            keeper: Some((place, dir.to_owned())),
        });
    }

    /// Runs `imkr keeper` for `place` in the background, which starts the
    /// agent, waits until it is ready and gives it the skill; then goes
    /// there. An agent that asks something first is the user's to answer:
    /// it goes there, too.
    fn launch_keeper(
        &mut self,
        place: Place,
        dir: String,
        account: Option<&crate::account::Account>,
    ) {
        let mut args: Vec<String> = Vec::new();
        if let Some(host) = &place.host {
            args.extend(["--host".into(), host.clone()]);
        }
        args.extend(["keeper".into(), place.name.clone(), "--dir".into(), dir]);
        if let Some(account) = account {
            args.extend([
                "--account".into(),
                format!("{}:{}", account.tool, account.name),
            ]);
        }
        let target = match &place.host {
            Some(host) => format!("{host}:{}", place.name),
            None => place.name.clone(),
        };
        self.flash = Some(format!(
            "{} keeper {target} starts, its agent getting ready …",
            crate::keeper::MARK
        ));
        let socket = self.socket.clone();
        thread::spawn(move || {
            let out = std::process::Command::new(imkr_path())
                .args(&args)
                .env_remove("IMKR_PANE")
                .stdin(std::process::Stdio::null())
                .output();
            let (go, text) = match out {
                Ok(out) if out.status.success() => (true, None),
                Ok(out) => {
                    let error = String::from_utf8_lossy(&out.stderr)
                        .trim()
                        .trim_start_matches("Error: ")
                        .replace('\n', " · ");
                    (error.contains("waiting for an answer"), Some(error))
                }
                Err(e) => (false, Some(format!("imkr keeper did not run: {e}"))),
            };
            if go {
                let _ = crate::client::request_at(&socket, Request::Go { target });
            }
            if let Some(text) = text {
                let _ = crate::client::request_at(&socket, Request::Flash { text });
            }
        });
    }

    /// Whether `Ctrl+B k` starts in the focused pane, see
    /// `Config::new_agent_in`.
    fn agent_in_pane(&self) -> bool {
        self.config.new_agent_in != "window"
    }

    /// The pane a new agent starts in, in this window: the focused one
    /// when its shell waits for a command, else a new one beside it.
    /// `None` when there is no room, or a popup is shown.
    fn pane_for_agent(&mut self) -> Option<PaneId> {
        if self.shown_popup().is_some() {
            return None;
        }
        let focus = self.ws.focus;
        let pane = self.panes.get(&focus)?;
        let argv = pane.foreground_argv();
        if !argv.is_empty() && agent::is_shell(&argv) && agent::agent_name(&argv).is_none() {
            return Some(focus);
        }
        self.split(Axis::Row);
        (self.ws.focus != focus).then_some(self.ws.focus)
    }

    /// The list shown now, if one is: its items and the one selected.
    fn list_state(&self) -> Option<(Vec<menu::MenuItem>, usize)> {
        Some(match self.mode {
            Mode::Sessions(s) => (self.session_items().1, s),
            Mode::Agents(s) => (self.agent_choices().1, s),
            Mode::Windows(s) => (self.window_items().1, s),
            Mode::Panes(s) => (self.pane_items().1, s),
            Mode::Hives(s) => (self.hive_items().1, s),
            Mode::MoveTo(_, s) => (self.move_to_items().1, s),
            Mode::Marks(s) => (self.mark_items(), s),
            Mode::NewWindowWhere(s) => {
                let mut items = self.session_items().1;
                items.retain(|item| !item.apart);
                (items, s)
            }
            Mode::NewSessionWhere(s) => (self.machine_choices().1, s),
            Mode::NewSessionTemplate(s) => (self.template_choices().1, s),
            _ => return None,
        })
    }

    fn set_list_selected(&mut self, i: usize) {
        match &mut self.mode {
            Mode::Sessions(s)
            | Mode::Agents(s)
            | Mode::Windows(s)
            | Mode::Panes(s)
            | Mode::Hives(s)
            | Mode::Marks(s)
            | Mode::NewWindowWhere(s)
            | Mode::NewSessionWhere(s)
            | Mode::NewSessionTemplate(s)
            | Mode::MoveTo(_, s) => *s = i,
            _ => {}
        }
    }

    /// The search in every list: `/` starts it, typing narrows the list,
    /// the arrows move through what matches, Enter picks, Esc clears the
    /// search and then closes the list. False when the key is handled.
    fn list_key(&mut self, key: KeyEvent) -> bool {
        let Some((items, selected)) = self.list_state() else {
            self.list_query = None;
            return true;
        };
        let Some(mut query) = self.list_query.clone() else {
            if key.code == KeyCode::Char('/') {
                self.list_query = Some(String::new());
                return false;
            }
            return true;
        };
        let visible: Vec<usize> = (0..items.len())
            .filter(|&i| list_matches(&items[i], &query))
            .collect();
        let at = visible.iter().position(|&i| i == selected);
        match key.code {
            KeyCode::Esc if query.is_empty() => {
                self.list_query = None;
                self.mode = Mode::Normal;
            }
            KeyCode::Esc => self.list_query = Some(String::new()),
            KeyCode::Up | KeyCode::Down | KeyCode::Tab if !visible.is_empty() => {
                let n = visible.len();
                let next = match (key.code, at) {
                    (KeyCode::Up, Some(at)) => (at + n - 1) % n,
                    (_, Some(at)) => (at + 1) % n,
                    (_, None) => 0,
                };
                self.set_list_selected(visible[next]);
            }
            KeyCode::Enter => {
                let Some(&pick) = at.map(|at| &visible[at]).or(visible.first()) else {
                    return false;
                };
                self.set_list_selected(pick);
                self.list_query = None;
                // The list itself takes it from here.
                return true;
            }
            KeyCode::Backspace => {
                query.pop();
                self.list_query = Some(query);
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                query.push(c);
                if let Some(&first) = (0..items.len())
                    .filter(|&i| list_matches(&items[i], &query))
                    .collect::<Vec<_>>()
                    .first()
                {
                    self.set_list_selected(first);
                }
                self.list_query = Some(query);
            }
            _ => {}
        }
        false
    }

    /// Draws a list, narrowed to what matches the search if there is one,
    /// with `/` among its keys.
    /// The inbox: the list above, the selected agent's question below
    /// with the answer typed so far.
    fn draw_inbox(&self, frame: &mut Frame, body: Rect, selected: usize) {
        let (targets, mut items) = self.inbox_items();
        if items.is_empty() {
            items.push(menu::MenuItem {
                key: ' ',
                title: "nothing waits for you".into(),
                hint: "no agent asks or is done, here or elsewhere".into(),
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            });
        }
        // Once the agent selected left the list, the one in its place, but
        // `inbox_key` sends nothing until it is chosen.
        let selected = self
            .inbox_selected(&targets, selected)
            .unwrap_or(selected)
            .min(items.len() - 1);
        let tail = targets
            .get(selected)
            .map(|(_, tail, _)| tail.as_str())
            .unwrap_or_default();
        let lines = tail.lines().count() as u16;
        let ask = if targets.is_empty() { 0 } else { lines + 3 };
        let ask = ask.min(body.height / 2);
        let list = Rect {
            height: body.height - ask,
            ..body
        };
        let body = Rect {
            height: body.height.saturating_sub(1),
            ..body
        };
        menu::draw_choices(
            frame,
            list,
            " ⬢ Inbox ",
            &items,
            selected,
            bindings::INBOX_KEYS,
        );
        if ask == 0 {
            return;
        }
        let t = theme::current();
        let width = body.width.saturating_sub(4).min(110);
        let area = Rect {
            x: body.x + (body.width - width) / 2,
            y: body.y + body.height - ask,
            width,
            height: ask,
        };
        let title = items[selected].title.clone();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(if items[selected].danger {
                t.danger
            } else {
                t.accent
            }))
            .title(format!(" {title} "))
            .padding(Padding::horizontal(1));
        let mut text: Vec<Line> = tail
            .lines()
            .map(|line| Line::from(line.to_owned()))
            .collect();
        let message = matches!(targets.get(selected), Some((InboxAt::Message(_), ..)));
        let answer = if message {
            Span::styled(
                "Enter accept: typed in like your own message · x decline",
                Style::new().fg(t.subtle),
            )
        } else if self.inbox_answer.is_empty() {
            Span::styled(
                if items[selected].danger {
                    "type the answer, or a digit for that option"
                } else {
                    "type the next prompt"
                },
                Style::new().fg(t.subtle),
            )
        } else {
            Span::raw(self.inbox_answer.clone())
        };
        text.push(Line::from(vec![
            Span::styled("› ", Style::new().fg(t.accent)),
            answer,
        ]));
        let skip = (text.len() as u16).saturating_sub(ask.saturating_sub(2));
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new(text).block(block).scroll((skip, 0)), area);
    }

    fn draw_crew(&self, frame: &mut Frame, body: Rect, selected: usize) {
        let rows = self.crew_rows();
        let mut items: Vec<menu::MenuItem> = rows.iter().map(|row| row.item.clone()).collect();
        if items.is_empty() {
            items.push(menu::MenuItem {
                key: ' ',
                title: "no agent has messaged another yet".into(),
                hint: "imkr msg ADDRESS TEXT from an agent starts it".into(),
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            });
        }
        let selected = selected.min(items.len() - 1);
        let preview = rows
            .get(selected)
            .map(|row| row.preview.as_str())
            .unwrap_or_default();
        let lines = preview.lines().count() as u16;
        let shown = if preview.is_empty() {
            0
        } else {
            (lines + 2).min(body.height / 2)
        };
        let list = Rect {
            height: body.height - shown,
            ..body
        };
        menu::draw_choices(
            frame,
            list,
            " ⬢ Orchestration ",
            &items,
            selected,
            bindings::CREW_KEYS,
        );
        if shown == 0 {
            return;
        }
        let t = theme::current();
        let body = Rect {
            height: body.height.saturating_sub(1),
            ..body
        };
        let width = body.width.saturating_sub(4).min(120);
        let area = Rect {
            x: body.x + (body.width - width) / 2,
            y: body.y + body.height - shown,
            width,
            height: shown,
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(if items[selected].danger {
                t.danger
            } else {
                t.accent
            }))
            .title(format!(" {} ", items[selected].title.trim()))
            .padding(Padding::horizontal(1));
        let text: Vec<Line> = preview
            .lines()
            .map(|line| Line::from(line.to_owned()))
            .collect();
        let skip = (text.len() as u16).saturating_sub(shown.saturating_sub(2));
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new(text).block(block).scroll((skip, 0)), area);
    }

    fn draw_list(
        &self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        items: &[menu::MenuItem],
        selected: usize,
        keys: &[bindings::KeyHint],
    ) {
        let mut keys = keys.to_vec();
        keys.insert(keys.len().saturating_sub(1), ("/", "search"));
        let Some(query) = &self.list_query else {
            let selected = selected.min(items.len().saturating_sub(1));
            menu::draw_choices(frame, area, title, items, selected, &keys);
            return;
        };
        let mut shown = Vec::new();
        let mut at = 0;
        for (i, item) in items.iter().enumerate() {
            if list_matches(item, query) {
                if i == selected {
                    at = shown.len();
                }
                shown.push(item.clone());
            }
        }
        if shown.is_empty() {
            shown.push(menu::MenuItem {
                key: ' ',
                title: "no match".into(),
                hint: "Esc clears the search".into(),
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            });
        }
        let title = format!("{title}· /{query}▏ ");
        menu::draw_choices(frame, area, &title, &shown, at, &keys);
    }

    fn menu_items(&self) -> Vec<menu::MenuItem> {
        let shells = self.panes.len();
        MENU.iter()
            .map(|&(key, entry)| match entry {
                MenuEntry::Detach => menu::MenuItem {
                    key,
                    title: "Detach".into(),
                    hint: "shells keep running, `imkr` brings you back".into(),
                    danger: false,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                },
                MenuEntry::ClosePane => menu::MenuItem {
                    key,
                    title: format!("Close pane {}", self.ws.focus),
                    hint: "ends the program running in it".into(),
                    danger: true,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                },
                MenuEntry::EndSession => menu::MenuItem {
                    key,
                    title: "End session".into(),
                    hint: format!(
                        "closes all {shells} {}",
                        if shells == 1 { "shell" } else { "shells" }
                    ),
                    danger: true,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                },
            })
            .collect()
    }

    /// The name prompt in the middle of the screen, with the terminal cursor
    /// at the end of the text.
    fn draw_prompt(&self, frame: &mut Frame, area: Rect) {
        let Some(prompt) = &self.prompt else { return };
        let title = match &prompt.purpose {
            PromptFor::Rename(RenameTarget::Pane(id)) => format!(" Name pane {id} "),
            PromptFor::Rename(RenameTarget::Workspace(n)) => format!(" Name window {n} "),
            PromptFor::NewWindow { window, .. } => format!(" Name new window {window} "),
            PromptFor::Search { forward: true } => " Search down ".to_owned(),
            PromptFor::Search { forward: false } => " Search up ".to_owned(),
            PromptFor::SessionDir(place, start) => {
                let what = match start {
                    NewStart::Keeper => "keeper ",
                    _ => "",
                };
                match &place.host {
                    Some(host) => format!(" Directory of {what}{} on {host} ", place.name),
                    None => format!(" Directory of {what}{} ", place.name),
                }
            }
            PromptFor::NewSession(None) => " New session ".to_owned(),
            PromptFor::NewSession(Some(host)) => format!(" New session on {host} "),
            PromptFor::MoveWindow(n) => format!(" Move window {n} to session "),
            PromptFor::Worktree => " New window in a git worktree, branch ".to_owned(),
            PromptFor::ReviewNote => " Note on this line ".to_owned(),
            PromptFor::SaveLayout => " Save this window's layout as ".to_owned(),
            PromptFor::SaveHive => " Save running sessions as hive ".to_owned(),
            PromptFor::RenameHive(old) => format!(" Rename hive {old} "),
            PromptFor::RenameSession(old) => format!(" Rename session {old} "),
        };
        let accent = theme::current().accent;
        let hint = Style::new().add_modifier(Modifier::DIM);
        let width = (MAX_NAME as u16 + 8).max(72);
        // A long directory shows its end, where the typing is.
        let room = usize::from(width.saturating_sub(9));
        let count = prompt.text.chars().count();
        let shown = if count > room {
            let tail: String = prompt.text.chars().skip(count + 1 - room).collect();
            format!("…{tail}")
        } else {
            prompt.text.clone()
        };
        let mut lines = vec![
            Line::from(vec![
                Span::styled("› ", Style::new().fg(accent).add_modifier(Modifier::BOLD)),
                Span::raw(shown.clone()),
            ]),
            Line::default(),
            Line::styled(
                match prompt.purpose {
                    PromptFor::Rename(_) => "Enter save · empty clears the name · Esc cancel",
                    PromptFor::NewWindow { .. } => "Enter save · Esc closes the window again",
                    PromptFor::Search { .. } => "Enter find · then n next, N previous · Esc cancel",
                    PromptFor::NewSession(_) => "Enter start and switch · letters, digits, - and _",
                    PromptFor::SessionDir(..) => {
                        "Enter start · Tab completes · ↑↓ choose · Ctrl+W up · Esc cancel"
                    }
                    PromptFor::MoveWindow(_) => "Enter move · a new name starts it · Esc cancel",
                    PromptFor::RenameSession(_) => "Enter rename · letters, digits, - and _",
                    PromptFor::SaveHive => "Enter save · letters, digits, - and _ · Esc cancel",
                    PromptFor::RenameHive(_) => "Enter rename · letters, digits, - and _",
                    PromptFor::Worktree => {
                        "Enter open · new branch from here, or the one of that name · Esc cancel"
                    }
                    PromptFor::ReviewNote => "Enter keep · empty removes it · Esc cancel",
                    PromptFor::SaveLayout => "Enter save · the same name replaces it · Esc cancel",
                },
                hint,
            ),
        ];
        if let PromptFor::SessionDir(place, _) = &prompt.purpose {
            // The directories it may complete to, between text and hint.
            let mut listed = Vec::new();
            match self.dir_choices() {
                None => listed.push(Line::styled(
                    format!("  listing on {}…", place.host.as_deref().unwrap_or("")),
                    hint,
                )),
                Some(choices) => {
                    for (i, name) in choices.iter().take(DIR_ROWS).enumerate() {
                        let style = if self.dir_pick == Some(i) {
                            Style::new().fg(theme::current().on_accent).bg(accent)
                        } else {
                            Style::new()
                        };
                        listed.push(Line::styled(format!("  {name}/"), style));
                    }
                    if choices.len() > DIR_ROWS {
                        listed.push(Line::styled(
                            format!("  … {} more", choices.len() - DIR_ROWS),
                            hint,
                        ));
                    }
                }
            }
            if !listed.is_empty() {
                listed.push(Line::default());
                lines.splice(2..2, listed);
            }
        }
        let popup = centered(area, width, lines.len() as u16 + 2);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(accent))
            .title(Span::styled(
                title,
                Style::new().fg(accent).add_modifier(Modifier::BOLD),
            ))
            .padding(Padding::horizontal(2));
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(Paragraph::new(lines).block(block), popup);
        let x = inner.x + 2 + shown.chars().count() as u16;
        frame.set_cursor_position(Position::new(
            x.min(inner.right().saturating_sub(1)),
            inner.y,
        ));
    }

    /// A warning box in the middle of the screen, asking to confirm `action`.
    fn draw_confirm(&self, frame: &mut Frame, area: Rect, action: Action) {
        let shells = self.panes.len();
        let target = || self.confirm_target.clone().unwrap_or_default();
        let (title, lines) = match action {
            Action::ClosePane(id) => (
                " Close pane ",
                vec![Line::from(format!(
                    "Close pane {id} and end the program running in it?"
                ))],
            ),
            Action::CloseWorkspace(n) => {
                let ws = self.workspace_ref(n);
                let count = ws.map_or(0, |ws| ws.panes().len());
                let name = ws
                    .and_then(|ws| ws.name.clone())
                    .map(|name| format!(" ({name})"))
                    .unwrap_or_default();
                (
                    " Close window ",
                    vec![Line::from(format!(
                        "Close window {n}{name} and end the {count} {} in it?",
                        if count == 1 { "program" } else { "programs" }
                    ))],
                )
            }
            Action::KillServer => (
                " Quit imkr ",
                vec![
                    Line::from(format!(
                        "End the session and all {shells} {} in it?",
                        if shells == 1 { "shell" } else { "shells" }
                    )),
                    Line::from(Span::styled(
                        "To keep them running, detach with ^B q instead.",
                        Style::new().add_modifier(Modifier::DIM),
                    )),
                ],
            ),
            Action::EndSession => (
                " End session ",
                vec![
                    Line::from(format!(
                        "End session {} and every program running in it?",
                        target()
                    )),
                    Line::from(Span::styled(
                        "Its layout goes into the hive `last`, ^B H brings it back.",
                        Style::new().add_modifier(Modifier::DIM),
                    )),
                ],
            ),
            Action::ForgetSession => (
                " Forget session ",
                vec![
                    Line::from(format!(
                        "Forget session {}? It does not run, its layout is deleted.",
                        target()
                    )),
                    Line::from(Span::styled(
                        "Hives that hold it keep it.",
                        Style::new().add_modifier(Modifier::DIM),
                    )),
                ],
            ),
            Action::DeleteHive => (
                " Delete hive ",
                vec![Line::from(format!(
                    "Delete the hive {}? Running sessions keep running.",
                    target()
                ))],
            ),
            Action::SwitchHive => (" Switch hive ", {
                let mut lines = if self.confirm_list.is_empty() {
                    vec![Line::from(format!(
                        "Switch to the hive {}? Nothing else runs, nothing ends.",
                        target()
                    ))]
                } else {
                    let mut lines = vec![Line::from(format!(
                        "Switch to the hive {}? These sessions end, into the hive `last`:",
                        target()
                    ))];
                    for name in self.confirm_list.iter().take(8) {
                        lines.push(Line::from(format!("  {name}")));
                    }
                    if self.confirm_list.len() > 8 {
                        lines.push(Line::from(format!(
                            "  … {} more",
                            self.confirm_list.len() - 8
                        )));
                    }
                    lines
                };
                // The hive left behind is saved as it is now (#507).
                if let Some(active) = persist::active_hive()
                    .filter(|a| Some(a.as_str()) != self.confirm_target.as_deref())
                {
                    lines.insert(
                        0,
                        Line::from(format!("The hive {active} is saved first, as it is now.")),
                    );
                }
                lines
            }),
            Action::StartArchivedHere => {
                let (host, name) = target().split_once(':').map_or_else(
                    || (String::new(), target()),
                    |(h, n)| (h.to_owned(), n.to_owned()),
                );
                (
                    " Start here ",
                    vec![
                        Line::from(format!("{host} does not answer.")),
                        Line::from(format!(
                            "Start {name} on this machine, from its archived layout?"
                        )),
                        Line::from(format!(
                            "Directories {host} has and this one not become its start directory."
                        )),
                    ],
                )
            }
            Action::ReuseName => {
                let place = self.reuse.clone().unwrap_or(Place {
                    host: None,
                    name: String::new(),
                    ..Default::default()
                });
                let name = &place.name;
                let was = match self.session_info(&place) {
                    Some(info) if info.dormant.is_some() => format!(
                        "{name} {} · {} windows",
                        info.dormant_label().unwrap_or_default(),
                        info.windows
                    ),
                    _ => {
                        let when = persist::archived()
                            .iter()
                            .find(|a| a.name == *name)
                            .and_then(|a| protocol::chrono_like(a.saved_at))
                            .unwrap_or_default();
                        format!("{name} is in the archive, ended {when}")
                            .trim_end()
                            .to_owned()
                    }
                };
                let fresh = match place.host {
                    None => format!("start a new, empty {name}; the old one goes into the archive"),
                    Some(_) => format!(
                        "start a new, empty session; {name} stays as it is there, the new one gets a number"
                    ),
                };
                (
                    " Name in use ",
                    vec![
                        Line::from(format!("A session that does not run has this name: {was}.")),
                        Line::default(),
                        Line::from(vec![
                            Span::styled(" Enter ", Style::new().add_modifier(Modifier::BOLD)),
                            Span::raw(format!(" or n  {fresh}")),
                        ]),
                        Line::from(vec![
                            Span::styled(" r ", Style::new().add_modifier(Modifier::BOLD)),
                            Span::raw(format!(
                                "        bring the old {name} back, with its windows"
                            )),
                        ]),
                    ],
                )
            }
            Action::OverwriteHive => (
                " Update hive ",
                vec![Line::from(format!(
                    "Replace the hive {} with the sessions running now?",
                    target()
                ))],
            ),
            Action::AllowScreen => {
                let (who, what) = self.screen_ask.clone().unwrap_or_default();
                let doing = if what == "drive" {
                    "see this screen and drive it: move the pointer, click and type"
                } else {
                    "see this screen: take screenshots of it"
                };
                (
                    " Let an agent use this screen ",
                    vec![
                        Line::from(Span::styled(
                            who,
                            Style::new().fg(theme::current().accent).bold(),
                        )),
                        Line::from(format!("wants to {doing}.")),
                        Line::from(format!(
                            "Allowing it holds for {} minutes, for this machine only.",
                            crate::screen::GRANT_FOR.as_secs() / 60
                        )),
                        Line::from(Span::styled(
                            "Every action goes into screen.log. imkr never unlocks a \
                             locked session and never fills in a password.",
                            Style::new().add_modifier(Modifier::DIM),
                        )),
                    ],
                )
            }
        };

        let warning = Style::new()
            .fg(theme::current().danger)
            .add_modifier(Modifier::BOLD);
        let mut text = lines;
        text.push(Line::default());
        if action == Action::ReuseName {
            text.push(Line::from(vec![
                Span::styled("any other key", Style::new().add_modifier(Modifier::BOLD)),
                Span::raw(" cancel"),
            ]));
        } else {
            text.push(Line::from(vec![
                Span::styled(
                    " y ",
                    Style::new()
                        .fg(theme::current().on_accent)
                        .bg(theme::current().danger)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" yes    "),
                Span::styled("any other key", Style::new().add_modifier(Modifier::BOLD)),
                Span::raw(" cancel"),
            ]));
        }

        let width = text.iter().map(Line::width).max().unwrap_or(0) as u16 + 6;
        let height = text.len() as u16 + 2;
        let popup = centered(area, width, height);

        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(warning)
            .title(Span::styled(format!(" ⚠{title}"), warning))
            .padding(Padding::horizontal(2));
        frame.render_widget(Clear, popup);
        frame.render_widget(Paragraph::new(text).block(block), popup);
    }

    /// One bar line: control bar and workspace tabs on the left, the path
    /// on the right, whichever of them the settings put on `side`.
    /// What focus mode keeps of the bars: the control line while a menu or
    /// the prefix is up, and a corner note when an agent elsewhere waits.
    fn draw_focus_overlay(&self, frame: &mut Frame, screen: Rect) {
        if !matches!(self.mode, Mode::Normal) {
            let side = self.config.bars.control();
            let y = match side {
                Placement::Top => screen.y,
                _ => screen.bottom().saturating_sub(1),
            };
            let line = Rect {
                y,
                height: 1.min(screen.height),
                ..screen
            };
            frame.render_widget(Clear, line);
            self.draw_bar(frame, line, side);
        }
        let waiting = self
            .panes
            .keys()
            .filter(|&&id| id != self.ws.focus)
            .filter(|&&id| self.shown_state(id) == Some(AgentState::Blocked))
            .count();
        if waiting > 0 {
            let text = format!(" {} {waiting} waiting ", AgentState::Blocked.symbol());
            let width = (text.chars().count() as u16).min(screen.width);
            let area = Rect {
                x: screen.right() - width,
                y: screen.y,
                width,
                height: 1.min(screen.height),
            };
            let t = theme::current();
            frame.render_widget(
                Paragraph::new(text).style(Style::new().fg(t.on_accent).bg(t.danger)),
                area,
            );
        }
    }

    fn draw_bar(&self, frame: &mut Frame, area: Rect, side: Placement) {
        let bars = &self.config.bars;
        let t = theme::current();
        let hint = Style::new().fg(t.muted);
        // The bar gets a surface of its own, set apart from the panes.
        frame.render_widget(Block::new().style(Style::new().bg(t.surface)), area);
        let control = bars.control() == side;

        let mut spans = Vec::new();
        if control {
            spans.push(Span::styled(badge_text(self.keeper), badge_style()));
            spans.push(Span::raw(" "));
        }
        if bars.tabs == side {
            spans.extend(self.tab_spans());
            if self.free_workspace().is_some() {
                spans.push(Span::styled(NEW_TAB, Style::new().fg(t.success)));
            }
            spans.push(Span::styled(if control { "│ " } else { " " }, hint));
        }
        if control {
            spans.extend(self.mode_spans());
            // Working on a machine the user does not sit at: worth knowing.
            // With the path in this bar the machine stands next to it.
            if let Some(machine) = self
                .machine_label(None)
                .filter(|_| self.origin.is_some() && bars.path != side)
            {
                spans.push(Span::styled(
                    format!(" · {machine}"),
                    Style::new().fg(t.cyan).add_modifier(Modifier::BOLD),
                ));
            }
            // Others see and type into the same session: worth knowing.
            if self.attached > 1 {
                spans.push(Span::styled(
                    format!(" · {} clients", self.attached),
                    Style::new().fg(t.cyan).add_modifier(Modifier::BOLD),
                ));
            }
            // While an agent may use this screen, the bar says so — and
            // says it louder while one is actually doing it (#9074). An
            // agent that sees and drives the desktop is not something the
            // user should have to go looking for.
            spans.extend(self.screen_spans());
        }
        let left = Line::from(spans);

        // The right half: what the plugins say, then the path. Where the two
        // share a side the status is measured first — it is short and cannot
        // shrink, while the path shortens to its last parts anyway. The other
        // way round a long working directory took the whole line and the
        // status fell out of the bar.
        const SEPARATOR: &str = " │ ";
        /// Columns of the working directory that keep their place.
        const FOR_PATH: usize = 8;
        let cwd = (bars.path == side).then(|| self.focused_cwd()).flatten();
        // Which machine this is, always: ⌂ the one the user sits at,
        // ⇄ another.
        let machine = cwd.as_ref().map(|_| {
            self.machine_label(None)
                .unwrap_or_else(|| format!("⌂ {}", protocol::machine_name()))
        });
        let mut status: Vec<Span<'static>> = Vec::new();
        if bars.plugin_status && bars.control() == side {
            // One column stays free, so the status never touches the left
            // half; the path keeps its markers, its machine and FOR_PATH.
            let keep = match &machine {
                Some(machine) => SEPARATOR.chars().count() + 8 + machine.chars().count() + FOR_PATH,
                None => 1,
            };
            let room = usize::from(area.width).saturating_sub(left.width() + 1 + keep);
            status = self.bar_plugin_spans(room);
        }
        let mut right: Vec<Span<'static>> = Vec::new();
        if let (Some(cwd), Some(machine)) = (cwd, machine) {
            let machine_style = if self.origin.is_some() {
                Style::new().fg(t.cyan).add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            // The status and its separator come off the top: they were
            // measured first, and the path is the one that can shorten.
            let taken = match status.is_empty() {
                true => 0,
                false => Line::from(status.clone()).width() + SEPARATOR.chars().count(),
            };
            let room = usize::from(area.width)
                .saturating_sub(left.width() + taken + 8 + machine.chars().count());
            let path = shorten(&tilde(&cwd), room);
            if !path.is_empty() {
                // Plain text with a coloured marker: dimmed text is close to
                // invisible in some colour schemes.
                right.extend([
                    Span::styled("▸ ", Style::new().fg(t.cyan).add_modifier(Modifier::BOLD)),
                    Span::raw(path),
                    Span::styled(" · ", Style::new().fg(t.muted)),
                    Span::styled(machine, machine_style),
                    Span::raw(" "),
                ]);
            }
        }
        if !status.is_empty() {
            let separator = if right.is_empty() { " " } else { SEPARATOR };
            status.push(Span::styled(separator, hint));
            status.extend(right.clone());
            // Measured in characters above; a double-wide one would make the
            // line overflow, and a right-aligned line that does not fit
            // loses its FIRST character — so when in doubt the status goes
            // and the path stays.
            if left.width() + Line::from(status.clone()).width() < usize::from(area.width) {
                right = status;
            }
        }
        if !right.is_empty() {
            let line = Line::from(right);
            // Alone in its line the right half starts on the left, where
            // the eye is. Next to the control bar or tabs it goes right.
            if left.width() == 0 {
                let area = Rect {
                    x: area.x + 1,
                    width: area.width.saturating_sub(1),
                    ..area
                };
                frame.render_widget(line, area);
            } else {
                frame.render_widget(line.right_aligned(), area);
            }
        }
        frame.render_widget(left, area);
    }

    /// What the bar says while agents may see and drive this screen: how
    /// much longer, and what is happening right now. Nothing when nobody
    /// may — including with `computer_use = "on"` and nobody using it, so
    /// the line means "somebody is allowed and recently acted", not "the
    /// setting is on".
    fn screen_spans(&self) -> Vec<Span<'static>> {
        let t = theme::current();
        let on = self.config.computer_use == crate::screen::ComputerUse::On;
        let grant = &self.screen_use;
        let left = grant.left();
        if left.is_none() && !(on && grant.busy()) {
            return Vec::new();
        }
        let mut text = String::from(" · ⦿ screen");
        if grant.busy() {
            // What just happened, so a click nobody asked for is visible
            // at the moment it lands.
            text.push_str(&format!(" {}", grant.action));
        } else if let Some(left) = left {
            text.push_str(&format!(" {}m", (left.as_secs() / 60).max(1)));
        }
        let style = if grant.busy() {
            Style::new().fg(t.on_accent).bg(t.accent).bold()
        } else {
            Style::new().fg(t.warning).bold()
        };
        vec![Span::styled(text, style)]
    }

    /// What the plugins with `bar = true` show in the bar, from the same
    /// result the sidebar uses — no second run of their `status` command.
    fn bar_plugin_spans(&self, room: usize) -> Vec<Span<'static>> {
        let statuses = self.plugin_status.lock_ok().clone();
        bar_plugin_spans(&self.plugins.lock_ok(), &statuses, room)
    }

    /// Workspace tabs, each in its workspace's colour: filled when it is
    /// the active one, red when an agent there waits.
    fn tab_spans(&self) -> Vec<Span<'static>> {
        let t = theme::current();
        self.workspaces()
            .into_iter()
            .map(|n| {
                let ws = if n == self.workspace {
                    &self.ws
                } else {
                    &self.hidden[&n]
                };
                let waiting = self.agents.iter().any(|(id, (state, _))| {
                    matches!(state, AgentState::Blocked | AgentState::Failed) && ws.contains(*id)
                });
                if waiting {
                    Span::styled(
                        tab_label(n, ws),
                        Style::new()
                            .fg(theme::current().on_accent)
                            .bg(theme::current().danger)
                            .add_modifier(Modifier::BOLD),
                    )
                } else if n == self.workspace {
                    Span::styled(
                        tab_label(n, ws),
                        Style::new()
                            .fg(t.on_accent)
                            .bg(t.workspace(n))
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    Span::styled(tab_label(n, ws), Style::new().fg(t.workspace(n)))
                }
            })
            .collect()
    }

    /// The mode badge and key hints of the control bar. Every mode has its
    /// own colour, so a glance at the bar tells which one is on.
    fn mode_spans(&self) -> Vec<Span<'static>> {
        let t = theme::current();
        let hint = Style::new().fg(t.muted);
        let mut spans = Vec::new();
        let searching = self
            .prompt
            .as_ref()
            .is_some_and(|p| matches!(p.purpose, PromptFor::Search { .. }));
        let (label, color, keys) = match self.mode {
            Mode::Prefix(_) => ("PREFIX", t.accent, "? all keys · Enter pick · Esc cancel"),
            Mode::Pick(..) => (
                "PREFIX",
                t.accent,
                "↑↓←→ choose · Enter or Space run · ⌫ back · or the key · Esc cancel",
            ),
            Mode::Menu(_) => (
                "QUIT",
                t.magenta,
                "↑↓ select · Enter or letter choose · Esc cancel",
            ),
            Mode::Settings(_) => (
                "SETTINGS",
                t.cyan,
                "↑↓ select · ←→ Enter change · Esc close",
            ),
            Mode::NewWindowWhere(_) => (
                "NEW WINDOW",
                t.magenta,
                "↑↓ choose the session, on any machine · Enter or digit · Esc cancel",
            ),
            Mode::NewSessionWhere(_) => (
                "NEW SESSION",
                t.magenta,
                "↑↓ choose the machine · Enter or digit · Esc cancel",
            ),
            Mode::NewSessionTemplate(_) => (
                "NEW SESSION",
                t.magenta,
                "↑↓ choose the template · Enter or digit · Esc cancel",
            ),
            Mode::Marks(_) => (
                "MARKS",
                t.magenta,
                "↑↓ choose · Enter or digit go there · J K move · x remove · Esc cancel",
            ),
            Mode::Recap(..) => (
                "AWAY",
                t.magenta,
                "● started · ◆ asked · ✦ finished · Enter or digit go there · Esc close",
            ),
            Mode::Context(_) => (
                "MENU",
                t.blue,
                "click or ↑↓ Enter · its key · Esc or a click outside closes",
            ),
            Mode::Layouts(_) => (
                "LAYOUT",
                t.blue,
                "↑↓ choose · Enter or digit give it this window · s save · x remove · Esc cancel",
            ),
            Mode::Notes => (
                "NOTES",
                t.warning,
                "type, Enter keeps it · ↑↓ pick · Enter send to the agent · y copy · e edit · x remove · Esc close",
            ),
            Mode::Review => (
                "REVIEW",
                t.magenta,
                "j k move · n p file · c note · x remove · s send to the agent · Esc close",
            ),
            Mode::Crew(_) => (
                "ORCHESTRATION",
                t.magenta,
                "↑↓ choose · Enter go there · Esc close",
            ),
            Mode::Inbox(_) => (
                "INBOX",
                t.magenta,
                "↑↓ choose · digit option · type + Enter answer · Enter go there · Esc cancel",
            ),
            Mode::Agents(_) => (
                "AGENTS",
                t.magenta,
                "↑↓ choose · Enter or digit go there · m mark for Alt+1-9 · Esc cancel",
            ),
            Mode::Windows(_) => (
                "WINDOWS",
                t.blue,
                "↑↓ choose · Enter or digit go there · / search · Esc cancel",
            ),
            Mode::Panes(_) => (
                "PANES",
                t.blue,
                "↑↓ choose · Enter or digit go there · / search · Esc cancel",
            ),
            Mode::MoveTo(..) => (
                "MOVE",
                t.magenta,
                "↑↓ choose · Enter or digit move there · n new session · Esc cancel",
            ),
            Mode::Sessions(_) => (
                "SESSIONS",
                t.magenta,
                "↑↓ choose · Enter switch · n new · x end · r rename · f keeper · o old · s save as hive · h hives · Esc",
            ),
            Mode::Hives(_) => (
                "HIVES",
                t.accent,
                "↑↓ choose · Enter bring back · s save new · u update · r rename · x delete · Esc cancel",
            ),
            Mode::Jump => (
                "JUMP",
                t.accent,
                match &self.jump {
                    Some(jump) if jump.query.is_empty() => {
                        "type a few letters of where to jump · Esc back"
                    }
                    Some(jump) if jump.targets.is_empty() => {
                        "no match · ⌫ fewer letters · Esc back"
                    }
                    _ => {
                        "press a label to jump there · Enter/Space the yellow one · more letters narrow it · Esc back"
                    }
                },
            ),
            Mode::Accounts(_) => (
                "ACCOUNTS",
                t.accent,
                "↑↓ choose · Enter restart/change focused agent · u new shells here · Esc cancel",
            ),
            Mode::AgentAccount(_)
                if self
                    .agent_start
                    .as_ref()
                    .is_some_and(|s| s.keeper.is_some()) =>
            {
                (
                    "NEW KEEPER",
                    t.accent,
                    "↑↓ choose · Enter or 1-9 start it in that account · Esc cancel",
                )
            }
            Mode::AgentAccount(_) => (
                "NEW AGENT",
                t.accent,
                "↑↓ choose · Enter or 1-9 start it in that account · p this pane / new window · Esc cancel",
            ),
            Mode::Picker => ("GO TO", t.cyan, "type to filter · Enter go · Esc cancel"),
            Mode::Sidebar(_) => (
                "SIDEBAR",
                t.blue,
                "j k move · Enter go/open · h fold · f files · o edit · r name · x close · Esc back",
            ),
            Mode::Prompt if searching => ("SEARCH", t.orange, "Enter find · Esc cancel"),
            Mode::Prompt => ("NAME", t.orange, "Enter save · Esc cancel"),
            Mode::Copy => (
                "COPY",
                t.magenta,
                if self.config.which_key.copy_mode {
                    "v select · s jump · y copy · i hide keys · q quit"
                } else {
                    "hjkl w b e move · s jump · / search · v V select · y copy · i show all keys · q quit"
                },
            ),
            Mode::Help(_) => ("HELP", t.blue, "j k scroll · any other key closes"),
            Mode::Confirm(Action::ReuseName) => (
                "NAME IN USE",
                t.danger,
                "Enter/n new · r the old one · any other key cancels",
            ),
            Mode::Confirm(_) => ("CONFIRM", t.danger, "y yes · any other key cancels"),
            Mode::Repeat(..) => ("REPEAT", t.orange, "arrows again, without the prefix"),
            Mode::Normal => ("", t.accent, ""),
        };
        if !label.is_empty() {
            spans.push(Span::styled(
                format!(" {label} "),
                Style::new()
                    .fg(t.on_accent)
                    .bg(color)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(format!("  {keys}"), Style::new().fg(color)));
            return spans;
        }
        match self.mode {
            Mode::Normal if self.flash.is_some() => {
                let text = self.flash.as_deref().unwrap_or_default();
                // Messages about waiting agents are warnings, the rest are
                // confirmations like "copied".
                if self.agents.values().any(|(s, _)| *s == AgentState::Failed)
                    && text.contains("stopped:")
                {
                    spans.push(Span::styled(
                        format!("{} {text}", AgentState::Failed.symbol()),
                        state_style(AgentState::Failed),
                    ));
                } else if self.agents.values().any(|(s, _)| *s == AgentState::Blocked)
                    && text.contains("needs you")
                {
                    spans.push(Span::styled(
                        format!("◆ {text}"),
                        state_style(AgentState::Blocked),
                    ));
                } else {
                    spans.push(Span::styled(
                        format!("✓ {text}"),
                        Style::new().fg(theme::current().success),
                    ));
                }
            }
            Mode::Normal => {
                for state in [
                    AgentState::Blocked,
                    AgentState::Failed,
                    AgentState::Done,
                    AgentState::Working,
                    AgentState::Idle,
                ] {
                    let count = self
                        .agents
                        .keys()
                        .filter(|id| self.shown_state(**id) == Some(state))
                        .count();
                    if count > 0 {
                        spans.push(Span::styled(
                            format!("{} {count} {}", state.symbol(), state.name()),
                            state_style(state),
                        ));
                        spans.push(Span::styled(" · ", hint));
                    }
                }
                spans.push(Span::styled(
                    format!(
                        "{} {} · ^B menu · ^B ? all keys",
                        self.panes.len(),
                        if self.panes.len() == 1 {
                            "pane"
                        } else {
                            "panes"
                        }
                    ),
                    hint,
                ));
            }
            // Every other mode returned its badge above.
            _ => {}
        }
        spans
    }
}

/// A `width` x `height` rect in the middle of `area`, shrunk to fit.
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn is_prefix(key: KeyEvent) -> bool {
    bindings::PREFIX.matches(key)
}

/// The screen cut into the bar lines the settings ask for and the panes.
struct ScreenLayout {
    top: Option<Rect>,
    body: Rect,
    bottom: Option<Rect>,
}

fn screen_layout(screen: Rect, bars: &Bars, spacing: &Spacing) -> ScreenLayout {
    let mut rest = screen;
    let mut top = None;
    let mut bottom = None;
    // A bar at the edge takes the outermost line over the whole width...
    let top_edge = bars.uses(Placement::Top) && spacing.top_bar == BarEdge::Edge;
    let bottom_edge = bars.uses(Placement::Bottom) && spacing.bottom_bar == BarEdge::Edge;
    if top_edge && rest.height > 0 {
        top = Some(Rect { height: 1, ..rest });
        rest.y += 1;
        rest.height -= 1;
    }
    if bottom_edge && rest.height > 0 {
        rest.height -= 1;
        bottom = Some(Rect {
            y: rest.bottom(),
            height: 1,
            ..rest
        });
    }
    // ...then the margin, as long as the panes keep room for a border and
    // a line...
    let (x, y) = (spacing.outer_x, spacing.outer_y);
    if rest.width > 2 * x + 2 && rest.height > 2 * y + 2 {
        rest = Rect::new(
            rest.x + x,
            rest.y + y,
            rest.width - 2 * x,
            rest.height - 2 * y,
        );
    }
    // ...and an inset bar sits inside it, a gap away from the panes.
    let gap = |rest: Rect| spacing.gap_y.min(rest.height.saturating_sub(4) / 2);
    if bars.uses(Placement::Top) && !top_edge && rest.height > 0 {
        let gap = gap(rest);
        top = Some(Rect { height: 1, ..rest });
        rest.y += 1 + gap;
        rest.height -= 1 + gap;
    }
    if bars.uses(Placement::Bottom) && !bottom_edge && rest.height > 0 {
        let gap = gap(rest);
        rest.height -= 1 + gap;
        bottom = Some(Rect {
            y: rest.bottom() + gap,
            height: 1,
            ..rest
        });
    }
    ScreenLayout {
        top,
        body: rest,
        bottom,
    }
}

/// ` ⬢ imkr `, or the session's name for a named one.
/// Why a host's sessions are unknown, in a few words for the sidebar.
/// See `App::empty_hosts`: `known` as `App::known_hosts` has them,
/// `unreached` the register's machines not hosts yet, `origin` the
/// machine the client sits at, which is listed apart.
fn empty_hosts(
    known: &[(
        String,
        std::result::Result<Vec<protocol::SessionInfo>, String>,
    )],
    unreached: &[String],
    origin: Option<&str>,
) -> Vec<(String, String)> {
    let mut empty: Vec<(String, String)> = known
        .iter()
        .filter_map(|(host, sessions)| match sessions {
            Ok(sessions) if !sessions.iter().any(protocol::SessionInfo::runs) => {
                Some((host.clone(), "nothing runs there yet".to_owned()))
            }
            Ok(_) => None,
            Err(e) => Some((host.clone(), format!("not reachable: {}", short_problem(e)))),
        })
        .collect();
    for host in unreached {
        if !known.iter().any(|(h, _)| h == host) && origin != Some(host.as_str()) {
            empty.push((host.clone(), "in the register, not reached yet".to_owned()));
        }
    }
    empty
}

fn short_problem(error: &str) -> String {
    if error.contains("command not found") || error.contains("unknown arguments") {
        "imkr there is too old or missing".into()
    } else if error.contains("no sessions") {
        "no sessions".into()
    } else {
        "offline".into()
    }
}

/// Lists the other sessions here every `LOCAL_EVERY` and those on the hosts
/// from the settings and from `imkr --host` every `HOSTS_EVERY`, into
/// `places`. Hosts are asked one after the other, through ssh without
/// prompting; one that does not answer only says so.
fn watch_places(places: Arc<Mutex<Places>>, hosts: Arc<Mutex<Vec<String>>>) {
    let _ = thread::Builder::new().name("places".into()).spawn(move || {
        let mut hosts_at: Option<Instant> = None;
        let mut hives_at: Option<Instant> = None;
        let mut found_at: Option<Instant> = None;
        // The state each agent elsewhere was last seen in, by host, session
        // and pane.
        let mut states: HashMap<(String, String, PaneId), String> = HashMap::new();
        let mut noted: Vec<String> = Vec::new();
        let mut web_at: Option<Instant> = None;
        let mut brain_at: Option<Instant> = None;
        let mut seen_at: Option<Instant> = None;
        loop {
            let own = protocol::session_name();
            let local: Vec<_> = crate::client::local_sessions()
                .into_iter()
                .filter(|s| s.name != own)
                .collect();
            // What runs, for bringing it all back after a restart. Only the
            // sessions of the user's own runtime directory, not tests'.
            let running = to_bring_back(&own, &local, &persist::were_running());
            if running != noted && std::env::var_os("IMKR_SOCKET").is_none() {
                let _ = persist::note_running(&running);
                noted = running;
            }
            if web_at.is_none_or(|at| at.elapsed() >= WEB_EVERY) {
                web_at = Some(Instant::now());
                crate::web::keep_running();
            }
            // Contacts' messages through AI Brain (none without such a
            // contact); test servers leave them to the user's own.
            if brain_at.is_none_or(|at| at.elapsed() >= BRAIN_EVERY)
                && std::env::var_os("IMKR_SOCKET").is_none()
            {
                brain_at = Some(Instant::now());
                let _ = crate::contacts::fetch_brain();
            }
            // What was ticked off in AI Brain's inbox (#536), so the ✦ goes
            // here too. `brain::read` leaves test worlds and machines
            // without a harness alone by itself.
            if seen_at.is_none_or(|at| at.elapsed() >= BRAIN_READ_EVERY) {
                seen_at = Some(Instant::now());
                if let Err(e) = crate::brain::read() {
                    eprintln!("what AI Brain says was seen: {e:#}");
                }
            }
            let web = crate::web::connected();
            let mut known = places.lock_ok();
            known.local = local;
            known.web = web;
            known.polled = true;
            drop(known);

            if hives_at.is_none_or(|at| at.elapsed() >= HIVES_EVERY) {
                let online = crate::client::tailnet_peers()
                    .into_iter()
                    .filter(|p| p.online)
                    .map(|p| p.name)
                    .collect();
                places.lock_ok().tailnet = online;
            }
            if found_at.is_none_or(|at| at.elapsed() >= HIVES_EVERY) {
                found_at = Some(Instant::now());
                // Machines found since, through the register of the
                // others, become hosts here; the next round asks them.
                let unreached = crate::machines::settle();
                places.lock_ok().unreached = unreached;
            }
            if hosts_at.is_none_or(|at| at.elapsed() >= HOSTS_EVERY) {
                hosts_at = Some(Instant::now());
                let here = protocol::machine_name();
                let mut all = hosts.lock_ok().clone();
                all.extend(crate::client::remembered_hosts());
                let mut seen = HashSet::new();
                all.retain(|h| *h != here && seen.insert(h.clone()));
                // Once a minute with the machines each one knows, which
                // become candidates here (#9648).
                let learn = hives_at.is_none_or(|at| at.elapsed() >= HIVES_EVERY);
                let found: Vec<_> = all
                    .into_iter()
                    .map(|host| {
                        let sessions = crate::client::remote_sessions_asking(&host, learn);
                        if let Ok(sessions) = &sessions {
                            crate::machines::learn_from(&host, sessions);
                        }
                        (host, sessions.map_err(|e| format!("{e:#}")))
                    })
                    .collect();
                let mut alerts = Vec::new();
                let mut now = HashMap::new();
                for (host, sessions) in &found {
                    for session in sessions.iter().flatten() {
                        for agent in &session.agent_panes {
                            let key = (host.clone(), session.name.clone(), agent.pane);
                            if let Some(what) = remote_change(states.get(&key), &agent.state) {
                                let kind = match agent.state.as_str() {
                                    "blocked" => "blocked",
                                    "failed" => "failed",
                                    _ => "done",
                                };
                                let desktop = crate::desktop::remote_alert(
                                    host,
                                    &session.name,
                                    agent,
                                    kind,
                                    what,
                                );
                                alerts.push(RemoteAlert {
                                    host: host.clone(),
                                    title: format!("{} {what}", agent.program),
                                    body: format!(
                                        "⇄ {host} · {} · window {}",
                                        session.name, agent.workspace
                                    ),
                                    desktop,
                                });
                            }
                            now.insert(key, agent.state.clone());
                        }
                    }
                }
                states = now;
                // Messages there for agents here, from machines that cannot
                // reach this one (see `client::fetch_outbox`).
                for (host, sessions) in &found {
                    if sessions.is_ok() {
                        let _ = crate::client::fetch_outbox(host);
                    }
                }
                // Hives saved elsewhere come here too, from those that answer.
                if hives_at.is_none_or(|at| at.elapsed() >= HIVES_EVERY) {
                    hives_at = Some(Instant::now());
                    for (host, sessions) in &found {
                        if sessions.is_ok() {
                            let _ = crate::client::pull_hives(host);
                            let _ = crate::client::pull_archive(host);
                        }
                    }
                }
                let mut places = places.lock_ok();
                for (host, sessions) in &found {
                    match sessions {
                        Ok(sessions) => {
                            let names = sessions.iter().map(|s| s.name.clone()).collect();
                            places.last_seen.insert(host.clone(), names);
                        }
                        // Never seen from here: what the newest hive knows.
                        Err(_) if !places.last_seen.contains_key(host) => {
                            if let Some(names) = sessions_in_hives(host) {
                                places.last_seen.insert(host.clone(), names);
                            }
                        }
                        Err(_) => {}
                    }
                }
                places.hosts = found;
                places.alerts.extend(alerts);
            }
            thread::sleep(LOCAL_EVERY);
        }
    });
}

/// The sessions on the client's machine, with their agents if the client
/// sent them, else just by name, as clients from before do.
fn origin_infos(origin: &protocol::Origin) -> Vec<protocol::SessionInfo> {
    if !origin.infos.is_empty() {
        return origin.infos.clone();
    }
    origin
        .sessions
        .iter()
        .map(|name| protocol::SessionInfo {
            name: name.clone(),
            ..Default::default()
        })
        .collect()
}

/// The sessions machine `host` had in the newest hive that has it.
fn sessions_in_hives(host: &str) -> Option<Vec<String>> {
    persist::shared_hives()
        .into_values()
        .filter_map(|hive| {
            let time = persist::hive_time(&hive);
            let sessions = if hive.machine == host {
                hive.sessions
            } else {
                hive.machines.into_iter().find(|m| m.name == host)?.sessions
            };
            Some((time, sessions.into_keys().collect()))
        })
        .max_by_key(|(time, _)| *time)
        .map(|(_, names)| names)
}

/// Whether a list item matches a search: every word of it somewhere in
/// its title or hint, ignoring case.
fn list_matches(item: &menu::MenuItem, query: &str) -> bool {
    let text = format!("{} {}", item.title, item.hint).to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

/// What an agent elsewhere did since it was last seen `before`: came to
/// need the user, or finished. Nothing for one seen the first time, so a
/// newly known host does not ring for everything already waiting there.
fn remote_change(before: Option<&String>, now: &str) -> Option<&'static str> {
    let before = before?;
    match (before.as_str(), now) {
        (old, "blocked") if old != "blocked" => Some("needs you"),
        (old, "failed") if old != "failed" => Some("stopped with an error"),
        ("working" | "blocked", "idle" | "done") => Some("is done"),
        _ => None,
    }
}

/// Reads a moved window and the descriptors of its ptys that follow it on
/// `stream`.
fn receive_window(
    stream: &UnixStream,
    json: &[u8],
) -> std::result::Result<(upgrade::MovedWindow, Vec<OwnedFd>), String> {
    let window: upgrade::MovedWindow =
        serde_json::from_slice(json).map_err(|e| format!("broken window: {e}"))?;
    let fds = crate::fdpass::recv(stream, window.panes.len())
        .map_err(|e| format!("the panes' terminals did not arrive: {e}"))?;
    Ok((window, fds))
}

/// Fills what lies outside the shared `screen` on a client of `size` with
/// dots, so it is clear the session ends there.
fn outside(size: Rect, screen: Rect) -> Vec<u8> {
    let mut out = b"\x1b[0;2m".to_vec();
    for row in 0..size.height {
        let (col, width) = if row < screen.height {
            (screen.width, size.width.saturating_sub(screen.width))
        } else {
            (0, size.width)
        };
        if width > 0 {
            out.extend_from_slice(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
            out.extend_from_slice("·".repeat(usize::from(width)).as_bytes());
        }
    }
    out.extend_from_slice(b"\x1b[0m");
    out
}

/// Moves a client's images from where they are, `shown`, to where they go,
/// `wanted`: placements moved, added and removed.
fn placements(out: &mut Vec<u8>, shown: &Placements, wanted: &Placements) {
    for (&(image, id), &at) in wanted {
        if shown.get(&(image, id)) == Some(&at) {
            continue;
        }
        let (x, y, cols, rows) = at;
        // Save the cursor, place the image without moving it, restore.
        out.extend_from_slice(
            format!(
                "\x1b7\x1b[{};{}H\x1b_Ga=p,i={image},p={id},c={cols},r={rows},C=1,q=2\x1b\\\x1b8",
                y + 1,
                x + 1
            )
            .as_bytes(),
        );
    }
    for &(image, id) in shown.keys() {
        if !wanted.contains_key(&(image, id)) {
            out.extend_from_slice(format!("\x1b_Ga=d,d=i,i={image},p={id},q=2\x1b\\").as_bytes());
        }
    }
}

/// The bar's badge: the session's name, a keeper's with its mark (#9133).
fn badge_text(keeper: bool) -> String {
    let name = protocol::session_name();
    let symbol = if keeper { crate::keeper::MARK } else { "⬢" };
    if name == protocol::DEFAULT_SESSION {
        format!(" {symbol} imkr ")
    } else {
        format!(" {symbol} {name} ")
    }
}

/// The panes' area and the sidebar's, if it is on and there is room for it
/// next to panes at least as wide.
/// A focused sidebar is shown even when it is turned off.
/// `gap` columns keep the sidebar apart from the panes.
fn split_sidebar(
    body: Rect,
    config: &config::Sidebar,
    focused: bool,
    gap: u16,
) -> (Rect, Option<Rect>) {
    let width = sidebar::WIDTH;
    if !(config.enabled || focused) || body.width < 2 * width + gap {
        return (body, None);
    }
    let rest = body.width - width - gap;
    match config.side {
        Side::Left => (
            Rect {
                x: body.x + width + gap,
                width: rest,
                ..body
            },
            Some(Rect { width, ..body }),
        ),
        Side::Right => (
            Rect {
                width: rest,
                ..body
            },
            Some(Rect {
                x: body.x + rest + gap,
                width,
                ..body
            }),
        ),
    }
}

/// Shows a file's changes against the last commit, or all of it when git
/// does not track it yet, in a pager.
const DIFF_SCRIPT: &str = "if git ls-files --error-unmatch -- \"$1\" >/dev/null 2>&1; \
then git diff --color=always HEAD -- \"$1\"; \
else git diff --color=always --no-index -- /dev/null \"$1\"; fi | less -R";

/// A repository's changed files, as last read.
struct GitState {
    /// The directory it was read for.
    cwd: PathBuf,
    root: PathBuf,
    changes: Vec<sidebar::Change>,
    at: Instant,
}

/// Reads the repository containing `cwd`, `None` outside one.
fn git_state(cwd: &std::path::Path) -> Option<GitState> {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let root = PathBuf::from(git(&["rev-parse", "--show-toplevel"])?.trim());
    let status = git(&["status", "--porcelain"])?;
    Some(GitState {
        cwd: cwd.to_owned(),
        root,
        changes: sidebar::parse_changes(&status),
        at: Instant::now(),
    })
}

/// Two clicks on the same cell within this time make a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// The first and last column of the word around column `col` in `line`,
/// `None` on a space.
fn word_bounds(line: &str, col: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let is_word = |c: &char| !c.is_whitespace() && !"\"'`()[]{}<>|,;".contains(*c);
    if !chars.get(col).is_some_and(is_word) {
        return None;
    }
    let start = chars[..col]
        .iter()
        .rposition(|c| !is_word(c))
        .map_or(0, |i| i + 1);
    let end = chars[col..]
        .iter()
        .position(|c| !is_word(c))
        .map_or(chars.len(), |i| col + i)
        - 1;
    Some((start, end))
}

/// The next place `query` appears in `rows` after `from` (before it when
/// not `forward`), wrapping around. Ignores case unless the query has
/// capitals, like vim's smartcase.
fn find_in_rows(
    rows: &[String],
    from: (usize, u16),
    query: &str,
    forward: bool,
) -> Option<(usize, u16)> {
    let fold = !query.chars().any(char::is_uppercase);
    let norm = |s: &str| if fold { s.to_lowercase() } else { s.to_owned() };
    let query = norm(query);
    let len = rows.len();
    if len == 0 || query.is_empty() {
        return None;
    }
    // Columns of every match in a row, in characters.
    let matches = |row: &str| -> Vec<usize> {
        let row = norm(row);
        row.match_indices(&query)
            .map(|(byte, _)| row[..byte].chars().count())
            .collect()
    };
    let (row0, col0) = (from.0.min(len - 1), usize::from(from.1));
    for step in 0..=len {
        let row = if forward {
            (row0 + step) % len
        } else {
            (row0 + len - step % len) % len
        };
        let cols = matches(&rows[row]);
        let hit = match (step, forward) {
            (0, true) => cols.into_iter().find(|&c| c > col0),
            (0, false) => cols.into_iter().rev().find(|&c| c < col0),
            (_, true) => cols.into_iter().next(),
            (_, false) => cols.into_iter().next_back(),
        };
        if let Some(col) = hit {
            return Some((row, col as u16));
        }
    }
    None
}

/// Names are cut to this many characters.
const MAX_NAME: usize = 32;
/// Whether `Ctrl+B S` hides a session as old until `o`: only one that is
/// not running. Every running session stays, however long its agents have
/// been quiet, as in the sidebar (#7921): one that vanished after 12 quiet
/// hours looked gone while it ran.
fn is_old_session(current: bool, stand_in: bool, dormant: bool) -> bool {
    !current && !stand_in && dormant
}
/// How long agents may take after an update or restart to be idle again
/// and keep how long they were before, see `App::carried`.
const CARRIED_FOR: Duration = Duration::from_secs(120);
/// The longest directory typed in a prompt.
/// The sessions to bring back after a restart, sorted: those running here
/// (`own` and the running ones of `local`), and those of `before` that
/// stopped without being ended. When the machine shuts down, the servers
/// go one by one, and one still running would otherwise drop the others
/// that went first. One ended on purpose has no state left (or is closed,
/// in the hive `last`) and drops out.
fn to_bring_back(own: &str, local: &[protocol::SessionInfo], before: &[String]) -> Vec<String> {
    let mut names: Vec<String> = local
        .iter()
        .filter(|s| match s.dormant.as_deref() {
            None => true,
            Some("stopped") => before.contains(&s.name),
            Some(_) => false,
        })
        .map(|s| s.name.clone())
        .chain([own.to_owned()])
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Directories listed on other machines, by machine and directory.
type DirLists = Arc<Mutex<HashMap<(String, String), Option<Vec<String>>>>>;

/// How many of the last lines of an agent's screen say whether its
/// account is used up.
const USED_UP_LINES: usize = 8;

/// After noticing a used up account, how long its message on the screen
/// does not count again.
const USED_UP_QUIET: Duration = Duration::from_secs(600);

/// How long `switch_account` waits for an agent to end before it says so.
const SWITCH_WAIT: Duration = Duration::from_secs(15);

/// How long it keeps waiting after that (#1717): an end hook that took more
/// than five minutes was measured on 08.12.2026, and giving up after 15 s
/// left the pane in a shell with nothing started.
const SWITCH_GIVE_UP: Duration = Duration::from_secs(10 * 60);

/// An agent being ended to start again in another account
/// (`finish_switches`).
#[derive(Clone)]
struct Switch {
    /// The command that starts it again, typed once the shell is back.
    line: String,
    /// The account as shown to people.
    shown: String,
    tool: String,
    /// The account's name, set on the pane when the line is typed.
    account: String,
    since: Instant,
    /// Whether the wait past `SWITCH_WAIT` was told about.
    told: bool,
}

/// What the automatic fallback does about something unsent in the pane it
/// would restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// Nothing to weigh: go ahead.
    No,
    /// Hold the switch back and let the agent take the line.
    Yes(Unsent),
    /// Waited in vain: switch and say what is lost.
    GiveUp(Unsent),
}

/// Whether a switch waits for something unsent, as a decision of its own
/// so it can be read and tested without a running pane — like
/// `mail_hold`. Waiting for ever would be a standstill nobody sees, and
/// an agent at its limit never takes the line, so the wait has a cap
/// (#1305).
fn switch_waits_for(unsent: Option<Unsent>, waited: Duration) -> Wait {
    match unsent {
        None => Wait::No,
        Some(what) if waited < UNSENT_WAIT => Wait::Yes(what),
        Some(what) => Wait::GiveUp(what),
    }
}

/// How long the automatic fallback waits for an unsent line to be taken
/// before it switches anyway. The agent is at its limit, so it will
/// hardly take it — the wait is mostly for a line a human just began.
const UNSENT_WAIT: Duration = Duration::from_secs(60);

/// Codex resume can restore a session's old workspace. Make the selected
/// process directory explicit to Codex too, while retaining configured policy.
fn account_start_command(config: &Config, tool: &str) -> String {
    let command = config.agent_command(tool);
    if tool == "codex" {
        format!("{command} --cd \"$PWD\"")
    } else {
        command
    }
}

/// A conversation belongs to its tool. Only an account change within
/// that tool may resume it; changing tools uses the configured fresh start.
fn account_switch_line(
    imkr: &str,
    config: &Config,
    account: &crate::account::Account,
    same_tool: bool,
    session: Option<&str>,
) -> String {
    let mut command = vec![
        imkr.to_owned(),
        "account".to_owned(),
        "run".to_owned(),
        format!("{}:{}", account.tool, account.name),
        "--".to_owned(),
    ];
    if same_tool {
        // Preserve configured policy/model flags on native resume too. The
        // session is positional data, never interpolated into shell source.
        command.extend([
            "sh".to_owned(),
            "-c".to_owned(),
            format!(
                "exec {} \"$@\"",
                account_start_command(config, &account.tool)
            ),
            "imkr-resume".to_owned(),
        ]);
        command.extend(
            crate::account::resume_command(&account.tool, session)
                .into_iter()
                .skip(1),
        );
    } else {
        command.extend([
            "sh".to_owned(),
            "-c".to_owned(),
            account_start_command(config, &account.tool),
        ]);
    }
    command
        .iter()
        .map(|w| crate::client::sh_quote(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A waiting shell retains its own CWD. Pass the selected target CWD as data
/// and refuse to launch if it disappeared between persistence and startup.
fn switch_in_cwd(line: &str, cwd: &std::path::Path) -> String {
    let script = format!(
        "cd -- \"$1\" || {{ printf '%s\\n' 'imkr: selected working directory unavailable; target not started' >&2; exit 1; }}; exec {line}"
    );
    [
        "sh".to_owned(),
        "-c".into(),
        script,
        "imkr-source-cwd".into(),
        cwd.to_string_lossy().into_owned(),
    ]
    .iter()
    .map(|w| crate::client::sh_quote(w))
    .collect::<Vec<_>>()
    .join(" ")
}

/// Pass the short instruction as one positional argument, never shell source.
/// Configured agent flags are retained; the adapter supports Claude and Codex.
fn handoff_switch_line(
    imkr: &str,
    config: &Config,
    account: &crate::account::Account,
    path: &std::path::Path,
    same_tool: bool,
    session: Option<&str>,
    brief: Option<&std::path::Path>,
) -> String {
    let resume = if same_tool {
        crate::account::resume_command(&account.tool, session)
            .into_iter()
            .skip(1)
            .map(|w| crate::client::sh_quote(&w))
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        String::new()
    };
    let references = match (brief.is_some(), account.tool.as_str()) {
        (true, "claude") => " \"$3\"",    // Claude's variadic --add-dir.
        (true, _) => " --add-dir \"$3\"", // Codex's repeated single-directory option.
        (false, _) => "",
    };
    let script = format!(
        "exec {} {resume} --add-dir \"$1\"{references} -- \"$2\"",
        account_start_command(config, &account.tool)
    );
    let mut command = vec![
        imkr.to_owned(),
        "account".into(),
        "run".into(),
        format!("{}:{}", account.tool, account.name),
        "--".into(),
        "sh".into(),
        "-c".into(),
        script,
        "imkr-handoff".into(),
        path.parent()
            .expect("handoff directory")
            .to_string_lossy()
            .into_owned(),
        crate::handoff::prompt(path, brief.and_then(|p| p.parent())),
    ];
    if let Some(origin) = brief.and_then(|p| p.parent()) {
        command.push(origin.to_string_lossy().into_owned());
    }
    command
        .iter()
        .map(|w| crate::client::sh_quote(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// How long `check_resumed` lets a restarted agent start before it looks:
/// right after the command the shell is still in front.
const RESUME_GRACE: Duration = Duration::from_secs(4);

/// How long it waits for a restarted agent before it says it did not come
/// back.
const RESUME_WAIT: Duration = Duration::from_secs(60);

/// How old the measured usage may be to still stand in the account list.
/// A little longer than `usage::FRESH`, which decides where an agent
/// goes: the list only tells, and nothing is shown without a number —
/// `Ctrl+B s C` and `s u` are what measure.
const ACCOUNTS_MEASURED: u64 = 600;

/// How long a decision about an account waits for the measurement of the
/// others before it goes by the list order instead. Asking Anthropic per
/// account takes a moment, and an agent at its limit has stopped anyway —
/// but it must not wait forever on a machine that is offline.
const USAGE_WAIT: Duration = Duration::from_secs(25);

/// How often `check_near_limit` looks at the resting agents. It reads a
/// small file each time; the measurement itself is `NEAR_LIMIT_MEASURED`.
const NEAR_LIMIT_EVERY: Duration = Duration::from_secs(10);

/// How old the numbers may be for `check_near_limit` before they are
/// measured again: one request per subscription every five minutes, for
/// all sessions of the machine together (`usage.json` is shared). A
/// window rarely climbs the last few percent faster than that, and the
/// fallback at the limit still catches it.
const NEAR_LIMIT_MEASURED: u64 = 300;

/// Whether an agent in `state` may be moved to another account ahead of
/// its limit (#9899): only one that rests. Working would lose its turn,
/// blocked the question it asks, and a failed one is the limit's case
/// (`check_used_up`); without a known state nothing is moved.
fn switches_ahead(state: Option<AgentState>) -> bool {
    matches!(state, Some(AgentState::Idle | AgentState::Done))
}

/// An agent whose account is to change as soon as the usage of the others
/// is known (`decide_accounts`).
struct AccountChoice {
    pane: PaneId,
    tool: String,
    /// The account it runs in now.
    current: String,
    /// Until when `current` is used up, if a limit started this.
    until: Option<u64>,
    /// Whether to switch without asking: `Ctrl+B s C` and `auto` do, the
    /// `ask` setting only says which account it would be.
    switch: bool,
    /// Whether the switch may throw away an unsent line by now: set once
    /// `decide_accounts` waited `UNSENT_WAIT` for it in vain.
    throw: Throw,
    /// Whether the user was told that it waits, so it is said once.
    said: bool,
    since: Instant,
}

/// Whether a switch may end an agent that still holds something unsent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Throw {
    /// Refuse the switch and say why.
    Never,
    /// Go ahead: waited for it in vain, and the agent is at its limit.
    Away,
}

/// What stands unsent in a pane, for the message that refuses a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unsent {
    /// A message imkr typed in, which the agent has not taken.
    Message,
    /// A line a human began and has not sent.
    Line,
}

impl Unsent {
    fn what(self) -> &'static str {
        match self {
            Unsent::Message => "a message is typed",
            Unsent::Line => "a line is typed",
        }
    }
}

/// An agent waiting for the account it starts in: a new window of one of
/// `tools` (`Ctrl+B k`, `panes` empty), or the panes of a template that
/// start `tools[0]`, with the command each would have run.
struct AgentStart {
    tools: Vec<String>,
    panes: Vec<(PaneId, String)>,
    /// A keeper's session and directory to start it in (#9291), instead
    /// of panes.
    keeper: Option<(Place, String)>,
}

/// Whether `program` is on the PATH.
/// `d` in the account list: what `imkr account default` does — new shells
/// in every session of this machine start in `account`; running agents
/// keep theirs. Returns the flash line.
fn set_machine_default(account: &crate::account::Account) -> String {
    let store = match crate::account::Store::here() {
        Ok(store) => store,
        Err(e) => return format!("{e:#}"),
    };
    if !store.logged_in(account) {
        return format!(
            "{} is not logged in: `imkr account login {}`",
            account.name, account.name
        );
    }
    match store.set_default(account) {
        Ok(()) => format!(
            "standard on this machine: {} account {} (running agents keep theirs)",
            account.tool,
            crate::account::shown(&store, account)
        ),
        Err(e) => format!("{e:#}"),
    }
}

fn on_path(program: &str) -> bool {
    std::process::Command::new("sh")
        .args(["-c", "command -v \"$0\" >/dev/null", program])
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Notes account `name` of `tool` in `accounts`: `standard` is no entry.
/// The agent and account of a command `<tool@account> …`, see
/// `Config::expand_agents`.
fn placeholder_account(command: &[String], default_agent: &str) -> Option<(String, String)> {
    let inner = command.first()?.strip_prefix('<')?.strip_suffix('>')?;
    let (tool, name) = inner.split_once('@')?;
    let tool = if tool == "agent" { default_agent } else { tool };
    Some((tool.to_owned(), name.to_owned()))
}

fn set_account(accounts: &mut BTreeMap<String, String>, tool: &str, name: &str) {
    if name == crate::account::STANDARD {
        accounts.remove(tool);
    } else {
        accounts.insert(tool.to_owned(), name.to_owned());
    }
}

/// The program of the usage popup (Ctrl+B s u): this very binary, never
/// `imkr` looked up in the PATH. A server started from a login without
/// `~/.cargo/bin` found no `imkr`, the popup ended at once with 127 and
/// was gone before it could be read (#1624).
fn usage_popup(imkr: &str) -> Vec<String> {
    [imkr, "account", "usage", "--wait"]
        .map(str::to_owned)
        .to_vec()
}

/// This imkr, for commands typed into panes; `imkr` when it cannot say.
fn imkr_path() -> String {
    crate::protocol::own_exe().map_or_else(
        |_| "imkr".to_owned(),
        |exe| exe.to_string_lossy().into_owned(),
    )
}

/// How many directories the directory prompt lists under the text.
const DIR_ROWS: usize = 8;
const MAX_PATH: usize = 400;

/// The button after the tabs that opens a new workspace.
const NEW_TAB: &str = " + ";

/// A label in a border that runs a command when clicked.
struct Button {
    area: Rect,
    label: &'static str,
    command: Command,
    color: Color,
}

/// Puts `items` side by side in the one-row `row`, from its right end with
/// `right`, leaving all out if they do not fit.
fn place_buttons(row: Rect, items: &[(&'static str, Command, Color)], right: bool) -> Vec<Button> {
    let width: u16 = items.iter().map(|(l, ..)| l.chars().count() as u16).sum();
    if width > row.width {
        return Vec::new();
    }
    let mut x = if right { row.right() - width } else { row.x };
    items
        .iter()
        .map(|&(label, command, color)| {
            let w = label.chars().count() as u16;
            let area = Rect::new(x, row.y, w, 1);
            x += w;
            Button {
                area,
                label,
                command,
                color,
            }
        })
        .collect()
}

/// Split, zoom and close in the top border of a pane at `rect`, when it
/// is wide enough to keep room for its title. Floating panes only close.
fn pane_buttons(rect: Rect, floating: bool) -> Vec<Button> {
    if rect.width < 36 || rect.height < 3 {
        return Vec::new();
    }
    let t = theme::current();
    let row = Rect::new(rect.x + 1, rect.y, rect.width - 3, 1);
    let all = [
        (" ┃ ", Command::SplitRow, t.blue),
        (" ━ ", Command::SplitColumn, t.blue),
        (" ⤢ ", Command::Zoom, t.cyan),
        (" × ", Command::ClosePane, t.danger),
    ];
    place_buttons(row, if floating { &all[3..] } else { &all }, true)
}

/// New workspace, new floating pane and the settings in the sidebar's
/// bottom border.
fn sidebar_buttons(area: Rect) -> Vec<Button> {
    if area.height < 3 {
        return Vec::new();
    }
    let t = theme::current();
    let row = Rect::new(
        area.x + 1,
        area.bottom() - 1,
        area.width.saturating_sub(2),
        1,
    );
    place_buttons(
        row,
        &[
            (" + window ", Command::NewWorkspace, t.success),
            (" ⧉ float ", Command::NewFloat, t.cyan),
            (" ⚙ ", Command::Settings, t.orange),
        ],
        false,
    )
}

fn draw_buttons(frame: &mut Frame, buttons: &[Button]) {
    for button in buttons {
        frame.render_widget(
            Span::styled(
                button.label,
                Style::new().fg(button.color).add_modifier(Modifier::BOLD),
            ),
            button.area,
        );
    }
}

/// A workspace tab: its number, and its name if it has one.
fn tab_label(n: u8, ws: &Workspace) -> String {
    match &ws.name {
        Some(name) => format!(" {n} {name} "),
        None => format!(" {n} "),
    }
}

fn badge_style() -> Style {
    Style::new()
        .fg(theme::current().on_accent)
        .bg(theme::current().accent)
        .add_modifier(Modifier::BOLD)
}

/// `path` cut down to `room` characters, keeping its end, e.g.
/// `…/imkr/src`.
/// The bar's spans for the plugins with `bar = true`: each one's title and
/// the first line its `status` command printed, side by side. The title
/// comes along because the bar, unlike the sidebar, has no heading to say
/// which plugin a line belongs to. The bar is one line and stays one, so a
/// line is shortened when it is tight and left out entirely once `room` no
/// longer holds anything worth reading.
fn bar_plugin_spans(
    plugins: &[crate::plugin::Plugin],
    statuses: &HashMap<String, Vec<String>>,
    room: usize,
) -> Vec<Span<'static>> {
    /// Below this many columns of status a line says nothing — leave it out.
    const LEAST: usize = 6;
    const SEPARATOR: &str = " · ";
    let t = theme::current();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for plugin in plugins.iter().filter(|p| p.bar) {
        let Some(text) = statuses
            .get(&plugin.name)
            .and_then(|lines| lines.first())
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
        else {
            continue;
        };
        let before = if spans.is_empty() {
            0
        } else {
            SEPARATOR.chars().count()
        };
        let title = format!("{} ", plugin.title());
        let free = room
            .saturating_sub(used + before)
            .saturating_sub(title.chars().count());
        // The title is what tells the two apart, so it is never cut: too
        // little room for it and something to read leaves the plugin out.
        if free < text.chars().count().min(LEAST) {
            break;
        }
        let text = clip(text, free);
        // A plugin that leads with ✗ or ● means it, the bar says so.
        let style = match text.chars().next() {
            Some('✗') => Style::new().fg(t.danger).add_modifier(Modifier::BOLD),
            Some('●') => Style::new().fg(t.success),
            _ => Style::new(),
        };
        if before > 0 {
            spans.push(Span::styled(SEPARATOR, Style::new().fg(t.muted)));
        }
        used += before + title.chars().count() + text.chars().count();
        // `muted`, the colour of the bar's other hints, not `subtle`: that
        // one is the theme's selection colour and sits one shade off the
        // bar's own surface, which makes the title vanish there
        // (tokyo-night: #292e42 on #24283b).
        spans.push(Span::styled(title, Style::new().fg(t.muted)));
        spans.push(Span::styled(text, style));
    }
    spans
}

/// `text` cut to `room` columns with an ellipsis, keeping its start: what
/// a status line says comes first. Empty when there is no room at all.
fn clip(text: &str, room: usize) -> String {
    let len = text.chars().count();
    if len <= room {
        return text.to_owned();
    }
    if room < 2 {
        return String::new();
    }
    let head: String = text.chars().take(room - 1).collect();
    format!("{head}…")
}

fn shorten(path: &str, room: usize) -> String {
    let len = path.chars().count();
    if len <= room {
        return path.to_owned();
    }
    if room < 2 {
        return String::new();
    }
    let tail: String = path.chars().skip(len - (room - 1)).collect();
    format!("…{tail}")
}

/// The area inside a pane's border, i.e. the size of its pty.
fn pane_inner(rect: Rect) -> Rect {
    Block::bordered().inner(rect)
}

/// `path` with the home directory written as `~`.
pub(crate) fn tilde(path: &std::path::Path) -> String {
    match std::env::var_os("HOME") {
        Some(home) => match path.strip_prefix(&home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        },
        None => path.display().to_string(),
    }
}

fn shell_name() -> String {
    std::env::var("SHELL")
        .ok()
        .and_then(|shell| shell.rsplit('/').next().map(str::to_owned))
        .unwrap_or_else(|| "shell".into())
}

/// The pane a window shows from another machine (`imkr hosted H PANE
/// [SESSION]`): host, session and pane there.
fn hosted_target(argv: &[String]) -> Option<(String, String, PaneId)> {
    hosted_command(argv)?;
    let host = argv.get(2)?.clone();
    let pane = argv.get(3)?.parse().ok()?;
    let session = argv
        .get(4)
        .cloned()
        .unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned());
    Some((host, session, pane))
}

/// For a window whose program runs on another machine (`imkr hosted`):
/// the line that shows it again after a restart here. Started again on
/// its own, unlike other programs: it restarts nothing there.
fn hosted_command(argv: &[String]) -> Option<String> {
    let imkr = argv.first()?.rsplit('/').next() == Some("imkr");
    if !imkr || argv.get(1).map(String::as_str) != Some("hosted") {
        return None;
    }
    let words: Vec<String> = argv.iter().map(|w| crate::client::sh_quote(w)).collect();
    Some(format!("exec {}", words.join(" ")))
}

/// Where images pasted from another machine are kept: imkr's cache.
fn paste_dir() -> Option<PathBuf> {
    let cache = match std::env::var_os("XDG_CACHE_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    Some(cache.join("imkr/paste"))
}

/// How soon a pane pushes the same kind again.
const PUSH_AGAIN: Duration = Duration::from_secs(120);

/// `label` with what the agent says it does after it, if anything.
fn with_title(label: String, title: &str) -> String {
    if title.is_empty() {
        label
    } else {
        format!("{label} · {title}")
    }
}

/// Accounts whose login went from one person to another between two
/// looks (`App::watch_place_logins`): `(tool, name)`, was, is. Logging
/// out or in after being logged out is no change of person.
fn login_changes(
    before: &HashMap<(String, String), Option<String>>,
    now: &HashMap<(String, String), Option<String>>,
) -> Vec<((String, String), String, String)> {
    let mut changed: Vec<_> = now
        .iter()
        .filter_map(|(place, is)| {
            let was = before.get(place)?.as_ref()?;
            let is = is.as_ref()?;
            (was != is).then(|| (place.clone(), was.clone(), is.clone()))
        })
        .collect();
    changed.sort();
    changed
}

/// Which of Claude Code's account dialogs the end of a screen shows:
/// `owner` (the conversation started under another login) or `trust`
/// (the folder, asked once per account).
fn account_dialog(tail: &str) -> Option<&'static str> {
    if tail.contains("This session belongs to another") {
        Some("owner")
    } else if tail.contains("Is this a project you created or one you trust")
        || tail.contains("Yes, I trust this folder")
    {
        Some("trust")
    } else {
        None
    }
}

/// What imkr says about an account dialog in pane `id`.
fn account_dialog_text(dialog: &str, id: PaneId, account: &str) -> String {
    match dialog {
        "owner" => format!(
            "pane {id}: Claude Code asks which account — its conversation started under another \
             login than account {account} has now (a /login in an agent of {account} changes \
             them all). Exit, then Ctrl+B s c to the account it started in; \"Copy to …\" \
             shares the conversation with the new one"
        ),
        _ => format!(
            "pane {id}: Claude Code asks whether to trust this folder — each account keeps its \
             own list, so account {account} asks once; answer in the pane"
        ),
    }
}

#[cfg(test)]
mod tests {

    /// 02.12.2026: a /login in the keeper made the account acme
    /// department; every bee in it went with it, unsaid. A change of
    /// person is said, logging out or in again is not.
    #[test]
    fn a_login_that_changes_person_under_an_account_is_noticed() {
        let place = |name: &str| ("claude".to_owned(), name.to_owned());
        let before: HashMap<_, _> = [
            (place("acme"), Some("info@y|o2".to_owned())),
            (place("alice"), Some("alice@x|o1".to_owned())),
            (place("bob"), None),
        ]
        .into();
        let now: HashMap<_, _> = [
            (place("acme"), Some("team@x|o1".to_owned())),
            (place("alice"), None),
            (place("bob"), Some("bob@x|o1".to_owned())),
            (place("new"), Some("new@x|o1".to_owned())),
        ]
        .into();
        assert_eq!(
            login_changes(&before, &now),
            [(
                place("acme"),
                "info@y|o2".to_owned(),
                "team@x|o1".to_owned()
            )]
        );
    }

    /// The two dialogs Claude Code shows because of accounts, as measured
    /// with 2.1.334 (the owner one in the bees of 02.12., the trust one
    /// after `account switch` in the probe of the same day).
    #[test]
    fn claude_codes_account_dialogs_are_told_apart() {
        let owner = "This session belongs to another account\n\n  Started as\n  alice@x\n  \
                     Logged in as\n  team@x\n\n  ❯ Exit Claude Code\n    Change login";
        let trust = " Quick safety check: Is this a project you created or one you trust?\n \
                     ❯ No, exit\n   Yes, I trust this folder";
        assert_eq!(account_dialog(owner), Some("owner"));
        assert_eq!(account_dialog(trust), Some("trust"));
        assert_eq!(account_dialog("❯ Try \"how do I log an error?\""), None);
        assert!(account_dialog_text("owner", 3, "acme").contains("pane 3"));
    }

    #[test]
    fn the_usage_popup_runs_this_binary_not_the_one_in_the_path() {
        // #1624: `sh -c "imkr …"` in a server without ~/.cargo/bin in its
        // PATH ended with 127 and the popup was gone at once.
        let argv = usage_popup("/opt/imkr-test/imkr");
        assert_eq!(argv, ["/opt/imkr-test/imkr", "account", "usage", "--wait"]);
        assert!(!argv.iter().any(|a| a == "sh" || a == "-c"));
        // The binary is found without any PATH at all.
        let exe = imkr_path();
        let out = std::process::Command::new(&usage_popup(&exe)[0])
            .arg("--version")
            .env_clear()
            .output();
        assert!(out.is_ok(), "{exe} did not start without a PATH: {out:?}");
    }

    #[test]
    fn codex_without_tooltips_keeps_cursor_draft_and_history_guards() {
        for (rows, cols) in [(21, 48), (85, 230)] {
            let mut screen = crate::term::Parser::new(rows, cols, 100);
            let start = rows - 2;
            let draw = |input: &str, cursor: u16| {
                format!(
                    "\x1b[2J\x1b[H› old historical ? for shortcuts\x1b[{start};1H› {input}\r\n\r\n  fake default\x1b[{start};{cursor}H\x1b[?2004h"
                )
            };
            screen.process(draw("\x1b[2mAsk Codex to do anything\x1b[0m", 3).as_bytes());
            assert_eq!(super::codex_composer(&screen).as_deref(), Some(""));
            // Even identical words are a draft when not dim, including
            // when the user moved Home to the beginning of that draft.
            for input in [
                "Ask Codex to do anything",
                "human draft",
                "[Pasted Content 1142 chars]",
            ] {
                screen.process(draw(input, 3).as_bytes());
                assert!(super::codex_composer(&screen).is_some_and(|s| !s.is_empty()));
            }
            screen.process(draw("\x1b[2mAsk Codex to do anything\x1b[0m", 4).as_bytes());
            assert!(super::codex_composer(&screen).is_some_and(|s| !s.is_empty()));
            // A history match or a dialog cursor outside the composer
            // cannot turn this into an empty input line.
            screen.process(b"\x1b[1;3H");
            assert!(super::codex_composer(&screen).is_none());
            // The live wide snapshot has a multiline non-dim draft and
            // its cursor on a trailing empty input row, above the separate
            // blank separator. Recognize that geometry without releasing it.
            let first = rows - 6;
            screen.process(format!(
                "\x1b[2J\x1b[{first};1H› pending message\r\n  second line\r\n  third line\r\n  fourth line\r\n\r\n\r\n  fake default\x1b[{start};3H\x1b[?2004h"
            ).as_bytes());
            assert!(super::codex_composer(&screen).is_some_and(|s| s.contains("pending message")));
            screen.process(
                "\x1b[2J\x1b[HApproval required\r\n› 1. Yes\r\n  2. No\x1b[2;3H".as_bytes(),
            );
            assert!(super::codex_composer(&screen).is_none());
        }
    }

    /// Codex 0.170 in a 21x48 pane after its first turn, as
    /// `tests/codex_submit.py` saw it (idea #641): the status under the
    /// composer wraps over four rows. With one status row recognised only,
    /// imkr saw no composer here — on 7f3a41e it held a message to it for
    /// good ("what was typed in before is still in its input line"), and
    /// with `send` refusing where it cannot see, every `send` failed.
    #[test]
    fn codex_composer_reads_a_status_wrapped_over_several_rows() {
        let draw = |input: &str, status: &[&str]| {
            let mut screen = crate::term::Parser::new(21, 48, 100);
            let start = 21 - status.len() - 1;
            screen.process(
                format!(
                    "\x1b[2J\x1b[H› MARKER_COMPLETE\r\n\r\n• ACK MARKER_COMPLETE\x1b[{start};1H› {input}\r\n\r\n{}\x1b[{start};3H\x1b[?2004h",
                    status.join("\r\n")
                )
                .as_bytes(),
            );
            screen
        };
        let status = [
            "  fake default · /tmp/imkr-submit-1343-ll4rqr54/",
            "  work · [imkr message from submit-worker/0]",
            "  MARKER_COMPLETE",
            "  ← for agents         ⚠ 1 warning · f2 to view",
        ];
        let empty = draw("\x1b[2mAsk Codex to do anything\x1b[0m", &status);
        assert_eq!(super::codex_composer(&empty).as_deref(), Some(""));
        let draft = draw("HUMAN_DRAFT", &status);
        assert_eq!(
            super::codex_composer(&draft).as_deref(),
            Some("› HUMAN_DRAFT")
        );
        // The old geometry still holds.
        let one = draw("\x1b[2mAsk Codex to do anything\x1b[0m", &status[..1]);
        assert_eq!(super::codex_composer(&one).as_deref(), Some(""));
        // More than that is not a layout imkr knows: it sees no composer.
        let five = [status[0]; 5];
        let unknown = draw("\x1b[2mAsk Codex to do anything\x1b[0m", &five);
        assert_eq!(super::codex_composer(&unknown), None);
    }

    fn codex_screen(input: &str, history: &str) -> crate::term::Parser {
        let mut screen = crate::term::Parser::new(24, 100, 100);
        screen.process(
            format!(
                "{history}\r\n\r\n› {input}\r\n\r\n  GPT-6 · test\r\n  ? for shortcuts\x1b[3;3H"
            )
            .as_bytes(),
        );
        // Position at the composer, including for multiline input.
        let row = history.split("\r\n").count() + 2;
        screen.process(format!("\x1b[{row};3H").as_bytes());
        screen
    }

    /// Codex's composer counts for `send` too (idea #641), read by the same
    /// `codex_composer` that holds mail back (#1339): a draft refuses, the
    /// dim suggestion of an empty one does not, an unfamiliar layout is
    /// "cannot see". Only for Codex: the same rows in another program
    /// are not its input line.
    #[test]
    fn send_sees_the_codex_composer() {
        let draft = codex_screen("a real draft", "earlier answer");
        assert_eq!(
            super::input_standing(None, Some("codex"), &draft).as_deref(),
            Some("a real draft")
        );
        let empty = codex_screen("\x1b[2mAsk Codex to do anything\x1b[0m", "earlier answer");
        assert_eq!(
            super::input_standing(None, Some("codex"), &empty).as_deref(),
            Some("")
        );
        let mut dialog = codex_screen("old", "earlier answer");
        dialog.process(b"\x1b[2J\x1b[Hnew shell after restart");
        assert_eq!(super::input_standing(None, Some("codex"), &dialog), None);
        assert_eq!(super::input_standing(None, Some("pi"), &draft), None);
        // What the pane sees itself goes first.
        assert_eq!(
            super::input_standing(Some("x".into()), Some("codex"), &draft).as_deref(),
            Some("x")
        );
    }

    #[test]
    fn codex_history_is_not_its_composer_even_for_a_sub_tick_answer() {
        let text = "message that was already answered";
        let screen = codex_screen(
            "\x1b[2mAsk Codex to do anything\x1b[0m",
            &format!("› {text}"),
        );
        // This is precisely the false hold from #1339, with no Working
        // sample between submission and the fast completed answer.
        assert!(crate::pane::shows_text(
            &crate::agent::tail(&screen, 8),
            text
        ));
        let input = super::codex_composer(&screen).unwrap();
        assert!(!crate::pane::shows_text(&input, text));
    }

    #[test]
    fn codex_composer_preserves_stuck_input_and_wrapped_long_messages() {
        let text = "long mail message ".repeat(45);
        let screen = codex_screen(&text, "earlier answer");
        let input = super::codex_composer(&screen).unwrap();
        assert!(crate::pane::shows_text(&input, &text));
        let pasted = codex_screen("[Pasted Content 17321 chars]", "earlier answer");
        assert!(!super::codex_composer(&pasted).unwrap().is_empty());
        let draft = codex_screen("a real draft", "earlier answer");
        assert!(
            super::codex_composer(&draft)
                .unwrap()
                .contains("a real draft")
        );
    }

    #[test]
    fn codex_dialog_or_unfamiliar_layout_is_not_an_empty_composer() {
        let mut screen = codex_screen("old message", "earlier answer");
        screen.process(b"\x1b[10;1HApproval required\r\n> Yes\x1b[11;3H");
        assert!(super::codex_composer(&screen).is_none());
        screen.process(b"\x1b[2J\x1b[Hnew shell after restart");
        assert!(super::codex_composer(&screen).is_none());
    }

    use crate::agent::AgentState;

    #[test]
    fn account_switch_resumes_only_the_same_agent() {
        for tool in ["claude", "codex"] {
            let account = crate::account::Account {
                tool: tool.into(),
                name: "work".into(),
                ..Default::default()
            };
            let mut config = crate::config::Config::default();
            config
                .agent_commands
                .insert(tool.into(), format!("{tool} --model 'custom model'"));
            let run = |same, session| {
                super::account_switch_line("/tmp/my imkr", &config, &account, same, session)
            };
            let resumed = run(true, Some("saved-session"));
            assert!(resumed.contains("saved-session"));
            assert!(resumed.contains("custom model"));
            assert!(resumed.contains(if tool == "codex" {
                "resume"
            } else {
                "--resume"
            }));
            let fresh = run(false, Some("foreign-session"));
            assert!(!fresh.contains("foreign-session"));
            assert!(!fresh.contains("resume"));
            assert!(fresh.contains("custom model"));
            assert!(fresh.contains("'/tmp/my imkr' account run"));
            let fallback = run(true, None);
            assert!(fallback.contains(if tool == "codex" {
                "--last"
            } else {
                "--continue"
            }));
        }
    }

    /// A pane running a stand-in for Claude Code: it draws an input line
    /// holding `inside` and writes every byte it gets to `log`, raw, so the
    /// tests can see what the program in the pane really received.
    fn stand_in(inside: &str, log: &std::path::Path) -> crate::pane::Pane {
        let rule = "─".repeat(40);
        // Raw like Claude Code: no line discipline that could swallow or
        // act on Ctrl+U before the program sees it.
        let script = format!(
            "stty raw -echo; printf '%s\\r\\n%s\\r\\n%s\\r\\n' '{rule}' '{inside}' '{rule}'; \
             exec cat > '{}'",
            log.display()
        );
        running(script, log)
    }

    /// A pane running `script`, once it shows an input line and `log` is there.
    fn running(script: String, log: &std::path::Path) -> crate::pane::Pane {
        let (events, _rx) = std::sync::mpsc::channel();
        // Kept alive by the reader thread for as long as the pane reads.
        std::mem::forget(_rx);
        let command = ["sh".to_owned(), "-c".to_owned(), script];
        let pane = crate::pane::Pane::spawn(
            crate::pane::Spawn {
                id: 7,
                rows: 12,
                cols: 60,
                cwd: None,
                command: &command,
                socket: std::path::Path::new("/nonexistent/imkr-test.sock"),
                accounts: &Default::default(),
            },
            events,
        )
        .unwrap();
        let start = std::time::Instant::now();
        while pane.input_line().is_none() || !log.exists() {
            assert!(
                start.elapsed().as_secs() < 10,
                "the stand-in never drew its line"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        pane
    }

    /// What the program in the pane got, after it had time to get it.
    fn received(log: &std::path::Path) -> String {
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::read_to_string(log).unwrap()
    }

    fn log_in(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("imkr-send-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("got")
    }

    /// The incident behind idea #641, on 19.11.2026: "Variante B, bau es im
    /// Paket" stood unsent in a bee's input line, the opposite of what its
    /// keeper had decided — and the keeper's next `imkr send` would have
    /// sent it along with its own Enter. Had it been `/exit`, the keeper's
    /// message would have set it off.
    ///
    /// Not "there is an error": the program in the pane gets NOTHING.
    #[test]
    fn send_types_nothing_into_an_input_line_that_holds_something() {
        let log = log_in("refused");
        let mut pane = stand_in("❯ Variante B, bau es im Paket", &log);
        let done = super::send_into(&mut pane, "Variante A gilt", true, true, false).unwrap();
        assert_eq!(
            done,
            super::SendDone::Refused(
                "its input line holds «Variante B, bau es im Paket», unsent".into()
            )
        );
        assert_eq!(received(&log), "", "the program got something");
    }

    /// `--append` types after it, as `send` always did: text and Enter.
    #[test]
    fn send_with_append_types_after_what_stands_there() {
        let log = log_in("append");
        let mut pane = stand_in("❯ halb geschrieben", &log);
        let done = super::send_into(&mut pane, "weiter", true, false, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert_eq!(received(&log), "weiter\r");
    }

    /// An empty input line: `send` is what it always was.
    #[test]
    fn send_into_an_empty_input_line_types_as_before() {
        let log = log_in("empty");
        let mut pane = stand_in("❯ ", &log);
        let done = super::send_into(&mut pane, "hallo", true, true, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert_eq!(received(&log), "hallo\r");
    }

    /// Measured in the test world: a paste typed in without Enter, and an
    /// `imkr send` right after it saw an empty line — Claude Code had not
    /// drawn the paste yet — and sent it along. The stand-in here never
    /// draws what it gets: the slowest program there can be.
    #[test]
    fn send_right_after_keys_waits_for_the_screen() {
        let log = log_in("lately");
        let mut pane = stand_in("❯ ", &log);
        let typed = super::send_into(&mut pane, "zeile eins", false, false, false).unwrap();
        assert_eq!(typed, super::SendDone::Typed);
        let done = super::send_into(&mut pane, "/help", true, true, false).unwrap();
        assert!(matches!(done, super::SendDone::Refused(_)), "{done:?}");
        assert_eq!(received(&log), "zeile eins", "the Enter went in after it");
    }

    /// A pane running a stand-in for an agent's input line that takes keys
    /// as Claude Code does: it draws what it gets in its box, Backspace
    /// and Ctrl+U delete, Enter sends the line (empties it). Every byte
    /// goes to `log`, raw.
    fn echoing(log: &std::path::Path) -> crate::pane::Pane {
        let program = log.with_file_name("line.py");
        std::fs::write(
            &program,
            r#"
import os, sys, tty
tty.setraw(0)
log = open(sys.argv[1], "wb", buffering=0)
line = ""
def draw():
    rule = "\u2500" * 40
    os.write(1, ("\x1b[H\x1b[2J" + rule + "\r\n\u276f " + line + "\r\n" + rule + "\r\n").encode())
draw()
while True:
    got = os.read(0, 1024)
    if not got:
        break
    log.write(got)
    for c in got.decode("utf-8", "replace"):
        if c == "\x15" or c == "\r":
            line = ""
        elif c == "\x7f":
            line = line[:-1]
        elif c >= " ":
            line += c
    draw()
"#,
        )
        .unwrap();
        running(
            format!("exec python3 '{}' '{}'", program.display(), log.display()),
            log,
        )
    }

    /// Waits until the pane shows `want` in its input line.
    fn shows_line(pane: &crate::pane::Pane, want: &str) {
        let start = std::time::Instant::now();
        while pane.input_line().as_deref() != Some(want) {
            assert!(
                start.elapsed().as_secs() < 5,
                "the line never showed {want:?}: {:?}",
                pane.input_line()
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// `--clear` sends keys that delete, and nothing that sends: no Enter,
    /// no Esc (stops a working agent), no Ctrl+C (ends an idle Claude).
    /// Here on a line imkr filled itself — the only one it clears (idea
    /// #641, see `clear_leaves_what_imkr_did_not_type_alone`).
    #[test]
    fn clearing_the_input_line_sends_nothing() {
        let log = log_in("clear");
        let mut pane = echoing(&log);
        shows_line(&pane, "");
        let typed = super::send_into(&mut pane, "/help", false, true, false).unwrap();
        assert_eq!(typed, super::SendDone::Typed);
        shows_line(&pane, "/help");
        let done = super::send_into(&mut pane, "", true, false, true).unwrap();
        assert_eq!(done, super::SendDone::Cleared(Some("/help".into())));
        shows_line(&pane, "");
        let got = received(&log);
        let keys = got.strip_prefix("/help").expect("what imkr typed first");
        assert!(!keys.is_empty(), "nothing cleared");
        assert!(
            keys.bytes().all(|b| matches!(b, 0x0b | 0x15 | 0x7f)),
            "more than deleting keys: {keys:?}"
        );
        // Text given along is not typed by the clearing request itself:
        // `imkr send --clear TEXT` sends it only once the line is seen empty.
        let log = log_in("clear-text");
        let mut pane = echoing(&log);
        shows_line(&pane, "");
        super::send_into(&mut pane, "/help", false, true, false).unwrap();
        shows_line(&pane, "/help");
        super::send_into(&mut pane, "neu", true, false, true).unwrap();
        assert!(!received(&log).contains("neu"));
    }

    /// Rank 1 of idea #641: `--clear` used to empty any line it could see,
    /// and what it throws away can be the half-written line of a person —
    /// never stored anywhere. It clears only a line imkr filled itself.
    ///
    /// Not "there is a message": the program in the pane gets NO deleting
    /// key, and the line still stands.
    #[test]
    fn clear_leaves_what_imkr_did_not_type_alone() {
        // Written by somebody else — imkr never typed here.
        let log = log_in("clear-foreign");
        let mut pane = stand_in("❯ halber Satz von Hand", &log);
        let done = super::send_into(&mut pane, "", true, false, true).unwrap();
        assert!(
            matches!(&done, super::SendDone::Kept(why) if why.contains("«halber Satz von Hand»")),
            "{done:?}"
        );
        assert_eq!(received(&log), "", "the program got something");

        // imkr filled it, then a person added to it by hand.
        let log = log_in("clear-touched");
        let mut pane = echoing(&log);
        shows_line(&pane, "");
        super::send_into(&mut pane, "Apfel", false, true, false).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        pane.note_typed(b" Birne");
        pane.write(b" Birne").unwrap();
        shows_line(&pane, "Apfel Birne");
        let done = super::send_into(&mut pane, "", true, false, true).unwrap();
        assert!(
            matches!(&done, super::SendDone::Kept(why) if why.contains("by hand")),
            "{done:?}"
        );
        assert_eq!(received(&log), "Apfel Birne", "deleting keys went in");
        assert_eq!(pane.input_line().as_deref(), Some("Apfel Birne"));

        // imkr typed after somebody's text with `--append`: the line holds
        // both, and is no longer imkr's alone.
        let log = log_in("clear-appended");
        let mut pane = echoing(&log);
        shows_line(&pane, "");
        pane.note_typed(b"Kirsche");
        pane.write(b"Kirsche").unwrap();
        shows_line(&pane, "Kirsche");
        super::send_into(&mut pane, " Pflaume", false, false, false).unwrap();
        shows_line(&pane, "Kirsche Pflaume");
        let done = super::send_into(&mut pane, "", true, false, true).unwrap();
        assert!(matches!(done, super::SendDone::Kept(_)), "{done:?}");
        assert_eq!(received(&log), "Kirsche Pflaume", "deleting keys went in");
    }

    /// Who the line belongs to, as `--clear` decides it (idea #641).
    #[test]
    fn a_line_is_imkrs_only_while_nobody_typed_after_it() {
        use std::time::{Duration, Instant};
        let then = Instant::now();
        let later = then + Duration::from_millis(1);
        assert!(super::imkrs_line(Some(later), None));
        assert!(super::imkrs_line(Some(later), Some(then)));
        // A key by hand after imkr typed — Enter included.
        assert!(!super::imkrs_line(Some(then), Some(later)));
        // imkr never filled it, or not while it was its own.
        assert!(!super::imkrs_line(None, None));
        assert!(!super::imkrs_line(None, Some(then)));
        assert_eq!(super::clear_hold("x", Some(later), Some(then), false), None);
        assert_eq!(super::clear_hold("x", Some(later), Some(then), true), None);
        let foreign = super::clear_hold("/exit", None, None, false).unwrap();
        assert!(foreign.contains("«/exit»") && foreign.contains("did not type"));
        let by_hand = super::clear_hold("/exit", Some(then), Some(later), false).unwrap();
        assert!(by_hand.contains("by hand"));
        // After `imkr update` the refusal names the update as its reason
        // (the keeper's condition): otherwise the first `--clear` after
        // every update looks like a bug.
        let updated = super::clear_hold("/exit", None, None, true).unwrap();
        assert!(updated.contains("imkr update") && updated.contains("Not an error"));
    }

    /// Rank 2 of idea #641: where imkr cannot see the input line — every
    /// shell measured, vim, a program it does not know — `send` used to
    /// type as always. Unknown is a reason not to: in that case the harm
    /// has no bound (in a shell the Enter runs what stands there).
    ///
    /// Not "there is a message": the program in the pane gets NOTHING.
    #[test]
    fn send_types_nothing_where_it_cannot_see_the_input_line() {
        let log = log_in("unseen");
        let (events, _rx) = std::sync::mpsc::channel();
        std::mem::forget(_rx);
        // A shell-like line with no marks: imkr cannot tell where it is.
        let command = [
            "sh".to_owned(),
            "-c".to_owned(),
            format!(
                "stty raw -echo; printf '$ rm -rf build'; exec cat > '{}'",
                log.display()
            ),
        ];
        let mut pane = crate::pane::Pane::spawn(
            crate::pane::Spawn {
                id: 8,
                rows: 12,
                cols: 60,
                cwd: None,
                command: &command,
                socket: std::path::Path::new("/nonexistent/imkr-test.sock"),
                accounts: &Default::default(),
            },
            events,
        )
        .unwrap();
        let start = std::time::Instant::now();
        while !log.exists() || !pane.read(Some(5)).contains("rm -rf build") {
            assert!(start.elapsed().as_secs() < 10, "the stand-in never started");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(pane.input_line(), None, "imkr sees a line here after all");
        let done = super::send_into(&mut pane, "/help", true, true, false).unwrap();
        assert!(
            matches!(&done, super::SendDone::Refused(why) if why.contains("cannot see")),
            "{done:?}"
        );
        assert_eq!(received(&log), "", "the program got something");
        // `--clear` cannot help there either: it sees nothing to clear.
        let done = super::send_into(&mut pane, "", true, false, true).unwrap();
        assert_eq!(done, super::SendDone::Cleared(None));
        assert_eq!(received(&log), "", "the program got something");
        // `--append` is the deliberate way past it, typed as always.
        let done = super::send_into(&mut pane, "/help", true, false, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert_eq!(received(&log), "/help\r");
    }

    /// A shell at its prompt says where its command line begins (OSC 133
    /// `B`); what stands from there to the cursor was written and not run.
    /// A stand-in, because a real zsh would read a config of its own.
    #[test]
    fn send_types_nothing_after_a_shell_line_somebody_began() {
        let log = log_in("shell");
        let script = format!(
            "stty raw -echo; printf '\\033]133;A\\007$ \\033]133;B\\007rm -rf build'; \
             exec cat > '{}'",
            log.display()
        );
        let mut pane = running(script, &log);
        assert_eq!(pane.input_line().as_deref(), Some("rm -rf build"));
        let done = super::send_into(&mut pane, "ls", true, true, false).unwrap();
        assert!(matches!(done, super::SendDone::Refused(_)), "{done:?}");
        assert_eq!(received(&log), "");
    }

    /// Why `send` must not type, from what imkr sees (idea #641).
    #[test]
    fn send_holds_only_for_something_unsent() {
        let hold = |standing, drafting| super::send_hold(standing, drafting, false);
        assert_eq!(hold(Some(""), false), None);
        assert_eq!(hold(Some("  "), false), None);
        // The screen decides where imkr sees the line, also over a key the
        // user pressed long ago.
        assert_eq!(hold(Some(""), true), None);
        assert!(hold(Some("/exit"), false).unwrap().contains("«/exit»"));
        // Keys a moment ago: an empty line on the screen proves nothing
        // yet, the program may not have drawn them (measured with a paste).
        assert!(super::send_hold(Some(""), false, true).is_some());
        assert!(super::send_hold(None, false, true).is_some());
        assert!(
            super::send_hold(Some("x"), false, true)
                .unwrap()
                .contains("«x»")
        );
        // A long one is quoted short, on one line.
        let long = format!("git push --force\n{}", "x".repeat(200));
        let why = hold(Some(&long), false).unwrap();
        assert!(why.contains("«git push --force xxx") && why.contains("…»"));
        assert!(!why.contains('\n'));
        // Where it sees no line, a line begun by hand still holds.
        assert!(hold(None, true).is_some());
        // And so does a line nobody touched (rank 2 of idea #641). Until
        // v0.21.113 this was `None`: "refusing every pane imkr cannot read
        // would make `send` useless for programs it does not know". That
        // weighed convenience against harm that has no bound — in a shell
        // the Enter runs whatever stands there. Unknown is a reason not to
        // type; `--append` types anyway.
        assert!(hold(None, false).unwrap().contains("cannot see"));
    }

    /// "Who typed that into this window?" is one call (idea #641): every
    /// `send` leaves its sender in the log `imkr mail` reads — typed,
    /// refused or cleared.
    #[test]
    fn every_send_leaves_its_sender_in_the_log() {
        use super::{SendDone, send_note};
        let keeper = "claude@workstation:calendar-pkg/0";
        let typed = send_note(&SendDone::Typed, keeper, "Variante A", true).unwrap();
        assert_eq!(typed.what, crate::protocol::MailWhat::Send);
        assert_eq!(typed.peer, keeper);
        assert_eq!(typed.text, "Variante A ⏎");
        let mut shown = serde_json::to_value(&typed).unwrap();
        shown["pane"] = 3.into();
        let line = crate::cli::mail_line(&shown);
        assert!(
            line.contains(&format!("{keeper} typed into pane 3")),
            "{line}"
        );
        assert!(line.contains("Variante A"), "{line}");

        let refused =
            send_note(&SendDone::Refused("it holds «x»".into()), keeper, "y", true).unwrap();
        assert_eq!(refused.what, crate::protocol::MailWhat::Refused);
        assert_eq!(refused.peer, keeper);
        let line = crate::cli::mail_line(&serde_json::to_value(&refused).unwrap());
        assert!(line.contains(keeper) && line.contains("refused"), "{line}");

        let cleared =
            send_note(&SendDone::Cleared(Some("/exit".into())), keeper, "", true).unwrap();
        assert_eq!(cleared.why.as_deref(), Some("/exit"));
        let line = crate::cli::mail_line(&serde_json::to_value(&cleared).unwrap());
        assert!(line.contains(keeper) && line.contains("/exit"), "{line}");
        // Emptying an empty line is nothing to note.
        assert_eq!(
            send_note(&SendDone::Cleared(Some(String::new())), keeper, "", true),
            None
        );
    }

    /// One round of deleting keys per row of the line, and one more.
    #[test]
    fn clearing_keys_reach_every_row() {
        assert_eq!(super::clearing_keys("a"), "\x0b\x15\x7f".repeat(2));
        assert_eq!(super::clearing_keys("a\nb\nc"), "\x0b\x15\x7f".repeat(4));
    }

    /// Enter goes again only where something is really stuck — never into a
    /// pane somebody has touched since, where it would send what they are
    /// writing (the keeper's warning, #9379).
    #[test]
    fn enter_goes_again_only_where_something_is_stuck() {
        // (began a turn, the user typed since, the text is still shown)
        let again = super::enter_again;
        // What `imkr spawn` ran into: the briefing stands in the input
        // line, the agent never said it began anything.
        assert!(again(false, false, true));
        // It said it began a turn: the Enter arrived. Even an agent that
        // was done again two seconds later said so in between.
        assert!(!again(true, false, true));
        assert!(!again(true, false, false));
        // Nothing of it on the screen any more: nothing can be stuck.
        assert!(!again(false, false, false));
        // Somebody has typed there since: never, whatever else is true.
        // An Enter would send what they are writing — the whole point.
        for began in [false, true] {
            for shown in [false, true] {
                assert!(!again(began, true, shown));
            }
        }
    }

    /// What the bee `mailbox-freelancer` lost on 03.11.2026 (#1307): imkr
    /// typed a decision of the user's into it at 12:18:33, and at 12:18:38
    /// its agent was restarted by an account switch, which emptied the
    /// input line. Claude Code 2.1.238 came back with its resume prompt —
    /// an `isMeta` "Continue from where you left off." with a synthetic
    /// 0-token answer — and that raised `Pane::prompts`, the whole proof
    /// v0.21.93 went by. So imkr wrote the message off as taken and told
    /// nobody. The agent had never seen a word of it: 0 occurrences in its
    /// transcript, against 3 for every message its hook fetched.
    ///
    /// The count cannot be the proof, whoever wrote the other prompt. What
    /// the agent took has to carry the message.
    #[test]
    fn a_prompt_that_carries_none_of_the_message_is_no_proof_it_went_off() {
        let took = super::prompt_took;
        let msg = "ENTSCHEIDUNG von Alice: die Weiche (a)/(b) ist beantwortet, nimm (b).";
        // The real case: the resume prompt after the restart. The count went
        // up — 2 against the 1 it had when the message was typed in — and
        // that used to pass for proof.
        let resumed = [(2, "Continue from where you left off.".to_owned())];
        assert!(!took(&resumed, 1, msg));
        // The agent really took it: the prompt it hands over carries the
        // message, header and all.
        let real = [(
            2,
            format!("[imkr message from claude@workstation:ai-brain/0] {msg}"),
        )];
        assert!(took(&real, 1, msg));
        // A prompt from before the message was typed in says nothing about
        // it, however well the text matches.
        assert!(!took(&[(1, format!("asked for: {msg}"))], 1, msg));
        // A prompt of somebody else's first and the message after it: taken.
        let mixed = [
            (2, "Continue from where you left off.".to_owned()),
            (3, format!("{msg} Und leg los.")),
        ];
        assert!(took(&mixed, 1, msg));
        // Nothing taken at all is not proof either — that is the case that
        // has to end up as overdue rather than as a tick.
        assert!(!took(&[], 1, msg));
    }

    /// Mail its hook fetched is kept until the agent shows it survived the
    /// hand-over, and ANY state it reports shows that (#1313).
    ///
    /// `Working` alone was the obvious candidate and does not work: after a
    /// `Stop` with `decision: block` the agent carries on in the same run
    /// without a new user prompt, so it reports working only if it uses a
    /// tool. One that answers a message in text alone never does — and the
    /// copy would then sit there until the next SIGTERM and be delivered a
    /// second time. A proof that does not always arrive turns the rare
    /// duplicate into the normal case.
    #[test]
    fn any_state_an_agent_reports_shows_it_survived_the_hand_over() {
        let done = super::handed_done;
        for state in [
            AgentState::Idle,
            AgentState::Done,
            AgentState::Working,
            AgentState::Blocked,
            AgentState::Failed,
        ] {
            assert!(done(Some(state)), "{state:?}");
        }
        // `SessionEnd` reports no state at all, and that is the one case
        // that is not proof but the opposite: the agent is gone, and what
        // it never acted on has to go back.
        assert!(!done(None));
    }

    /// A pane whose agent was ended to start again in another account has
    /// no agent at all: the bare shell is in front, and what is typed
    /// there the shell eats — a note without imkr's header even runs as a
    /// command (#1314). So that state holds a message back ahead of
    /// everything else, and says why.
    ///
    /// The flag is **both** halves of the window, `switching` and
    /// `resumed`. `finish_switches` removes the pane from `switching` and
    /// only then types the restart command, so the half guarded by
    /// `resumed` is the one where the shell is really in front. Watching
    /// only the first half leaves the dangerous one open.
    #[test]
    fn nothing_is_typed_into_a_pane_whose_agent_is_being_switched() {
        let hold = super::mail_hold;
        let switching = Some("its agent is restarting in another account");
        // The dangerous window, either half: SIGTERM has gone or the
        // restart command is running, the shell is in front, and
        // `agent_now` therefore says "no agent" — which used to mean
        // "deliverable right away".
        assert_eq!(hold(true, false, false, None, false), switching);
        // Whatever else is true of the pane, including the states that
        // otherwise take a message at once.
        for state in [
            None,
            Some(AgentState::Idle),
            Some(AgentState::Done),
            Some(AgentState::Failed),
            Some(AgentState::Working),
            Some(AgentState::Blocked),
        ] {
            for queues in [false, true] {
                assert_eq!(
                    hold(true, false, false, state, queues),
                    switching,
                    "{state:?}"
                );
            }
        }
        // Not switching: nothing changes for anybody else.
        assert_eq!(hold(false, false, false, None, false), None);
    }

    /// Not every sender of a message is a pane that can be told it did not
    /// arrive (#1307): a person typing `imkr msg` in a terminal, and the
    /// review and notepad, all put messages in the mailbox. A notice sent
    /// to an address guessed out of those would look like one that went
    /// out, which is the kind of lie this whole change is about.
    #[test]
    fn only_a_pane_can_be_told_its_message_did_not_arrive() {
        let place = super::sender_place;
        // A pane here, with and without its session named.
        assert_eq!(place("claude@imker/0"), Some((None, "imker".into(), 0)));
        assert_eq!(place("3"), Some((None, "default".into(), 3)));
        // A pane on another machine: the notice goes there over ssh. Not
        // `laptop`: run on the laptop, that is this machine and rightly None
        // (#1371).
        assert_eq!(
            place("claude@elsewhere:imker/7"),
            Some((Some("elsewhere".into()), "imker".into(), 7))
        );
        // Nobody to tell.
        assert_eq!(place("the user at workstation"), None);
        assert_eq!(place("review"), None);
        assert_eq!(place("notes"), None);
        assert_eq!(place(""), None);
        // A pane named rather than numbered cannot be addressed back: the
        // name is this machine's word for it, not the sender's.
        assert_eq!(place("imker/claude"), None);
    }

    /// A parked agent is typed to however many messages wait for it
    /// (#1538). Until then two pending messages sent all of them to the
    /// hook, and a parked agent fires none: five messages waited 31
    /// minutes at one keeper on 20.11.2026, until a person
    /// wrote to it. The order the old rule kept (#1307) is now kept by
    /// `take_mail`, which hands nothing out while a typed message stands
    /// unconfirmed.
    #[test]
    fn a_parked_agent_is_reached_however_many_messages_wait() {
        // (fetches its own mail, busy, seconds old)
        let hook = super::waits_for_hook;
        let old = super::HOOK_WITHIN + 1;
        // Parked, past the grace: typed to, or nothing would ever reach it.
        assert!(!hook(true, false, old));
        // Working: waits, however long the turn takes.
        assert!(hook(true, true, old));
        // Fresh: the `Stop` of a turn that has just ended is on its way.
        assert!(hook(true, false, 0));
        // No hook of its own — a Codex with untrusted hooks, pi, a plain
        // shell: always typed to, whatever else is true.
        for busy in [false, true] {
            for age in [0, old] {
                assert!(!hook(false, busy, age), "{busy} {age}");
            }
        }
    }

    /// The keys only guess at a draft; where imkr sees the input line, the
    /// screen decides (#1538). Measured at one keeper on
    /// 20.11.2026: held "you are typing" for half an hour after a key that
    /// left nothing in its line.
    #[test]
    fn a_draft_the_screen_shows_empty_holds_nothing() {
        // (what stands in the input line, keys said drafting, keys lately)
        let seen = super::drafting_seen;
        // The case of 20.11.: a key was taken for writing, the line is empty.
        assert!(!seen(Some(""), true, false));
        assert!(!seen(Some("  "), true, false));
        // Text stands there: still somebody's, still held.
        assert!(seen(Some("wie geht's weiter"), true, false));
        // A key a moment ago: the screen may not show it yet.
        assert!(seen(Some(""), true, true));
        // A line imkr cannot see (a shell, vim, a dialog): the keys decide.
        assert!(seen(None, true, false));
        // No keys, no draft — the screen never invents one.
        assert!(!seen(Some("text"), false, false));
        assert!(!seen(None, false, true));
    }

    /// A keeper is told once per stop of its bee, and a flicker between
    /// idle and working tells it nothing more (#1538).
    #[test]
    fn a_keeper_is_told_once_per_stop() {
        let told = |word, prompts, worked| super::KeeperTold {
            word,
            prompts,
            worked,
            working_from: None,
            turn_from: 0,
            seen_prompts: prompts,
        };
        let tells = super::tells_keeper;
        let short = Duration::from_secs(4);
        // Seen working first, now done for long enough: told.
        assert!(tells(&told(None, 1, short), "done", true, 1));
        // Not settled yet: a `Stop` that hands over mail looks like this.
        assert!(!tells(&told(None, 1, short), "done", false, 1));
        // Told done; it flickered to working for a moment and back.
        assert!(!tells(&told(Some("done"), 1, short), "done", true, 1));
        // A fresh bee, first seen idle, has news for nobody.
        assert!(!tells(
            &told(Some("done"), 0, Duration::ZERO),
            "done",
            true,
            0
        ));
        // It took a new prompt and is done again: a new stop.
        assert!(tells(&told(Some("done"), 1, short), "done", true, 2));
        // Without prompt counts: long work on end counts as a new turn.
        assert!(tells(
            &told(Some("done"), 0, super::WORK_COUNTS),
            "done",
            true,
            0
        ));
        // A different stop is news: done, then a question.
        assert!(tells(&told(Some("done"), 1, short), "blocked", true, 1));
        assert!(tells(&told(Some("blocked"), 1, short), "failed", true, 1));
        // Working itself is never told.
        assert_eq!(super::stop_word(AgentState::Working), None);
        assert_eq!(super::stop_word(AgentState::Idle), Some("done"));
    }

    /// Done and waiting go to the keeper's board, blocked, failed and what
    /// a bee writes itself into its conversation (#10254) — read from what
    /// `keeper_note` writes, through the folding `Request::Message` does.
    #[test]
    fn only_done_and_waiting_go_to_the_board() {
        let from = "claude@workstation:crm-move/0";
        let fold = |t: String| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let ping = |word, said: Option<&str>, wrote| {
            super::board_ping(&fold(super::keeper_note(
                "crm-move", from, word, said, wrote,
            )))
        };
        let bee = || "crm-move".to_owned();
        assert_eq!(
            ping("done", Some("FERTIG.\nCommit"), false),
            Some((bee(), "done"))
        );
        assert_eq!(ping("done", None, false), Some((bee(), "done")));
        assert_eq!(ping("done", Some("x"), true), Some((bee(), "wrote")));
        assert_eq!(
            ping("waiting", Some("1 shell"), false),
            Some((bee(), "waiting"))
        );
        assert_eq!(ping("blocked", Some("Darf ich pushen?"), false), None);
        assert_eq!(ping("failed", Some("rate limit"), false), None);
        // A bee that writes like one is still a bee writing: no header of
        // tell_keeper's, no board.
        assert_eq!(
            super::board_ping("[imkr message from x:y/0] [imkr] bee a (b) is done"),
            None
        );
        assert_eq!(super::board_ping("FERTIG, bee a is done"), None);
    }

    /// The one line a keeper gets: names and states, never what a bee
    /// said last (#10254, the keeper's own words: "nur Name + Zustand").
    #[test]
    fn the_digest_names_bees_and_states_only() {
        let ping = |bee: &str, word: &str| protocol::Ping {
            pane: 0,
            from: format!("claude@m:{bee}/0"),
            bee: bee.to_owned(),
            word: word.to_owned(),
            at: 1,
        };
        let (a, b) = (ping("crm-move", "done"), ping("fragen", "waiting"));
        let line = super::digest_line(&[&a, &b]);
        assert_eq!(
            line,
            "[imkr] bees that stopped and have not written to you: crm-move done, fragen waiting \
             (what they said: imkr mail)"
        );
        assert!(
            super::board_ping(&line).is_none(),
            "the digest itself is no ping"
        );
    }

    /// What the keeper reads (#1538): who, which stop, what it said last
    /// or why. A done the bee wrote about itself comes as one line.
    #[test]
    fn a_keeper_reads_who_stopped_and_why() {
        let note = super::keeper_note;
        let from = "claude@workstation:crm-move/0";
        assert_eq!(
            note(
                "crm-move",
                from,
                "done",
                Some("FERTIG. Commit c7a70785"),
                false
            ),
            "[imkr] bee crm-move (claude@workstation:crm-move/0) is done: FERTIG. Commit c7a70785"
        );
        // It wrote to its keeper this turn: no second copy of its words.
        assert_eq!(
            note(
                "crm-move",
                from,
                "done",
                Some("FERTIG. Commit c7a70785"),
                true
            ),
            "[imkr] bee crm-move (claude@workstation:crm-move/0) is done; it wrote to you this turn"
        );
        // Blocked and failed come whole, whatever it wrote.
        assert!(
            note("crm-move", from, "blocked", Some("Darf ich pushen?"), true)
                .ends_with("is blocked and asks: Darf ich pushen?")
        );
        assert!(
            note("crm-move", from, "failed", Some("rate limit"), true)
                .ends_with("failed: rate limit")
        );
        assert!(note("crm-move", from, "done", None, false).ends_with("is done"));
        // Stopped with a job still running: not done, whatever it wrote.
        assert!(
            note(
                "crm-move",
                from,
                "waiting",
                Some("1 shell, 1 monitor"),
                true
            )
            .ends_with("is not done yet, it waits for its background jobs: 1 shell, 1 monitor")
        );
    }

    /// A pane whose agent fetched its mail by hook stops counting as one
    /// once the shell is back in front: Codex sends no `SessionEnd`, and
    /// messages would wait for a hook that never comes (#1358).
    #[test]
    fn a_quit_agent_no_longer_fetches_its_mail() {
        let argv = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let fetches = super::fetches_mail;
        assert!(fetches(true, &argv("codex --yolo")));
        assert!(fetches(true, &argv("node /usr/bin/claude")));
        assert!(!fetches(true, &argv("-zsh")));
        assert!(!fetches(true, &argv("/bin/bash")));
        // Never fetched: typed to, whatever runs.
        assert!(!fetches(false, &argv("codex")));
    }

    /// A Codex whose hook fetches its mail is not held while it works: the
    /// `Stop` at the end of its turn takes the message (#1358). Measured at
    /// Codex 0.163 — before, four messages waited "(working)" at a Codex
    /// that was hardly ever idle.
    #[test]
    fn a_working_agent_that_fetches_its_mail_is_not_held() {
        let hold = super::mail_hold;
        let working = Some(AgentState::Working);
        // queues = fetches its mail: nothing holds it, the hook takes it.
        assert_eq!(hold(false, false, false, working, true), None);
        // Without hooks it still waits for idle, as before.
        assert_eq!(hold(false, false, false, working, false), Some("working"));
        // A draft or a question holds it either way.
        assert_eq!(
            hold(false, true, false, working, true),
            Some("you are typing")
        );
        assert!(hold(false, false, false, Some(AgentState::Blocked), true).is_some());
    }

    /// The point of `MAIL_OVERDUE` is that it sits above a *healthy* wait:
    /// a notice that fires while the message is still on its way teaches
    /// whoever reads it to ignore the next one. The two waits measured on
    /// 03.11.2026 on messages that arrived perfectly well are the floor,
    /// and five minutes — the figure first proposed for it — is under both.
    #[test]
    fn saying_a_message_is_overdue_waits_longer_than_a_healthy_turn() {
        // 6m33s and 6m05s, fetched by the agent's own hook at the end of a
        // long turn, both arrived.
        for healthy in [393, 365] {
            assert!(
                super::MAIL_OVERDUE.as_secs() > healthy,
                "a healthy wait of {healthy}s would be called overdue"
            );
        }
        assert!(super::MAIL_OVERDUE.as_secs() > 300);
        // And still far short of the half hour a bee sat on a decision that
        // had been given.
        assert!(super::MAIL_OVERDUE.as_secs() < 30 * 60);
    }

    /// A message is never typed into a shell (#1717).
    #[test]
    fn mail_waits_while_a_shell_is_in_front() {
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(super::shell_hold(&argv(&["-zsh"])).is_some());
        assert!(super::shell_hold(&argv(&["/bin/bash", "-l"])).is_some());
        assert_eq!(super::shell_hold(&argv(&["claude", "--resume", "x"])), None);
        assert_eq!(super::shell_hold(&[]), None);
    }

    /// The user writing in a pane holds a message back, whatever its agent
    /// does — an idle agent is exactly the one whose input line somebody
    /// is using (#9379).
    #[test]
    fn mail_waits_while_the_user_writes() {
        // (switching accounts, the user is writing, imkr's last message is
        // unsent, state, queues)
        let hold = super::mail_hold;
        // Nothing in the way: as before (#8800).
        assert_eq!(hold(false, false, false, None, false), None);
        assert_eq!(
            hold(false, false, false, Some(AgentState::Idle), false),
            None
        );
        assert_eq!(
            hold(false, false, false, Some(AgentState::Done), false),
            None
        );
        assert_eq!(
            hold(false, false, false, Some(AgentState::Failed), false),
            None
        );
        assert_eq!(
            hold(false, false, false, Some(AgentState::Blocked), false),
            Some("asking something")
        );
        assert_eq!(
            hold(false, false, false, Some(AgentState::Working), false),
            Some("working")
        );
        // Claude Code queues what is typed while it works.
        assert_eq!(
            hold(false, false, false, Some(AgentState::Working), true),
            None
        );
        // Somebody writing there: nothing goes in, whatever the state.
        for state in [
            None,
            Some(AgentState::Idle),
            Some(AgentState::Done),
            Some(AgentState::Working),
            Some(AgentState::Blocked),
        ] {
            assert_eq!(
                hold(false, true, false, state, true),
                Some("you are typing")
            );
        }
    }

    /// What the bee event-shop ran into (#9379): a message was typed into an
    /// agent and stood unsent in its input line, the next one was typed on
    /// top of it, and the Enter sent both as one prompt — with the older
    /// message's header in front, so the agent read the same message again
    /// and the new one was buried. Nothing goes in while something imkr
    /// typed there is still standing, whatever the agent's state.
    #[test]
    fn nothing_is_typed_on_top_of_a_message_the_agent_has_not_taken() {
        let hold = super::mail_hold;
        let unsent = Some("what was typed in before is still in its input line");
        for state in [
            None,
            Some(AgentState::Idle),
            Some(AgentState::Done),
            Some(AgentState::Failed),
            Some(AgentState::Working),
            Some(AgentState::Blocked),
        ] {
            // Even the states that otherwise take a message at once, and
            // even for an agent that queues what is typed while it works.
            assert_eq!(hold(false, false, true, state, true), unsent, "{state:?}");
            assert_eq!(hold(false, false, true, state, false), unsent, "{state:?}");
        }
        // The user's own line still comes first: it is theirs, not imkr's.
        assert_eq!(
            hold(false, true, true, Some(AgentState::Idle), true),
            Some("you are typing")
        );
        // Once the agent has taken it, the next message goes in as before.
        assert_eq!(
            hold(false, false, false, Some(AgentState::Idle), true),
            None
        );
    }

    /// The orchestration view is about messages between addresses: not
    /// about what became of one, and not about what a person sent from a
    /// plain terminal, which cannot be answered (#9379).
    #[test]
    fn the_orchestration_view_only_counts_exchanges() {
        use crate::protocol::{MailNote, MailWhat};
        let note = |peer: &str, what: MailWhat| MailNote {
            at: 1,
            seq: 1,
            pane: 0,
            peer: peer.to_owned(),
            sent: false,
            text: "hi".into(),
            what,
            about: None,
            why: None,
        };
        assert!(super::exchanged(&note("laptop:imker/0", MailWhat::Message)));
        assert!(!super::exchanged(&note("alice", MailWhat::Message)));
        assert!(!super::exchanged(&note("", MailWhat::Message)));
        assert!(!super::exchanged(&note("laptop:imker/0", MailWhat::Held)));
        assert!(!super::exchanged(&note("laptop:imker/0", MailWhat::Typed)));
        assert!(!super::exchanged(&note("laptop:imker/0", MailWhat::Taken)));
    }

    /// A keeper or bee started in an account notes it on its pane (#9291).
    #[test]
    fn a_placeholder_names_its_account() {
        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let of = |w: &[&str]| super::placeholder_account(&words(w), "codex");
        assert_eq!(
            of(&["<claude@work>"]),
            Some(("claude".into(), "work".into()))
        );
        // `<agent>` is the default agent.
        assert_eq!(of(&["<agent@b>", "x"]), Some(("codex".into(), "b".into())));
        assert_eq!(of(&["<claude>"]), None);
        assert_eq!(of(&["claude@work"]), None);
        assert_eq!(of(&[]), None);
    }

    /// Sessions started for another sit under it, in the order they came,
    /// also when the orchestrator runs on another machine (#9087, #9621).
    #[test]
    fn worker_sessions_come_under_their_orchestrator() {
        // (machine, name, who it works for)
        let of = |m: Option<&str>, n: &str, by: Option<(Option<&str>, &str)>| {
            (
                m.map(str::to_owned),
                n.to_owned(),
                by.map(|(m, n)| (m.map(str::to_owned), n.to_owned())),
            )
        };
        let items = vec![
            of(None, "imker", None),
            of(None, "beta", Some((None, "imker"))),
            of(Some("laptop"), "work", None),
            of(None, "alpha", Some((None, "imker"))),
            // Its orchestrator is on another machine: under it all the same.
            of(None, "far", Some((Some("laptop"), "work"))),
            of(None, "deep", Some((None, "alpha"))),
            // A worker of that worker, back on laptop.
            of(Some("laptop"), "farther", Some((None, "far"))),
            // Its orchestrator is not in the list: a root of its own.
            of(Some("laptop"), "lonely", Some((Some("gone"), "x"))),
        ];
        let ordered = super::tree_order(
            items,
            |(m, n, _)| (m.clone(), n.clone()),
            |(_, _, by)| by.clone(),
        );
        let seen: Vec<(&str, usize)> = ordered
            .iter()
            .map(|((_, name, _), depth)| (name.as_str(), *depth))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("imker", 0),
                ("beta", 1),
                ("alpha", 1),
                ("deep", 2),
                // Roots keep the order they came in, machine by machine.
                ("work", 0),
                ("far", 1),
                ("farther", 2),
                ("lonely", 0),
            ]
        );
        // Each is listed in the group of its root, so that every machine's
        // group stays in one piece: `far` in laptop's, `farther` as well.
        let groups = super::root_hosts(&ordered, |(m, _, _)| m.clone());
        let laptop = Some(String::from("laptop"));
        assert_eq!(
            groups,
            vec![
                None,
                None,
                None,
                None,
                laptop.clone(),
                laptop.clone(),
                laptop.clone(),
                laptop
            ]
        );
    }

    /// Which session a `by` address means depends on who wrote it: an
    /// address without a machine is the writer's, one naming this machine
    /// is a session here (#9621).
    #[test]
    fn by_addresses_are_read_as_their_writer_meant_them() {
        let ours = |m: &str| m == "laptop";
        let place = |host: Option<&str>, name: &str| {
            Some(super::Place {
                host: host.map(str::to_owned),
                name: name.to_owned(),
                ..Default::default()
            })
        };
        let from = |by: &str, host: Option<&str>| super::by_place_from(by, host, ours);
        // A bee on workstation, started by the keeper here.
        assert_eq!(
            from("laptop:imker/0", Some("workstation")),
            place(None, "imker")
        );
        // Written there without a machine: one of workstation's sessions.
        assert_eq!(
            from("imker/0", Some("workstation")),
            place(Some("workstation"), "imker")
        );
        assert_eq!(
            from("workstation:imker/0", Some("workstation")),
            place(Some("workstation"), "imker")
        );
        // A session here working for one on another machine.
        assert_eq!(
            from("workstation:keeper/0", None),
            place(Some("workstation"), "keeper")
        );
        assert_eq!(from("laptop:imker/0", None), place(None, "imker"));
        // A third machine, as the lists know it.
        assert_eq!(
            from("third:keeper/0", Some("workstation")),
            place(Some("third"), "keeper")
        );
        // No session in it: nothing to sit under.
        assert_eq!(from("claude", None), None);
    }

    /// Two sessions that started each other must not take the list with
    /// them: each still shows, once.
    #[test]
    fn sessions_that_point_at_each_other_still_show() {
        let items = vec![
            (String::from("a"), Some(String::from("b"))),
            (String::from("b"), Some(String::from("a"))),
            (String::from("c"), None),
        ];
        let ordered = super::tree_order(
            items,
            |(name, _)| (None, name.clone()),
            |(_, by)| by.clone().map(|by| (None, by)),
        );
        let mut names: Vec<String> = ordered.iter().map(|((n, _), _)| n.clone()).collect();
        names.sort();
        assert_eq!(names, vec!["a", "b", "c"]);
        assert!(ordered.iter().all(|(_, depth)| *depth == 0));
    }

    #[test]
    fn words_move_like_vim_big_words() {
        let rows: Vec<String> = ["cargo test --release", "", "  src/app.rs:42 failed"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        // w: the next word, over the blank row.
        assert_eq!(word_motion(&rows, (0, 0), Word::Next), Some((0, 6)));
        assert_eq!(word_motion(&rows, (0, 11), Word::Next), Some((2, 2)));
        // e: the end of this word, then of the next; a path is one word.
        assert_eq!(word_motion(&rows, (0, 0), Word::End), Some((0, 4)));
        assert_eq!(word_motion(&rows, (2, 2), Word::End), Some((2, 14)));
        // b: back to the start of the word before.
        assert_eq!(word_motion(&rows, (2, 2), Word::Back), Some((0, 11)));
        assert_eq!(word_motion(&rows, (0, 8), Word::Back), Some((0, 6)));
        assert_eq!(word_motion(&rows, (0, 0), Word::Back), None);
    }

    #[test]
    fn only_sessions_not_running_are_old() {
        // Running, its agents quiet for days: stays (#7921).
        assert!(!is_old_session(false, false, false));
        // Not running: hidden until `o`.
        assert!(is_old_session(false, false, true));
        // The session you are in, and a machine without one yet, never.
        assert!(!is_old_session(true, false, true));
        assert!(!is_old_session(false, true, true));
    }

    #[test]
    fn sessions_stopped_by_a_shutdown_come_back() {
        let session = |name: &str, dormant: Option<&str>| protocol::SessionInfo {
            name: name.into(),
            dormant: dormant.map(str::to_owned),
            ..Default::default()
        };
        let local = [
            session("api", None),
            // Went down first when the machine shut down.
            session("deckbox", Some("stopped")),
            // Ended on purpose: closed, in the hive `last`.
            session("old", Some("closed")),
            // Stopped long ago, not running before either.
            session("verwaltung", Some("stopped")),
        ];
        let before = ["deckbox".to_owned(), "imkr".to_owned(), "old".to_owned()];
        assert_eq!(
            to_bring_back("imkr", &local, &before),
            ["api", "deckbox", "imkr"]
        );
        // Once it was ended on purpose, its state is gone.
        assert_eq!(to_bring_back("imkr", &local[..1], &before), ["api", "imkr"]);
    }

    #[test]
    fn pane_buttons_sit_right_in_the_top_border() {
        let buttons = pane_buttons(Rect::new(10, 5, 40, 10), false);
        let labels: Vec<&str> = buttons.iter().map(|b| b.label.trim()).collect();
        assert_eq!(labels, ["┃", "━", "⤢", "×"]);
        let close = buttons.last().unwrap();
        // One cell of border before the corner.
        assert_eq!((close.area.right(), close.area.y), (48, 5));
        assert_eq!(close.command, Command::ClosePane);
        assert_eq!(pane_buttons(Rect::new(0, 0, 40, 10), true).len(), 1);
        assert!(pane_buttons(Rect::new(0, 0, 20, 10), false).is_empty());
    }
    use super::*;

    /// A bee's long report reaches its keeper as its beginning and the file
    /// with the whole of it, never cut off without saying where the rest is
    /// (#658).
    #[test]
    fn a_long_report_becomes_its_beginning_and_its_file() {
        let text = format!("Suite grün. {}Ende des Berichts", "Befund ".repeat(80));
        let line = report_line(&text, std::path::Path::new("/k/berichte/1-b.md"));
        assert!(line.starts_with("Suite grün."));
        assert!(line.contains("/k/berichte/1-b.md"));
        assert!(line.contains(&format!("{} characters", text.chars().count())));
        assert!(!line.contains("Ende des Berichts"));
        assert!(line.chars().count() < REPORT_IN_FULL);
    }

    #[test]
    fn every_machine_of_the_users_is_a_place_to_start_a_session() {
        let session = |name: &str, dormant: bool| protocol::SessionInfo {
            name: name.to_owned(),
            panes: 1,
            dormant: dormant.then(|| "closed".to_owned()),
            ..Default::default()
        };
        let stand_in = protocol::SessionInfo {
            name: protocol::DEFAULT_SESSION.to_owned(),
            ..Default::default()
        };
        let known = vec![
            // Runs a session: it has its own entries.
            ("workstation".to_owned(), Ok(vec![session("api", false)])),
            // Only closed sessions: it vanished from Ctrl+B S.
            (
                "desktop".to_owned(),
                Ok(vec![session("update", true), session("pixelart", true)]),
            ),
            ("bare".to_owned(), Ok(vec![stand_in])),
            (
                "pi-box".to_owned(),
                Err("pi-box: ssh: connect timed out".to_owned()),
            ),
        ];
        let unreached = [
            "fresh".to_owned(),
            "desktop".to_owned(),
            "laptop".to_owned(),
        ];
        assert_eq!(
            empty_hosts(&known, &unreached, Some("laptop")),
            [
                ("desktop".into(), "nothing runs there yet".into()),
                ("bare".into(), "nothing runs there yet".into()),
                ("pi-box".into(), "not reachable: offline".into()),
                ("fresh".into(), "in the register, not reached yet".into()),
            ]
            .map(|(a, b): (String, String)| (a, b))
        );
    }

    #[test]
    fn hosted_windows_come_back_after_a_restart() {
        let argv: Vec<String> = ["/home/u/.cargo/bin/imkr", "hosted", "box", "3", "dev"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            hosted_command(&argv).as_deref(),
            Some("exec /home/u/.cargo/bin/imkr hosted box 3 dev")
        );
        let shell: Vec<String> = ["zsh"].map(String::from).to_vec();
        assert_eq!(hosted_command(&shell), None);
    }

    #[test]
    fn edge_bars_stay_at_the_edge_around_the_margin() {
        let screen = Rect::new(0, 0, 80, 24);
        let spacing = Spacing {
            outer_x: 2,
            outer_y: 1,
            ..Spacing::default()
        };
        let layout = screen_layout(screen, &Bars::default(), &spacing);
        assert_eq!(layout.bottom, Some(Rect::new(0, 23, 80, 1)));
        assert_eq!(layout.body, Rect::new(2, 1, 76, 21));
    }

    /// A switch of account restarts the agent, and a restart empties its
    /// input line — the line lives nowhere else. On 03.11.2026 that threw
    /// away a decision typed in five seconds earlier (#1305). So the
    /// automatic way waits for it; a switch asked for by hand is refused
    /// in `switch_account`, so the person can decide.
    #[test]
    fn only_a_resting_agent_moves_ahead_of_its_limit() {
        assert!(switches_ahead(Some(AgentState::Idle)));
        assert!(switches_ahead(Some(AgentState::Done)));
        // At work it would lose its turn, asking it would lose the
        // question; a failed one is the limit's own case.
        for state in [AgentState::Working, AgentState::Blocked, AgentState::Failed] {
            assert!(!switches_ahead(Some(state)), "{state:?}");
        }
        assert!(!switches_ahead(None));
    }

    #[test]
    fn a_switch_waits_for_an_unsent_line_but_not_for_ever() {
        use std::time::Duration;
        // Nothing unsent: nothing to weigh.
        assert_eq!(switch_waits_for(None, Duration::ZERO), Wait::No);
        assert_eq!(
            switch_waits_for(None, UNSENT_WAIT + Duration::from_secs(1)),
            Wait::No
        );
        // Both kinds are the same good: a message imkr typed in, and a
        // line a human began. A half-written line is no less the user's
        // than a message is.
        for what in [Unsent::Message, Unsent::Line] {
            assert_eq!(
                switch_waits_for(Some(what), Duration::ZERO),
                Wait::Yes(what)
            );
            assert_eq!(
                switch_waits_for(Some(what), UNSENT_WAIT - Duration::from_secs(1)),
                Wait::Yes(what)
            );
            // But not for ever: an agent at its limit never takes it, and
            // a standstill nobody sees is no better than the loss.
            assert_eq!(
                switch_waits_for(Some(what), UNSENT_WAIT),
                Wait::GiveUp(what)
            );
            assert_eq!(
                switch_waits_for(Some(what), UNSENT_WAIT + Duration::from_secs(60)),
                Wait::GiveUp(what)
            );
        }
        // The two reasons must read differently — the message names which
        // of the two it is, and the user acts differently on each.
        assert_ne!(Unsent::Message.what(), Unsent::Line.what());
        // And neither may carry a gap from a broken line continuation:
        // that happened twice in this change and is invisible in code.
        for what in [Unsent::Message, Unsent::Line] {
            assert!(
                !what.what().contains("  "),
                "double space in {:?}: {:?}",
                what,
                what.what()
            );
        }
    }

    #[test]
    fn search_matches_every_word_in_title_or_hint() {
        let item = menu::MenuItem {
            key: '1',
            title: "brain".into(),
            hint: "⇄ workstation".into(),
            danger: false,
            apart: false,
            color: None,
            group: None,
            marks: Vec::new(),
        };
        assert!(list_matches(&item, ""));
        assert!(list_matches(&item, "BRA"));
        assert!(list_matches(&item, "work brain"));
        assert!(!list_matches(&item, "brain laptop"));
    }

    #[test]
    fn agents_elsewhere_alert_on_waiting_and_finishing_only() {
        let was = |s: &str| Some(s.to_owned());
        assert_eq!(
            remote_change(was("working").as_ref(), "blocked"),
            Some("needs you")
        );
        assert_eq!(
            remote_change(was("idle").as_ref(), "blocked"),
            Some("needs you")
        );
        assert_eq!(
            remote_change(was("working").as_ref(), "idle"),
            Some("is done")
        );
        assert_eq!(
            remote_change(was("blocked").as_ref(), "done"),
            Some("is done")
        );
        // Still waiting, just busy, or seen for the first time: quiet.
        assert_eq!(remote_change(was("blocked").as_ref(), "blocked"), None);
        assert_eq!(
            remote_change(was("working").as_ref(), "failed"),
            Some("stopped with an error")
        );
        assert_eq!(remote_change(was("failed").as_ref(), "failed"), None);
        assert_eq!(remote_change(was("idle").as_ref(), "working"), None);
        assert_eq!(remote_change(None, "blocked"), None);
    }

    #[test]
    fn outside_fills_only_what_the_shared_screen_leaves() {
        let text =
            String::from_utf8(outside(Rect::new(0, 0, 5, 3), Rect::new(0, 0, 3, 2))).unwrap();
        // Two dots right of the first two rows, a full row below.
        assert!(text.contains("\x1b[1;4H··"));
        assert!(text.contains("\x1b[2;4H··"));
        assert!(text.contains("\x1b[3;1H·····"));
        // A client exactly the shared size gets nothing but the reset.
        assert_eq!(
            outside(Rect::new(0, 0, 3, 2), Rect::new(0, 0, 3, 2)),
            b"\x1b[0;2m\x1b[0m"
        );
    }

    #[test]
    fn inset_bars_move_in_with_the_margin_a_gap_from_the_panes() {
        let screen = Rect::new(0, 0, 80, 24);
        let spacing = Spacing {
            outer_x: 2,
            outer_y: 1,
            gap_y: 1,
            bottom_bar: BarEdge::Inset,
            ..Spacing::default()
        };
        let layout = screen_layout(screen, &Bars::default(), &spacing);
        assert_eq!(layout.bottom, Some(Rect::new(2, 22, 76, 1)));
        assert_eq!(layout.body, Rect::new(2, 1, 76, 20));
    }

    #[test]
    fn sidebar_keeps_the_gap_from_the_panes() {
        let body = Rect::new(0, 0, 100, 20);
        let config = config::Sidebar::default();
        let (panes, side) = split_sidebar(body, &config, false, 2);
        let side = side.unwrap();
        assert_eq!(panes.right() + 2, side.x);
        assert_eq!(side.right(), body.right());
    }

    #[test]
    fn the_bar_shows_what_plugins_say_and_drops_what_does_not_fit() {
        use crate::plugin::Plugin;
        let plugin = |name: &str, bar: bool| Plugin {
            name: name.to_owned(),
            from: None,
            title: None,
            command: "true".into(),
            key: None,
            status: Some("echo".into()),
            interval: 30,
            bar,
            mode: crate::plugin::Mode::Popup,
            enabled: true,
            actions: Vec::new(),
            hooks: Vec::new(),
        };
        let plugins = vec![
            Plugin {
                title: Some("AI Brain".into()),
                ..plugin("brain", true)
            },
            plugin("quiet", false),
            plugin("deploy", true),
        ];
        let statuses: HashMap<String, Vec<String>> = [
            ("brain", vec!["● connected", "more"]),
            ("quiet", vec!["not in the bar"]),
            ("deploy", vec!["✗ failed"]),
        ]
        .into_iter()
        .map(|(name, lines)| {
            (
                name.to_owned(),
                lines.into_iter().map(str::to_owned).collect(),
            )
        })
        .collect();

        // Room for both: the title (falling back to the name) and the
        // first line of each, a plugin without `bar = true` stays out.
        let spans = bar_plugin_spans(&plugins, &statuses, 60);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "AI Brain ● connected · deploy ✗ failed");
        let t = theme::current();
        assert_eq!(spans[0].style.fg, Some(t.muted));
        assert_eq!(spans[1].style.fg, Some(t.success));
        assert_eq!(spans[4].style.fg, Some(t.danger));

        // Tight: the last status is shortened, its title stays whole.
        let spans = bar_plugin_spans(&plugins, &statuses, 36);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "AI Brain ● connected · deploy ✗ fai…");
        assert_eq!(text.chars().count(), 36);

        // No room worth the name: left out, never wrapped into a second line.
        let spans = bar_plugin_spans(&plugins, &statuses, 35);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "AI Brain ● connected");
        assert!(bar_plugin_spans(&plugins, &statuses, 14).is_empty());
        assert!(bar_plugin_spans(&plugins, &HashMap::new(), 60).is_empty());
    }

    #[test]
    fn a_status_line_is_cut_at_its_end() {
        assert_eq!(clip("● up", 8), "● up");
        assert_eq!(clip("● all good", 6), "● all…");
        assert_eq!(clip("● all good", 1), "");
    }

    #[test]
    fn bars_take_lines_on_their_side() {
        let screen = Rect::new(0, 0, 80, 24);
        let layout = screen_layout(screen, &Bars::default(), &Spacing::default());
        assert_eq!(layout.top, None);
        assert_eq!(layout.body, Rect::new(0, 0, 80, 23));
        assert_eq!(layout.bottom, Some(Rect::new(0, 23, 80, 1)));

        let split = Bars {
            control: Placement::Bottom,
            tabs: Placement::Top,
            path: Placement::Off,
            ..Bars::default()
        };
        let layout = screen_layout(screen, &split, &Spacing::default());
        assert_eq!(layout.top, Some(Rect::new(0, 0, 80, 1)));
        assert_eq!(layout.body, Rect::new(0, 1, 80, 22));
        assert_eq!(layout.bottom, Some(Rect::new(0, 23, 80, 1)));
    }

    #[test]
    fn sidebar_takes_its_side_when_there_is_room() {
        let body = Rect::new(0, 1, 120, 30);
        let mut config = config::Sidebar::default();
        let (panes, side) = split_sidebar(body, &config, false, 0);
        assert_eq!(panes, Rect::new(0, 1, 90, 30));
        assert_eq!(side, Some(Rect::new(90, 1, 30, 30)));

        config.side = Side::Left;
        let (panes, side) = split_sidebar(body, &config, false, 0);
        assert_eq!(panes, Rect::new(30, 1, 90, 30));
        assert_eq!(side, Some(Rect::new(0, 1, 30, 30)));

        assert_eq!(
            split_sidebar(Rect::new(0, 0, 50, 20), &config, false, 0).1,
            None
        );
        config.enabled = false;
        assert_eq!(split_sidebar(body, &config, false, 0), (body, None));
        assert!(split_sidebar(body, &config, true, 0).1.is_some());
    }

    #[test]
    fn double_click_finds_the_word() {
        let line = "cargo test --lib (src/app.rs) done";
        assert_eq!(word_bounds(line, 2), Some((0, 4)));
        assert_eq!(word_bounds(line, 12), Some((11, 15)));
        assert_eq!(word_bounds(line, 20), Some((18, 27)));
        assert_eq!(word_bounds(line, 5), None);
    }

    #[test]
    fn search_finds_matches_both_ways_and_wraps() {
        let rows: Vec<String> = ["error one", "ok", "Error two", "ok"]
            .map(String::from)
            .to_vec();
        assert_eq!(find_in_rows(&rows, (0, 0), "error", true), Some((2, 0)));
        assert_eq!(find_in_rows(&rows, (2, 0), "error", true), Some((0, 0)));
        assert_eq!(find_in_rows(&rows, (3, 0), "error", false), Some((2, 0)));
        assert_eq!(find_in_rows(&rows, (3, 0), "Error", false), Some((2, 0)));
        assert_eq!(find_in_rows(&rows, (2, 0), "Error", true), Some((2, 0)));
        assert_eq!(find_in_rows(&rows, (0, 0), "missing", true), None);
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(
            shorten("~/Development/beehive", 40),
            "~/Development/beehive"
        );
        assert_eq!(shorten("~/Development/beehive", 8), "…beehive");
        assert_eq!(shorten("~/x", 1), "");
    }
}
