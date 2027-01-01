//! The server's state and event loop. Pty output, client input and client
//! connections all come in over one channel, and after each batch of events
//! the screen is rendered for the attached client.

mod accounts;
mod agents;
mod approvals;
mod clients;
mod commands;
mod conversation;
mod copy_mode;
mod crew;
mod draw;
mod feed;
mod image_feed;
mod images;
mod inflow;
mod input;
mod lifecycle;
mod mail;
pub(crate) use mail::sender_place;
mod mail_kept;
mod marks;
mod menus;
mod notices;
mod outbox;
mod overlays;
mod pace;
mod panes;
mod picker;
mod places;
mod pointer;
mod popups;
mod prompts;
mod request;
mod sessions;
mod sidebar_view;
mod starts;
mod wabe;
mod windows;

pub use approvals::WAITS as LEAVE_WAITS;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, Write};
use std::os::fd::{OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};
use ratatui::widgets::Block;
use ratatui::{Terminal, TerminalOptions, Viewport};

use crate::agent::AgentState;
use crate::bindings::{Command, Menu};
use crate::config::{BarEdge, Bars, Config, Placement, Spacing};
use crate::feed::HostSessions;
use crate::filetree::FileTree;
use crate::layout::PaneId;
use crate::menu;
use crate::pane::Pane;
use crate::persist::{self, Saved};
use crate::protocol::{self, Caps, ClientMsg, RenameTarget, ServerMsg};
use crate::sidebar;
use crate::theme;
use crate::upgrade;
use crate::workspace::Workspace;

use self::image_feed::ImageFeed;
use self::outbox::Outbox;
use self::pace::Pace;

/// Seconds since 1970.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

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
    /// A client that was behind took what it was sent: what it missed can
    /// be drawn, see `outbox`.
    ClientReady,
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
/// (`SessionInfo::by`).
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

/// `n` as a `u16` cell count or position, `u16::MAX` past it: text
/// lengths and screen positions, which a terminal never makes that large.
fn sat_u16(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

/// The digit `n` as a key, a blank for anything that is not one digit.
fn digit_char(n: usize) -> char {
    u32::try_from(n)
        .ok()
        .and_then(|d| char::from_digit(d, 10))
        .unwrap_or(' ')
}

/// The key of entry `i` in a list: 1 to 9, then none.
fn list_key_char(i: usize) -> char {
    if i < 9 { digit_char(i + 1) } else { ' ' }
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
    /// An agent with the keeper skill, as `imkr keeper` starts it.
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
    /// Moving the sidebar's edge towards the panes: its width.
    Sidebar,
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

/// How long a phone holds a pane at its size without asking again
/// (`Request::Fit`). It asks with every read, every 2 s while it shows the
/// pane; reads through ssh to another machine take longer.
pub(crate) const FIT_LEASE: Duration = Duration::from_secs(12);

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
    /// (stopped, closed or archived), in `App::reuse`: Enter, `n`
    /// or `y` start it anew (here the old one goes into the archive),
    /// `r` brings the old one back, any other key cancels.
    ReuseName,
    /// Let the agent in `App::screen_ask` see or drive this machine's
    /// screen for half an hour. Any key but `y` refuses it, which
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
    /// The other sessions on this machine. Shared, not copied: the
    /// sidebar reads it for every frame.
    local: Arc<Vec<protocol::SessionInfo>>,
    /// Every known host with its sessions, or why they could not be
    /// listed. Shared like `local`.
    hosts: Arc<HostSessions>,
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
    /// The devices that have `imkr remote` of this machine open.
    remote_devices: Vec<crate::remote::Seen>,
    /// This session's open questions to the user (`imkr question`), its
    /// `?N` in the sidebar.
    own_questions: usize,
    /// Whether the thread has filled this in once. Before it has, an
    /// empty `local` means "not asked yet" and not "nothing runs" —
    /// which is the difference between a session whose orchestrator is
    /// gone and one nobody has looked for yet.
    polled: bool,
}

/// Orders sessions so that each one that was started for another follows
/// it right away, and says how deep each one sits.
///
/// Across machines as well: a worker on another machine than its
/// orchestrator moves out of its own machine's group and under it. The
/// lists group by machine and a group has to stay in one piece
/// (`MenuItem::group`), so the callers file every session under the
/// machine of its root (`root_hosts`) and name its own machine in the
/// line. One whose orchestrator is not in the list stays a root and says
/// `by …` instead.
///
/// A keeper's session (`keeper`) is always a root, also one another keeper
/// started: it heads its own bees, and its `by` still says who started it.
fn tree_order<T>(
    items: Vec<T>,
    key: impl Fn(&T) -> (Option<String>, String),
    boss: impl Fn(&T) -> Option<(Option<String>, String)>,
    keeper: impl Fn(&T) -> bool,
) -> Vec<(T, usize)> {
    let keys: Vec<(Option<String>, String)> = items.iter().map(&key).collect();
    let parent: Vec<Option<usize>> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            if keeper(item) {
                return None;
            }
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
/// group it is listed in. A worker from another machine belongs to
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

/// What a session's `by` address points at, as far as this machine can
/// see. A machine that does not answer says nothing about its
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
    /// there can be several of one name.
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
    /// The popup that was shown when this one was opened over it: shown
    /// again when this one's program ends, as the question list is when
    /// the dialog of one of its questions closes.
    over: Option<String>,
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

/// A row of the orchestration view: where the agent is, what its screen
/// and the latest messages say, and the line itself.
struct CrewRow {
    at: Option<AgentAt>,
    preview: String,
    item: menu::MenuItem,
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

/// What the keeper of a session was last told about one of its panes
/// (`App::tell_keeper`), and what has happened since.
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
    /// While it waits for a background job of its own: since when its
    /// screen stands as it is.
    waiting: Option<Waiting>,
}

/// A bee waiting for a background job of its own, watched for a job that
/// hangs (`App::tell_keeper`).
struct Waiting {
    /// What its screen showed, hashed.
    print: u64,
    /// Since when it shows that.
    since: Instant,
    /// Its keeper has been told of this stretch.
    told: bool,
}

/// A pane Enter was typed into, until the program has taken it.
struct Entered {
    pane: PaneId,
    /// When Enter last went in.
    at: Instant,
    /// When the message was typed in, which the retries do not move: the
    /// clock for `MAIL_OVERDUE`.
    since: Instant,
    /// The same in seconds since 1970, for the server after this one.
    typed_at: u64,
    /// The message this was, so that proof and overdue can be noted against
    /// it. 0 for what `type_into` typed, which is nobody's message.
    seq: u64,
    /// Who sent it, so that they are the ones told it did not arrive.
    /// Empty for what `type_into` typed.
    from: String,
    /// Whether it has already been said that this one is overdue, so it is
    /// said once.
    told: bool,
    /// What was typed before it, to find again on the screen.
    text: String,
    /// How often Enter went again.
    tries: u8,
    /// The pane's `prompts` when Enter went in: the agent has taken the
    /// input line once its own count is higher.
    prompts: u64,
    /// Whether the agent has said since that it began a turn. Only for
    /// agents that do not count prompts (no hooks), see `enter_again`.
    began: bool,
    /// Whether the agent is known to say which prompts it takes, from the
    /// server before an update. `Pane::says_prompts` starts afresh there,
    /// and an agent still at the turn before would pass for one that took
    /// this.
    speaks: bool,
}

/// Whether what stands in a pane's input line is imkr's own:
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

/// Types `text` into `p`, then Enter if `enter`: what `type_into` does to
/// the pane itself.
fn type_keys(p: &mut Pane, text: &str, enter: bool) -> Result<(), String> {
    // Whose the line is once this is in: still imkr's when it
    // was seen empty — and nobody began a line by hand that the screen may
    // not show yet — or was imkr's already.
    let program = p.program();
    let standing = input_standing(p.input_line(), program.as_deref(), &p.screen());
    let whole = format!("{}{text}", standing.as_deref().unwrap_or_default());
    let ours = match standing {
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
    // despite our Enter 20 ms later (seen in a real TUI test).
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
        p.submit(&whole).map_err(|e| e.to_string())?;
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

/// What stands unsent in a pane's input line, for `send_into`:
/// what the pane reads off itself (`own`, Claude Code and shells with
/// OSC 133 `B`), else for Codex what `codex_composer` finds — the reader
/// `deliver_mail` already uses, not a second one. Its `None` (an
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

/// How many rows the status block under Codex's composer may have and
/// still count as one (`codex_composer`): four measured with Codex 0.170
/// at 21x48. More is an unfamiliar layout — imkr then sees no composer.
const CODEX_STATUS_ROWS: usize = 4;

/// Codex redraws the submitted prompt in its conversation, often inside
/// `ENTER_LINES`. Only the composer at the cursor can hold unsent input.
/// Return None for an unfamiliar layout (including approval dialogs): it
/// must keep the conservative hold, and must never cause an extra Enter.
fn codex_composer(screen: &crate::term::Parser) -> Option<String> {
    let (_, cols) = screen.size();
    let mut rows: Vec<_> = screen
        .live_rows()
        .map(|(row, _)| row.trim_end().to_owned())
        .collect();
    // In a fresh Codex the pane is not full: nothing stands below its
    // status block yet.
    let written = rows.iter().rposition(|r| !r.trim().is_empty())?;
    rows.truncate(written + 1);
    let (cursor, column) = screen.cursor_position();
    let cursor = usize::from(cursor);
    let start = rows.iter().rposition(|r| r == "›" || r.starts_with("› "))?;
    // Tooltips are optional. Real Codex 0.166 screens at both 21x48 and
    // 85x230 have only a blank row and the model status below the composer.
    // Keep recognizing the hint layout, but do not require it.
    let footer = rows[start + 1..]
        .iter()
        .rposition(|r| r.contains("? for shortcuts"))
        .map(|row| row + start + 1);
    // The status block under the composer: every row of it indented and
    // written, a blank row above it. One row in Codex 0.166; in 0.170 a
    // narrow pane wraps model, folder and session title over several
    // rows and adds "← for agents · ⚠ 1 warning" (measured at 21x48 after
    // the first turn) — with one row only, imkr saw no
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
                    .live_cell(sat_u16(row), col)
                    .is_none_or(|cell| cell.contents().trim().is_empty() || cell.dim())
            })
        });
    Some(if placeholder {
        String::new()
    } else {
        rows[start..end].join("\n")
    })
}

/// What an Enter sends off from Codex's composer. Also in a Codex that still
/// starts: it takes input before it draws its status block, and its composer
/// is the last thing on the screen then (measured at 0.175). That is enough here,
/// where the text has to be the prompt Codex names, not for typing into it.
pub(crate) fn codex_sends(screen: &crate::term::Parser) -> Option<String> {
    codex_composer(screen).or_else(|| {
        let (_, cols) = screen.size();
        let rows: Vec<_> = screen.rows(0, cols).collect();
        let end = rows.iter().rposition(|row| !row.trim().is_empty())? + 1;
        let start = rows[..end].iter().rposition(|row| row.starts_with("› "))?;
        let whole = rows[start + 1..end].iter().all(|row| row.starts_with("  "));
        let cursor = usize::from(screen.cursor_position().0);
        (whole && (start..end).contains(&cursor)).then(|| rows[start..end].join("\n"))
    })
}

/// How many lines of a waiting agent's screen the inbox shows.
const INBOX_LINES: usize = 12;

/// Where images are placed, by (image, placement): column, row, columns
/// and rows.
type Placements = BTreeMap<(u32, u32), (u16, u16, u16, u16)>;

/// An attached client. Rendering goes through a ratatui terminal whose
/// output is sent to the client instead of being written to a tty.
struct Client {
    id: ClientId,
    /// The connection, for handing it over. Written to only through
    /// `outbox`.
    stream: UnixStream,
    outbox: Outbox,
    /// Drawn at the shared screen size, `App::screen`, which is never larger
    /// than `size`.
    terminal: Terminal<CrosstermBackend<FrameSink>>,
    /// The size of the client's own terminal.
    size: Rect,
    /// What the client's terminal can do.
    caps: Caps,
    /// The title last sent to the client's terminal window.
    window_title: String,
    /// Whether its terminal shows this screen only. If not, its next frame
    /// clears it first: set by a new size of the screen, for however many.
    cleared: bool,
    /// The images its terminal has and still needs.
    images: ImageFeed,
    /// How much of them may be on the way to it.
    pace: Pace,
    /// The window this client shows, with `own_window_per_client`.
    workspace: u8,
    /// The sidebar's open tab on this client, with its sections behind
    /// tabs: each terminal keeps its own.
    sidebar_tab: sidebar::Tab,
    /// When the user last typed, clicked or pasted here. A resize or focus
    /// change says nothing: every client sends a resize when it attaches,
    /// so a terminal reconnecting on an idle machine looked like the user.
    typed_at: Option<Instant>,
    /// `SSH_CLIENT` of the client's process, when it came in over ssh: where
    /// the terminal is, for the Wabe.
    ssh_client: Option<String>,
    /// When a frame was last drawn for it.
    drawn_at: Option<Instant>,
    /// Program output waits to be drawn for it, see `frame_due_in`.
    held: bool,
    /// The request of an agent's that stands in its inbox.
    leave: Option<approvals::ShownLeave>,
}

/// The shortest time between two frames drawn for program output alone for
/// a client on another machine. Each is a packet of its own on the way
/// there, and nobody reads 50 pictures a second.
const FAR_FRAME: Duration = Duration::from_millis(50);

/// How long after a key output is drawn at once for a client on another
/// machine too: the echo of a key is output of the program.
const ECHO_WITHIN: Duration = Duration::from_millis(200);

/// How much image data goes at once to a client from before `Caps::marks`,
/// each time it has read what came before. What lies between is not seen:
/// its socket, and ssh, still fill up.
const UNMARKED_PART: usize = 64 << 10;

impl Client {
    /// Whether its terminal is on another machine: it came through `imkr
    /// --host`, or imkr runs in an ssh login here.
    fn far(&self) -> bool {
        self.caps.origin.is_some() || self.ssh_client.is_some()
    }

    /// How long program output still waits to be drawn for this client.
    fn frame_due_in(&self) -> Duration {
        let echo = self.typed_at.is_some_and(|at| at.elapsed() < ECHO_WITHIN);
        match self.drawn_at {
            Some(at) if self.far() && !echo => FAR_FRAME.saturating_sub(at.elapsed()),
            _ => Duration::ZERO,
        }
    }

    /// The frame it was just drawn stays that recent, however long the
    /// machine keeps the test from going on.
    #[cfg(test)]
    fn stays_just_drawn(&mut self) {
        assert!(self.drawn_at.is_some());
        // An instant to come counts as no time ago.
        self.drawn_at = Some(Instant::now() + Duration::from_secs(3600));
    }

    /// As if `FAR_FRAME` had passed since its last frame.
    #[cfg(test)]
    fn next_frame_is_due(&mut self) {
        self.drawn_at = Instant::now().checked_sub(FAR_FRAME);
    }

    /// Whether it gets a frame now. Not while it has not read what came
    /// before, and after program output only once its next frame is due.
    fn takes_frame(&mut self, at_once: bool) -> bool {
        self.held = false;
        if self.outbox.behind() {
            return false;
        }
        self.held = !at_once && !self.frame_due_in().is_zero();
        !self.held
    }

    /// Sends the next parts of its images, as much as may be on the way. Not
    /// before its screen is cleared, which takes the images with it.
    fn send_images(&mut self) -> io::Result<()> {
        if !self.caps.graphics || !self.cleared {
            return Ok(());
        }
        while !self.outbox.full() {
            let now = Instant::now();
            let room = if self.caps.marks {
                self.pace.room(now)
            } else {
                (!self.outbox.behind()).then_some(UNMARKED_PART)
            };
            let part = self.images.next_part(room.unwrap_or(0));
            if part.is_empty() {
                return Ok(());
            }
            let bytes = part.len();
            self.send(&ServerMsg::Output(part))?;
            if room.is_none() {
                return Ok(());
            }
            if self.caps.marks {
                let mark = self.pace.sent(bytes, now);
                // Also after a part larger than may wait.
                self.outbox.push_control(&ServerMsg::Mark(mark))?;
            }
        }
        Ok(())
    }

    /// The last message to a client that leaves. Its terminal must not wait
    /// for the rest of an image: what is shown there next would be taken
    /// for that.
    fn say_goodbye(&mut self, msg: &ServerMsg) {
        if let Some(close) = self.images.close() {
            let _ = self.outbox.push_control(&ServerMsg::Output(close.to_vec()));
        }
        let _ = self.outbox.push_control(msg);
    }

    /// A terminal of exactly `screen`'s size. It never asks a tty for its
    /// size, the server has none, the client reports it instead.
    fn terminal_for(
        outbox: &Outbox,
        screen: Rect,
    ) -> io::Result<Terminal<CrosstermBackend<FrameSink>>> {
        let sink = FrameSink {
            outbox: outbox.clone(),
            buf: Vec::new(),
            moved: Vec::new(),
        };
        Terminal::with_options(
            CrosstermBackend::new(sink),
            TerminalOptions {
                viewport: Viewport::Fixed(screen),
            },
        )
    }

    fn send(&self, msg: &ServerMsg) -> io::Result<()> {
        self.outbox.push(msg)
    }

    /// Ends the connection. A client that is only forgotten here would stand
    /// on its last picture for ever.
    fn cut_off(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// A connection to the server, attached or not. Written to only through its
/// outbox: a program that asks and never reads the answer must not hold the
/// server up either.
struct Connection {
    stream: UnixStream,
    outbox: Outbox,
}

impl Connection {
    /// The same connection for a thread that answers later.
    fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            stream: self.stream.try_clone()?,
            outbox: self.outbox.clone(),
        })
    }

    /// Answers a request. The connection is closed if too many answers wait
    /// for it unread.
    fn answer(&self, reply: protocol::Reply) -> io::Result<()> {
        let sent = self.outbox.push(&ServerMsg::Reply(reply));
        if sent.is_err() {
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
        sent
    }
}

/// Collects what ratatui writes and sends it to the client as one
/// `ServerMsg::Output` frame per flush.
struct FrameSink {
    outbox: Outbox,
    buf: Vec<u8>,
    /// The cursor's last move, until a cell is drawn: the terminal still has
    /// it there.
    moved: Vec<u8>,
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
        let written = std::mem::take(&mut self.buf);
        // Cells begin with a move and end with their colours.
        if written.ends_with(b"H") {
            if written == self.moved {
                return Ok(());
            }
            self.moved.clone_from(&written);
        } else if written.contains(&b'H') {
            self.moved.clear();
        }
        self.outbox.push(&ServerMsg::Output(written))
    }
}

/// A command line waiting for its shell's prompt (`App::at_prompt`).
pub(super) struct ShellLine {
    /// What goes in, with its Enter (`\r`) where it has one.
    text: String,
    /// Typed as imkr types (`type_into`: with Enter, noted as imkr's line),
    /// or written as it is: a restored pane's resume command, which waits
    /// for the user's Enter where `resume` is `ask`.
    typed: bool,
    /// Since when it waits.
    since: Instant,
}

impl ShellLine {
    /// `line` to be typed with its Enter, as imkr types.
    fn typed(line: String) -> Self {
        Self {
            text: line,
            typed: true,
            since: Instant::now(),
        }
    }

    /// `text` to be written as it is.
    fn written(text: String) -> Self {
        Self {
            text,
            typed: false,
            since: Instant::now(),
        }
    }
}

pub struct App {
    desktop: crate::desktop::Queue,
    panes: HashMap<PaneId, Pane>,
    /// The panes there were when `images_now` last looked.
    looked_at: BTreeSet<PaneId>,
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
    conns: HashMap<ClientId, Connection>,
    /// How much of each connection waits in the queue, see `inflow`.
    inflows: HashMap<ClientId, std::sync::Arc<inflow::Inflow>>,
    /// What agents ask leave for while their hooks wait.
    approvals: approvals::Approvals,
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
    /// `Ctrl+B S` also lists the archive, `a` toggles it.
    show_archive: bool,
    next_client_id: ClientId,
    /// The server socket, handed to every pane as `IMKR_SOCKET`.
    socket: PathBuf,
    /// What is typed after `/` in a list, which then shows only matches.
    list_query: Option<String>,
    /// The answer typed in the inbox for the agent selected there.
    inbox_answer: String,
    /// The request of an agent's in the inbox of the client that is drawn
    /// for or typing now (`Client::leave`), see `show_leave`, and whether it
    /// can be answered there.
    inbox_keys: bool,
    inbox_leave: std::cell::RefCell<Option<approvals::ShownLeave>>,
    /// Where the cursor is that a program hides, in the frame being drawn.
    hidden_cursor: std::cell::Cell<Option<Position>>,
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
    /// from `imkr new --by`. An agent that orchestrates others
    /// opens a session per worker; the mark puts them under it in every
    /// list and survives a restart through `Saved::by`.
    by: Option<String>,
    /// A keeper's session (`imkr keeper`, or one not started for another
    /// that started a bee with `imkr spawn`): marked ⚑ in every list and first among its machine's
    /// sessions; kept through `Saved::keeper`.
    keeper: bool,
    /// The keeper mark was taken off by hand: a bee started from here does
    /// not put it back. Kept through `Saved::unmarked`.
    unmarked: bool,
    /// Marked "later at the computer" (`imkr later`, `Ctrl+B s L`): ◷ in
    /// every list until taken off; kept through `Saved::later`.
    later: Option<protocol::Later>,
    /// This session's id, kept in its layout: from the layout it
    /// came back from, else new.
    session_id: String,
    /// The agent session and account last written to `sittings` per pane,
    /// so a hook's report writes only when one of them changed.
    noted: HashMap<PaneId, (String, String)>,
    /// Reports agents' starts and ends to the Wabe, see `report_to_wabe`.
    wabe: crate::wabe::Reporter,
    /// The agents last reported to the Wabe, per pane.
    wabe_seen: crate::wabe::Tracker,
    /// Where the attached terminals were when last reported to the Wabe.
    wabe_clients: Vec<String>,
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
    /// Command lines for shells that have not shown their prompt yet: the
    /// agent for a session's first shell (`type_first`), the resume
    /// commands of a restored session (`restore`). Typed in once the shell
    /// is at its prompt (`type_when_ready`), never into what its rc file
    /// asks first.
    at_prompt: HashMap<PaneId, ShellLine>,
    /// The last agent state seen per pane, and since when it holds.
    agents: HashMap<PaneId, (AgentState, Instant)>,
    /// Agents that finished while the user was not looking, shown as done
    /// until their pane is focused.
    unseen: HashSet<PaneId>,
    /// Agents brought back at boot as their shell only, with the line that
    /// picks each up again: typed when the first client comes.
    resume_later: BTreeMap<PaneId, (String, String)>,
    /// Which agents a restart at boot could not pick up again, said when
    /// the first client comes.
    resume_note: Option<String>,
    /// Where the sidebar is drawn, if it is shown.
    sidebar: Option<Rect>,
    /// Focus mode: no bars, no sidebar, no borders, only the focused pane.
    focus_mode: bool,
    /// What to say in the place of images still on their way to the client
    /// being drawn for, see `ImageFeed::notes`.
    image_notes: Vec<(Rect, String)>,
    /// The server socket's listener, handed on by `imkr update`.
    listener: RawFd,
    /// The binary `imkr update` asked to become, once the reply is out, and
    /// the connection that is told when that fails.
    upgrade_to: Option<(PathBuf, ClientId)>,
    /// Links from the session's old socket names to its socket, so panes
    /// started before a rename still reach it. Removed at the end.
    old_sockets: Vec<PathBuf>,
    /// The focused pane's repository, for the sidebar.
    git: Option<GitState>,
    /// `git status` being read in the background for `git`.
    git_job: GitJob,
    /// The focused pane's project, for the sidebar.
    files: FileTree,
    /// How many rows the sidebar is scrolled down.
    sidebar_scroll: usize,
    /// The sidebar's open tab for the client drawn or heard from now
    /// (`Client::sidebar_tab`); after that the one chosen last, which a
    /// new client starts with.
    sidebar_tab: sidebar::Tab,
    /// The focused pane as last seen, and the one before it, for `Ctrl+B ;`.
    current_focus: Option<PaneId>,
    last_focus: Option<PaneId>,
    /// Where the layout is saved to survive a restart, see `persist`.
    state_path: Option<PathBuf>,
    /// Where the sidebar's width set by hand is kept, `None` in tests.
    sidebar_width_path: Option<PathBuf>,
    /// The sidebar's width set by hand, see `App::sidebar_width`.
    sidebar_set: Option<persist::SidebarWidth>,
    /// The session tree's view set by hand, in the same file, see
    /// `App::sessions_view`.
    sidebar_view_set: Option<persist::SidebarSessions>,
    /// The machine the session tree's view "machine" shows, by its label
    /// there; `None` for this session's.
    sidebar_machine: Option<String>,
    /// The file at `sidebar_width_path` as last read: another session's
    /// change shows up as something else in it.
    sidebar_set_seen: crate::seen::Contents,
    /// The Omarchy theme as last looked at.
    followed: theme::Followed,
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
    /// (`check_entered`).
    entered: Vec<Entered>,
    /// What the session's keeper (`by`) was told about each agent pane
    /// stopping (`tell_keeper`).
    keeper_told: HashMap<PaneId, KeeperTold>,
    /// Who messaged whom, newest last, for the orchestration view.
    mail_log: Vec<protocol::MailNote>,
    /// Bees' stops that went to the board instead of into their keeper's
    /// conversation and that it has not been told of yet.
    pings: Vec<protocol::Ping>,
    /// The keeper folder's mirror in AI Brain: running now, when the
    /// folder was last looked at and last sent, and what it looked like.
    mirror_running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    mirror_checked: Option<Instant>,
    mirror_sent: Option<Instant>,
    mirror_print: Option<u64>,
    /// Counts the notes in `mail_log` up, so that `imkr mail --follow`
    /// knows what it has shown.
    mail_seq: u64,
    /// Which messages the log already says wait, by their note, so that
    /// each one is said once and not with every tick.
    mail_held: HashSet<u64>,
    /// Messages it has already been said are overdue, so it is said once
    /// per message.
    mail_told: HashSet<u64>,
    /// The outstanding mail as last written down (`keep_mail`); `None`
    /// before the first time.
    mail_kept: Option<crate::mailstore::Kept>,
    /// The session's last pane has closed: what is written stays.
    mail_final: bool,
    /// Why it could not be written, as last said in the log.
    mail_unkept: Option<String>,
    /// Agents picked up again after a crash that have mail waiting and have
    /// not shown they are ready for it.
    coming_back: HashMap<PaneId, mail_kept::ComingBack>,
    prompt: Option<Prompt>,
    /// The accounts new shells start with, by agent, see `account`.
    accounts: BTreeMap<String, String>,
    /// Agents ending to start again in another account: the command to
    /// type once the shell is back in front, and since when it waits.
    switching: HashMap<PaneId, Switch>,
    /// Panes whose agent was just restarted in another account, with that
    /// account and when the command was typed: `check_resumed` watches
    /// them so a failed resume is never silent.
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
    /// (account, outcome), so that it says each thing once.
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
    let leaves_room = |all: u16, margin: u16| u32::from(all) > 2 * u32::from(margin) + 2;
    if leaves_room(rest.width, x) && leaves_room(rest.height, y) {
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
            Err(e) => Some((
                host.clone(),
                format!("not reachable: {}", protocol::short_problem(e)),
            )),
        })
        .collect();
    for host in unreached {
        if !known.iter().any(|(h, _)| h == host) && origin != Some(host.as_str()) {
            empty.push((host.clone(), "in the register, not reached yet".to_owned()));
        }
    }
    empty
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

/// The bar's badge: the session's name, a keeper's with its mark.
fn badge_text(keeper: bool) -> String {
    let name = protocol::session_name();
    let symbol = if keeper { crate::keeper::MARK } else { "⬢" };
    if name == protocol::DEFAULT_SESSION {
        format!(" {symbol} imkr ")
    } else {
        format!(" {symbol} {name} ")
    }
}

/// A repository's changed files, as last read.
struct GitState {
    /// The directory it was read for.
    cwd: PathBuf,
    root: PathBuf,
    changes: Vec<sidebar::Change>,
}

/// `git` reading a directory's state in a thread of its own: a slow
/// repository must not hold up the screen and the keys (`refresh_git`).
struct GitJob {
    /// The program, `git` but for tests.
    program: PathBuf,
    /// The directory being read, and where its state will come.
    running: Option<(PathBuf, std::sync::mpsc::Receiver<Option<GitState>>)>,
    /// The directory last asked for: a state read for another one is
    /// dropped.
    wanted: Option<PathBuf>,
    /// The directory last read, and when: outside a repository there is no
    /// `GitState` to say so.
    read: Option<(PathBuf, Instant)>,
}

impl Default for GitJob {
    fn default() -> GitJob {
        GitJob {
            program: PathBuf::from("git"),
            running: None,
            wanted: None,
            read: None,
        }
    }
}

/// Directories listed on other machines, by machine and directory.
type DirLists = Arc<Mutex<HashMap<(String, String), Option<Vec<String>>>>>;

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
    /// A keeper's session and directory to start it in, instead
    /// of panes.
    keeper: Option<(Place, String)>,
}

/// Notes account `name` of `tool` in `accounts`: `standard` is no entry.
fn set_account(accounts: &mut BTreeMap<String, String>, tool: &str, name: &str) {
    if name == crate::account::STANDARD {
        accounts.remove(tool);
    } else {
        accounts.insert(tool.to_owned(), name.to_owned());
    }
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
    let width: u16 = items.iter().map(|(l, ..)| sat_u16(l.chars().count())).sum();
    if width > row.width {
        return Vec::new();
    }
    let mut x = if right { row.right() - width } else { row.x };
    items
        .iter()
        .map(|&(label, command, color)| {
            let w = sat_u16(label.chars().count());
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

/// A workspace tab: its number, and its name if it has one.
fn tab_label(n: u8, ws: &Workspace) -> String {
    match &ws.name {
        Some(name) => format!(" {n} {name} "),
        None => format!(" {n} "),
    }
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

/// For a window whose program runs on another machine (`imkr hosted`):
/// the line that shows it again after a restart here. Started again on
/// its own, unlike other programs: it restarts nothing there.
fn hosted_command(argv: &[String]) -> Option<String> {
    let imkr = argv.first()?.rsplit('/').next() == Some("imkr");
    if !imkr || argv.get(1).map(String::as_str) != Some("hosted") {
        return None;
    }
    Some(exec_line(argv))
}

/// For one of imkr's own following views, a pane that only shows what is
/// kept in files: the question board, the answers, a mailbox (`imkr
/// question ls --follow`, `imkr answer ls --follow`, `imkr mail --follow
/// N`). The line that starts it again after a restart, as `hosted_command`
/// does; without it the pane came back as a bare shell under its old name.
fn view_command(argv: &[String]) -> Option<String> {
    let imkr = argv.first()?.rsplit('/').next() == Some("imkr");
    let words: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    let follows = words.iter().any(|w| *w == "--follow" || *w == "-f");
    let view = matches!(
        words.as_slice(),
        [
            "question" | "frage" | "answer" | "antwort",
            "ls" | "list",
            ..
        ] | ["mail", ..]
    );
    (imkr && follows && view).then(|| exec_line(argv))
}

/// `argv` as a shell line that replaces the shell with it.
fn exec_line(argv: &[String]) -> String {
    let words: Vec<String> = argv.iter().map(|w| crate::client::sh_quote(w)).collect();
    format!("exec {}", words.join(" "))
}

/// `label` with what the agent says it does after it, if anything.
fn with_title(label: String, title: &str) -> String {
    if title.is_empty() {
        label
    } else {
        format!("{label} · {title}")
    }
}

#[cfg(test)]
mod tests {
    use super::request::send_into;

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
            assert_eq!(codex_composer(&screen).as_deref(), Some(""));
            // Even identical words are a draft when not dim, including
            // when the user moved Home to the beginning of that draft.
            for input in [
                "Ask Codex to do anything",
                "human draft",
                "[Pasted Content 1142 chars]",
            ] {
                screen.process(draw(input, 3).as_bytes());
                assert!(codex_composer(&screen).is_some_and(|s| !s.is_empty()));
            }
            screen.process(draw("\x1b[2mAsk Codex to do anything\x1b[0m", 4).as_bytes());
            assert!(codex_composer(&screen).is_some_and(|s| !s.is_empty()));
            // A history match or a dialog cursor outside the composer
            // cannot turn this into an empty input line.
            screen.process(b"\x1b[1;3H");
            assert!(codex_composer(&screen).is_none());
            // The live wide snapshot has a multiline non-dim draft and
            // its cursor on a trailing empty input row, above the separate
            // blank separator. Recognize that geometry without releasing it.
            let first = rows - 6;
            screen.process(format!(
                "\x1b[2J\x1b[{first};1H› pending message\r\n  second line\r\n  third line\r\n  fourth line\r\n\r\n\r\n  fake default\x1b[{start};3H\x1b[?2004h"
            ).as_bytes());
            assert!(codex_composer(&screen).is_some_and(|s| s.contains("pending message")));
            screen.process(
                "\x1b[2J\x1b[HApproval required\r\n› 1. Yes\r\n  2. No\x1b[2;3H".as_bytes(),
            );
            assert!(codex_composer(&screen).is_none());
        }
    }

    /// Codex 0.175 as it starts (40x21): the pane is not full, and the
    /// status block comes only once its session is there.
    #[test]
    fn a_starting_codex_shows_what_it_sends() {
        let draw = |below: &str| {
            let mut screen = crate::term::Parser::new(21, 40, 100);
            let text = format!(
                "  >_ OpenAI Codex (v0.175.0)\r\n     /work/c\r\n\r\n\r\n\r\n› go on{below}\x1b[6;8H\x1b[?2004h"
            );
            screen.process(text.as_bytes());
            screen
        };
        let started = draw("\r\n\r\n  test default · /work/c");
        assert_eq!(codex_composer(&started).as_deref(), Some("› go on"));
        assert_eq!(codex_sends(&started).as_deref(), Some("› go on"));
        let starting = draw("");
        assert_eq!(codex_composer(&starting), None);
        assert_eq!(codex_sends(&starting).as_deref(), Some("› go on"));
        // No composer: an old prompt above something else.
        assert_eq!(codex_sends(&draw("\r\n\r\n• ACK")), None);
    }

    /// Codex 0.170 in a 21x48 pane after its first turn, as
    /// `tests/codex_submit.py` saw it: the status under the
    /// composer wraps over four rows. With one status row recognised only,
    /// imkr saw no composer here — it held a message to it for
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
        assert_eq!(codex_composer(&empty).as_deref(), Some(""));
        let draft = draw("HUMAN_DRAFT", &status);
        assert_eq!(codex_composer(&draft).as_deref(), Some("› HUMAN_DRAFT"));
        // The old geometry still holds.
        let one = draw("\x1b[2mAsk Codex to do anything\x1b[0m", &status[..1]);
        assert_eq!(codex_composer(&one).as_deref(), Some(""));
        // More than that is not a layout imkr knows: it sees no composer.
        let five = [status[0]; 5];
        let unknown = draw("\x1b[2mAsk Codex to do anything\x1b[0m", &five);
        assert_eq!(codex_composer(&unknown), None);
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

    /// Codex's composer counts for `send` too, read by the same
    /// `codex_composer` that holds mail back: a draft refuses, the
    /// dim suggestion of an empty one does not, an unfamiliar layout is
    /// "cannot see". Only for Codex: the same rows in another program
    /// are not its input line.
    #[test]
    fn send_sees_the_codex_composer() {
        let draft = codex_screen("a real draft", "earlier answer");
        assert_eq!(
            input_standing(None, Some("codex"), &draft).as_deref(),
            Some("a real draft")
        );
        let empty = codex_screen("\x1b[2mAsk Codex to do anything\x1b[0m", "earlier answer");
        assert_eq!(
            input_standing(None, Some("codex"), &empty).as_deref(),
            Some("")
        );
        // Also while the user has scrolled up in its pane.
        let mut scrolled = crate::term::Parser::new(24, 100, 100);
        scrolled.process("before\r\n".repeat(60).as_bytes());
        scrolled.process("\x1b[2J\x1b[H› a draft\r\n\r\n  GPT-6\r\n  ? for shortcuts".as_bytes());
        scrolled.process(b"\x1b[1;3H");
        scrolled.set_scrollback(30);
        assert!(scrolled.rows(0, 6).all(|row| row == "before"));
        let seen = input_standing(None, Some("codex"), &scrolled);
        assert_eq!(seen.as_deref(), Some("a draft"));
        let mut dialog = codex_screen("old", "earlier answer");
        dialog.process(b"\x1b[2J\x1b[Hnew shell after restart");
        assert_eq!(input_standing(None, Some("codex"), &dialog), None);
        assert_eq!(input_standing(None, Some("pi"), &draft), None);
        // What the pane sees itself goes first.
        assert_eq!(
            input_standing(Some("x".into()), Some("codex"), &draft).as_deref(),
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
        // This is precisely the false hold seen in a real TUI, with no Working
        // sample between submission and the fast completed answer.
        assert!(crate::pane::shows_text(
            &crate::agent::tail(&screen, 8),
            text
        ));
        let input = codex_composer(&screen).unwrap();
        assert!(!crate::pane::shows_text(&input, text));
    }

    #[test]
    fn codex_composer_preserves_stuck_input_and_wrapped_long_messages() {
        let text = "long mail message ".repeat(45);
        let screen = codex_screen(&text, "earlier answer");
        let input = codex_composer(&screen).unwrap();
        assert!(crate::pane::shows_text(&input, &text));
        let pasted = codex_screen("[Pasted Content 17321 chars]", "earlier answer");
        assert_ne!(codex_composer(&pasted).unwrap(), "");
        let draft = codex_screen("a real draft", "earlier answer");
        assert!(codex_composer(&draft).unwrap().contains("a real draft"));
    }

    #[test]
    fn codex_dialog_or_unfamiliar_layout_is_not_an_empty_composer() {
        let mut screen = codex_screen("old message", "earlier answer");
        screen.process(b"\x1b[10;1HApproval required\r\n> Yes\x1b[11;3H");
        assert!(codex_composer(&screen).is_none());
        screen.process(b"\x1b[2J\x1b[Hnew shell after restart");
        assert!(codex_composer(&screen).is_none());
    }

    /// A pane running a stand-in for Claude Code: it draws an input line
    /// holding `inside` and writes every byte it gets to `log`, raw, so the
    /// tests can see what the program in the pane really received.
    pub(super) fn stand_in(inside: &str, log: &std::path::Path) -> crate::pane::Pane {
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
    pub(super) fn running(script: String, log: &std::path::Path) -> crate::pane::Pane {
        let (events, rx) = std::sync::mpsc::channel();
        // Kept alive by the reader thread for as long as the pane reads.
        std::mem::forget(rx);
        let command = ["sh".to_owned(), "-c".to_owned(), script];
        let pane = crate::pane::Pane::spawn(
            crate::pane::Spawn {
                id: 7,
                rows: 12,
                cols: 60,
                cwd: None,
                command: &command,
                socket: std::path::Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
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

    /// What the program in `pane` got so far. A NUL typed after it marks
    /// the end: once that is in `log`, so is everything typed before it,
    /// as a pty keeps the order. Waiting a while instead was too short
    /// once in a hundred full runs on a loaded machine. Counted, not
    /// looked for at the end: the log ends with the mark of the call
    /// before until the new bytes are in. The marks are taken out; no
    /// test types a NUL of its own.
    pub(super) fn received(pane: &mut crate::pane::Pane, log: &std::path::Path) -> String {
        let marks = |text: &str| text.matches('\0').count();
        let before = marks(&std::fs::read_to_string(log).unwrap());
        pane.write(b"\0").unwrap();
        let start = std::time::Instant::now();
        loop {
            let got = std::fs::read_to_string(log).unwrap();
            if marks(&got) > before {
                return got.replace('\0', "");
            }
            assert!(
                start.elapsed().as_secs() < 10,
                "the program never got the end mark: {got:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn log_in(name: &str) -> std::path::PathBuf {
        let dir = crate::testdir::root().join(format!("imkr-send-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("got")
    }

    /// The incident behind this: "Variante B, bau es im Paket" stood unsent in a bee's input line, the opposite of what its
    /// keeper had decided — and the keeper's next `imkr send` would have
    /// sent it along with its own Enter. Had it been `/exit`, the keeper's
    /// message would have set it off.
    ///
    /// Not "there is an error": the program in the pane gets NOTHING.
    #[test]
    fn send_types_nothing_into_an_input_line_that_holds_something() {
        let log = log_in("refused");
        let mut pane = stand_in("❯ Variante B, bau es im Paket", &log);
        let done = send_into(&mut pane, "Variante A gilt", true, true, false).unwrap();
        assert_eq!(
            done,
            super::SendDone::Refused(
                "its input line holds «Variante B, bau es im Paket», unsent".into()
            )
        );
        assert_eq!(received(&mut pane, &log), "", "the program got something");
    }

    /// `--append` types after it, as `send` always did: text and Enter.
    #[test]
    fn send_with_append_types_after_what_stands_there() {
        let log = log_in("append");
        let mut pane = stand_in("❯ halb geschrieben", &log);
        let done = send_into(&mut pane, "weiter", true, false, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert_eq!(received(&mut pane, &log), "weiter\r");
    }

    /// Bug #1933, the whole way: a client pastes into a pane whose program
    /// reads nothing, far past what its pty buffers. The server's main
    /// loop handles every paste at once (it used to hang in the first
    /// write that did not fit), refuses what does not fit any more, and
    /// another pane still gets what is typed into it.
    #[test]
    fn a_pane_that_reads_nothing_does_not_hold_the_server() {
        use crate::protocol::ClientMsg;
        use ratatui::crossterm::event::Event;
        use std::os::unix::net::UnixStream;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        // Without the fix the main loop hangs for good: end the test
        // process with a message rather than let it wait for ever. Only
        // while the test runs: once it ended, also by a failed assertion
        // (the guard is dropped then too), the other tests go on.
        struct Finished(std::sync::Arc<AtomicBool>);
        impl Drop for Finished {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let finished = Finished(std::sync::Arc::new(AtomicBool::new(false)));
        let watched = std::sync::Arc::clone(&finished.0);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(120));
            if !watched.load(Ordering::SeqCst) {
                eprintln!("a pane that reads nothing held the main loop");
                std::process::exit(101);
            }
        });
        let log = log_in("stuck-neighbour");
        let rule = "─".repeat(40);
        let stuck = running(
            format!(
                "stty raw -echo; printf '%s\\r\\n❯ \\r\\n%s\\r\\n' '{rule}' '{rule}'; \
                 : > '{}'; exec sleep 60",
                log.with_extension("stuck").display()
            ),
            &log.with_extension("stuck"),
        );
        let mut other = stand_in("❯ ", &log);
        let (mut app, rx) = App::for_test();
        app.ws = crate::workspace::Workspace::new(0);
        app.panes.insert(0, stuck);
        app.next_id = 1;
        let (mut client, server) = UnixStream::pair().unwrap();
        app.connect(server).unwrap();
        // What the server draws is read, as a terminal would.
        let mut drawn = client.try_clone().unwrap();
        std::thread::spawn(move || std::io::copy(&mut drawn, &mut std::io::sink()));
        ClientMsg::Attach { alone: false }
            .write_to(&mut client)
            .unwrap();
        let paste = "x".repeat(64 << 10);
        // 20 MiB: past what any pty holds, and past the pane's limit.
        let pastes = 320;
        std::thread::spawn(move || {
            for _ in 0..pastes {
                if ClientMsg::Event(Event::Paste(paste.clone()))
                    .write_to(&mut client)
                    .is_err()
                {
                    break;
                }
            }
            client
        });
        let start = Instant::now();
        let mut handled = 0;
        while handled < pastes {
            let event = rx
                .recv_timeout(Duration::from_secs(20))
                .expect("the pastes never came");
            if matches!(
                event,
                AppEvent::ClientMsg(_, ClientMsg::Event(Event::Paste(_)))
            ) {
                handled += 1;
            }
            app.handle(event);
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "{:?} for the pastes",
            start.elapsed()
        );
        // The pane's limit held, and the user was told.
        assert!(
            app.flash
                .as_deref()
                .is_some_and(|f| f.contains("does not read its input")),
            "{:?}",
            app.flash
        );
        // The other pane still takes what is typed.
        let done = send_into(&mut other, "hallo", true, true, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert_eq!(received(&mut other, &log), "hallo\r");
        drop(finished);
    }

    /// The Enter of an `imkr send` waits in imkr until the program has
    /// read the text (#1974): with a program that reads nothing it waits
    /// there for good. That holds nothing else up (#1933): the send
    /// returns, the server lists and types into other panes, mail for the
    /// pane waits with its reason, and a send that no longer fits says why.
    #[test]
    fn an_enter_waiting_for_a_pane_that_reads_nothing_holds_nothing_else() {
        use std::time::{Duration, Instant};
        let log = log_in("enter-waits");
        let rule = "─".repeat(40);
        let stuck = running(
            format!(
                "stty raw -echo; printf '%s\\r\\n❯ \\r\\n%s\\r\\n' '{rule}' '{rule}'; \
                 : > '{}'; exec sleep 60",
                log.with_extension("stuck").display()
            ),
            &log.with_extension("stuck"),
        );
        let mut other = stand_in("❯ ", &log);
        let (mut app, rx) = App::for_test();
        std::mem::forget(rx);
        app.ws = crate::workspace::Workspace::new(0);
        app.panes.insert(0, stuck);
        app.next_id = 1;
        let start = Instant::now();
        let stuck = app.panes.get_mut(&0).unwrap();
        let done = send_into(stuck, "hallo", true, false, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert!(start.elapsed() < Duration::from_secs(1), "the send waited");
        // The text is in the pty, unread; the Enter waits behind it.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(app.panes[&0].input_waiting(), 1, "the Enter did not wait");
        // Mail waits, and says why.
        app.post_mail(0, "test", "hallo", "hallo");
        app.deliver_mail();
        assert_eq!(app.mailbox.len(), 1, "the message did not wait");
        let held = app.mail_log.last().unwrap();
        assert_eq!(held.what, protocol::MailWhat::Held);
        assert_eq!(
            held.why.as_deref(),
            Some("the pane does not read its input")
        );
        // A send that does not fit any more says why, at once.
        let start = Instant::now();
        let big = "w".repeat(crate::protocol::MAX_FRAME);
        let stuck = app.panes.get_mut(&0).unwrap();
        let refused = send_into(stuck, &big, true, false, false).unwrap_err();
        assert!(refused.contains("does not read its input"), "{refused}");
        assert!(start.elapsed() < Duration::from_secs(5), "the send waited");
        // The server still answers and other panes still take input.
        assert!(app.request(protocol::Request::List).is_ok());
        let done = send_into(&mut other, "hallo", true, true, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert_eq!(received(&mut other, &log), "hallo\r");
        // And the pane lets go of its writer at once.
        let start = Instant::now();
        drop(app);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    /// Sends client 1 what `read_to_mark` ends on, however much waits.
    fn mark(app: &App) {
        let client = app.clients.iter().find(|c| c.id == 1).unwrap();
        let mark = crate::protocol::ServerMsg::Reply(Ok(serde_json::Value::Null));
        client.outbox.push_control(&mark).unwrap();
    }

    /// All output for the client at `far_end` up to the next `mark`. How
    /// long nothing comes tells no end: on a busy machine the thread that
    /// writes may not run for that long. After a minute it is broken.
    fn read_to_mark(far_end: &mut std::os::unix::net::UnixStream) -> String {
        use crate::protocol::ServerMsg;
        let broken = Some(std::time::Duration::from_secs(60));
        far_end.set_read_timeout(broken).unwrap();
        let mut all = Vec::new();
        loop {
            match ServerMsg::read_from(far_end).unwrap() {
                Some(ServerMsg::Output(bytes)) => all.extend(bytes),
                Some(ServerMsg::Reply(_)) => return String::from_utf8_lossy(&all).into_owned(),
                other => panic!("{other:?} before the mark"),
            }
        }
    }

    /// All that was sent to client 1, at the other end of `far_end`, since
    /// the last time. It is not behind after that.
    fn sent_to(app: &App, far_end: &mut std::os::unix::net::UnixStream) -> String {
        mark(app);
        let sent = read_to_mark(far_end);
        let client = app.clients.iter().find(|c| c.id == 1).unwrap();
        // All is read, which the thread that writes has yet to note.
        assert!(client.outbox.drain(std::time::Duration::from_secs(10)));
        sent
    }

    /// The same for a client that reads while it is drawn for, as the event
    /// loop does whenever it has caught up.
    fn sent_while_drawing(app: &mut App, far_end: &mut std::os::unix::net::UnixStream) -> String {
        std::thread::scope(|threads| {
            let reader = threads.spawn(|| read_to_mark(far_end));
            while !app.clients[0].images.all_sent() {
                app.render(true);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            mark(app);
            reader.join().unwrap()
        })
    }

    /// An app with one pane and a client that shows images attached.
    fn with_images(name: &str) -> (App, std::os::unix::net::UnixStream) {
        let log = log_in(name);
        let pane = stand_in("❯ ", &log);
        let (mut app, rx) = App::for_test();
        std::mem::forget(rx);
        app.ws = crate::workspace::Workspace::new(0);
        app.panes.insert(0, pane);
        app.next_id = 1;
        app.next_client_id = 1;
        let (far_end, server) = std::os::unix::net::UnixStream::pair().unwrap();
        app.connect(server).unwrap();
        app.attach(1, false).unwrap();
        app.screen = Rect::new(0, 0, 80, 24);
        app.fit_screen(true);
        app.clients[0].caps.graphics = true;
        app.clients[0].ssh_client = None;
        app.sync_graphics();
        (app, far_end)
    }

    fn shows_an_image(app: &App) {
        use crate::locks::Recover;
        let mut graphics = app.panes[&0].graphics.lock_ok();
        graphics.handle(b"a=T,f=24,s=10,v=10,i=1;QUJDRA==", (0, 0));
    }

    /// The reply says how much of the output is the picture: it can come in
    /// several messages, and what the pane writes next in one more.
    #[test]
    fn a_tap_is_told_how_long_the_picture_is() {
        use crate::protocol::{ClientMsg, Request, ServerMsg};
        let (mut app, _shown_to) = with_images("tap-picture");
        let (mut far_end, server) = std::os::unix::net::UnixStream::pair().unwrap();
        app.next_client_id = 2;
        app.connect(server).unwrap();
        let tap = Request::Tap {
            pane: 0,
            watch: true,
            size: None,
        };
        app.handle(super::AppEvent::ClientMsg(2, ClientMsg::Request(tap)));
        let Some(ServerMsg::Reply(Ok(reply))) = ServerMsg::read_from(&mut far_end).unwrap() else {
            panic!("no reply");
        };
        let Some(ServerMsg::Output(picture)) = ServerMsg::read_from(&mut far_end).unwrap() else {
            panic!("no picture");
        };
        assert_eq!(reply["screen"].as_u64(), Some(picture.len() as u64));
    }

    /// The instrument: with no frame held back the image goes out.
    #[test]
    fn an_image_reaches_a_client_on_this_machine() {
        let (mut app, mut far_end) = with_images("image-here");
        app.render(true);
        shows_an_image(&app);
        app.render(false);
        assert!(sent_to(&app, &mut far_end).contains("QUJDRA=="));
    }

    /// A program on another machine must not get this terminal to open a
    /// file here (#2075).
    #[test]
    fn a_program_cannot_have_the_terminal_read_a_file() {
        use crate::locks::Recover;
        let (mut app, mut far_end) = with_images("image-file");
        app.render(true);
        for medium in ["f", "t", "s"] {
            let asks = format!("a=T,t={medium},f=100,c=4,r=2,i=1;L2V0Yy9wYXNzd2Q=");
            let mut graphics = app.panes[&0].graphics.lock_ok();
            graphics.handle(asks.as_bytes(), (0, 0));
        }
        app.render(true);
        let sent = sent_to(&app, &mut far_end);
        assert!(!sent.contains("L2V0Yy9wYXNzd2Q="), "{sent}");
    }

    /// The frame an image came with is held back for a client on another
    /// machine: the image has to come with the next one.
    #[test]
    fn an_image_reaches_a_client_whose_frame_was_held_back() {
        let (mut app, mut far_end) = with_images("image-held");
        app.clients[0].caps.origin = Some(crate::protocol::Origin::default());
        app.render(true);
        app.clients[0].stays_just_drawn();
        shows_an_image(&app);
        app.render(false);
        assert!(app.clients[0].held);
        app.clients[0].next_frame_is_due();
        app.render(false);
        assert!(sent_to(&app, &mut far_end).contains("QUJDRA=="));
    }

    /// The same for a client that had not read what came before.
    #[test]
    fn an_image_reaches_a_client_that_was_behind() {
        let (mut app, mut far_end) = with_images("image-behind");
        app.render(true);
        let large = crate::protocol::ServerMsg::Output(vec![b'x'; 1 << 20]);
        app.clients[0].send(&large).unwrap();
        shows_an_image(&app);
        app.render(false);
        sent_to(&app, &mut far_end);
        app.render(false);
        assert!(sent_to(&app, &mut far_end).contains("QUJDRA=="));
    }

    /// An input method shows its text at the terminal's cursor, and agents
    /// hide it: its place is told, and it never shows on the way there.
    #[test]
    fn a_hidden_cursor_is_where_the_program_has_it_and_stays_hidden() {
        let (mut app, mut far_end) = with_images("hidden-cursor");
        app.clients[0].caps.graphics = false;
        let mut seen = crate::term::Parser::new(24, 80, 0);
        // What is written for it, with what a terminal has after that.
        let mut shows = |app: &mut App, program: &str| {
            app.panes[&0].show(program.as_bytes());
            app.render(true);
            let messages = messages_to(&mut far_end);
            for msg in &messages {
                if let protocol::ServerMsg::Output(bytes) = msg {
                    seen.process(bytes);
                }
            }
            let (row, col) = seen.cursor_position();
            (output(&messages), seen.hide_cursor(), (row, col))
        };
        let (_, hidden, _) = shows(&mut app, "\x1b[?25h");
        assert!(!hidden);
        let (sent, hidden, at) = shows(&mut app, "\x1b[3;5Hmore\x1b[?25l\x1b[3;5H");
        assert!(hidden && !sent.contains("\x1b[?25h"), "{sent:?}");
        // Hidden first, then moved.
        let (before, after) = sent.rsplit_once("\x1b[?25l").unwrap();
        assert!(before.contains("more"), "{sent:?}");
        assert!(after.ends_with('H'), "{sent:?}");

        // Nothing new, nothing said.
        let (sent, _, still) = shows(&mut app, "");
        assert!(!sent.contains('H'), "{sent:?}");
        assert_eq!(still, at);
        let (sent, hidden, moved) = shows(&mut app, "\x1b[2B\x1b[3C");
        assert_eq!(moved, (at.0 + 2, at.1 + 3));
        assert!(hidden && !sent.contains("\x1b[?25h"), "{sent:?}");
        // Drawn elsewhere, which takes the cursor along.
        let (_, hidden, back) = shows(&mut app, "\x1b7\x1b[9;9Hx\x1b8");
        assert_eq!((hidden, back), (true, moved));
        // A menu has the keys, whose text goes elsewhere.
        app.mode = super::Mode::Help(0);
        let (_, hidden, menu) = shows(&mut app, "");
        assert!(hidden && menu != moved);
        app.mode = super::Mode::Normal;

        // The program of a popup hides its cursor: the one of the pane below
        // must not show through.
        let popup = stand_in("❯ ", &log_in("hidden-cursor-popup"));
        app.panes.insert(1, popup);
        let popup = super::Popup {
            pane: 1,
            title: String::new(),
            over: None,
        };
        app.popups.insert("popup".to_owned(), popup);
        app.popup = Some("popup".to_owned());
        app.popup_shown = true;
        app.panes[&1].show(b"\x1b[2;4H\x1b[?25l");
        let (_, hidden, (row, col)) = shows(&mut app, "\x1b[?25h");
        let rect = app.popup_rect();
        assert!(hidden);
        assert_eq!((row, col), (rect.y + 2, rect.x + 4));
    }

    /// A client that confirms what it was sent, as all do since `Caps::marks`.
    fn confirming(name: &str) -> (App, std::os::unix::net::UnixStream) {
        let (mut app, mut far_end) = with_images(name);
        app.clients[0].caps.marks = true;
        app.render(true);
        messages_to(&mut far_end);
        (app, far_end)
    }

    /// What a client at `far_end` was sent, without waiting for more.
    fn messages_to(far_end: &mut std::os::unix::net::UnixStream) -> Vec<protocol::ServerMsg> {
        let wait = std::time::Duration::from_millis(200);
        far_end.set_read_timeout(Some(wait)).unwrap();
        std::iter::from_fn(|| protocol::ServerMsg::read_from(far_end).ok().flatten()).collect()
    }

    fn output(messages: &[protocol::ServerMsg]) -> String {
        let outputs = messages.iter().filter_map(|msg| match msg {
            protocol::ServerMsg::Output(bytes) => Some(String::from_utf8_lossy(bytes)),
            _ => None,
        });
        outputs.collect()
    }

    /// Whether the server hung up on the client at `far_end`, all it was
    /// sent read.
    fn hung_up(far_end: &mut std::os::unix::net::UnixStream) -> bool {
        use std::io::Read;
        let wait = std::time::Duration::from_millis(500);
        far_end.set_read_timeout(Some(wait)).unwrap();
        let mut some = vec![0; 1 << 16];
        loop {
            match far_end.read(&mut some) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }

    /// A copy of more than may wait for a client goes out while an image
    /// does: the client confirms a part of that, and must not be let go.
    #[test]
    fn a_large_copy_while_an_image_comes_does_not_end_the_client() {
        use crate::protocol::{ClientMsg, ServerMsg};
        let (mut app, mut far_end) = confirming("image-large-copy");
        shows_large_image(&app, 0, 6 << 20);
        app.render(true);
        let sent = messages_to(&mut far_end);
        let mark = sent.iter().find_map(|msg| match msg {
            ServerMsg::Mark(mark) => Some(*mark),
            _ => None,
        });
        let copy = format!("\x1b]52;c;{}\x07", "QUJD".repeat(3 << 19));
        app.send_active(copy.as_bytes());
        let confirmed = ClientMsg::Marked(mark.expect("no part was marked"));
        app.handle(super::AppEvent::ClientMsg(1, confirmed));
        assert!(!hung_up(&mut far_end));
        // The image goes on once the copy is through.
        app.render(true);
        let sent = messages_to(&mut far_end);
        assert!(sent.iter().any(|msg| matches!(msg, ServerMsg::Mark(_))));
    }

    /// One image in very many places, 4 MB of commands for a program.
    #[test]
    fn an_image_in_very_many_places_does_not_end_the_client() {
        use crate::locks::Recover;
        let (mut app, mut far_end) = confirming("image-many-places");
        shows_an_image(&app);
        {
            let mut graphics = app.panes[&0].graphics.lock_ok();
            let first = graphics.placements[0];
            let others =
                (4_000_000_000..4_000_090_000).map(|id| crate::graphics::Placement { id, ..first });
            graphics.placements.extend(others);
        }
        app.render(true);
        assert_eq!(app.clients.len(), 1);
        assert!(!hung_up(&mut far_end));
    }

    /// The finding of #12237: with 6 MiB of images on the way, what is
    /// typed has to show, and none of it may wait for all of them.
    #[test]
    fn the_screen_is_drawn_between_the_parts_of_an_image() {
        let (mut app, mut far_end) = confirming("image-parts");
        shows_large_image(&app, 0, 6 << 20);
        app.render(true);
        app.flash = Some("echo of a key".into());
        app.render(true);
        let sent = output(&messages_to(&mut far_end));
        assert!(sent.contains("echo of a key"), "{} bytes", sent.len());
        assert!(sent.len() < 64 << 10, "{} bytes before it", sent.len());
    }

    /// A client that confirms nothing: no more of the image than the
    /// smallest window, however often it is drawn for, and still its text.
    #[test]
    fn a_client_that_confirms_nothing_gets_text_but_no_more_of_an_image() {
        let (mut app, mut far_end) = confirming("image-silent");
        shows_large_image(&app, 0, 6 << 20);
        app.render(true);
        messages_to(&mut far_end);
        for n in 0..50 {
            app.flash = Some(format!("text {n}"));
            app.render(true);
        }
        app.flash = Some("DONE".into());
        app.render(true);
        let sent = output(&messages_to(&mut far_end));
        assert!(sent.contains("DONE") && !sent.contains("\x1b_G"), "{sent}");
        assert_eq!(app.clients.len(), 1);
    }

    /// With its pane an image goes from the terminal too.
    #[test]
    fn the_images_of_a_closed_pane_leave_the_terminal() {
        let (mut app, mut far_end) = confirming("image-pane-closed");
        shows_an_image(&app);
        app.render(true);
        assert!(output(&messages_to(&mut far_end)).contains("a=p,"));
        app.render(true);
        assert!(!output(&messages_to(&mut far_end)).contains("a=d,d=I"));
        app.panes.remove(&0);
        app.render(true);
        assert!(output(&messages_to(&mut far_end)).contains("a=d,d=I"));
    }

    /// The setting off takes effect at once, also for an image on its way,
    /// and on again every image comes.
    #[test]
    fn with_images_turned_off_the_rest_of_one_is_not_sent() {
        use crate::protocol::{ClientMsg, ServerMsg};
        let (mut app, mut far_end) = confirming("image-off");
        shows_large_image(&app, 0, 1 << 20);
        // Confirms until nothing more comes; what came.
        let mut all = |app: &mut App| {
            let (mut sent, mut idle) = (String::new(), 0);
            while idle < 2 {
                let messages = messages_to(&mut far_end);
                idle = if messages.is_empty() { idle + 1 } else { 0 };
                sent += &output(&messages);
                for msg in messages {
                    if let ServerMsg::Mark(mark) = msg {
                        app.handle(super::AppEvent::ClientMsg(1, ClientMsg::Marked(mark)));
                    }
                }
            }
            sent
        };
        app.render(true);
        app.config.images = false;
        app.render(true);
        let sent = all(&mut app);
        assert!(
            sent.contains("m=1") && !waits_for_more(&sent),
            "{}",
            sent.len()
        );
        assert!(sent.len() < 64 << 10, "{} bytes", sent.len());
        app.render(true);
        assert!(!all(&mut app).contains("\x1b_G"), "said again");
        app.config.images = true;
        app.render(true);
        let sent = all(&mut app);
        assert!(
            sent.len() > 1 << 20 && sent.contains("a=p,"),
            "{} bytes",
            sent.len()
        );
    }

    /// Confirming is enough for the next part: it needs no new frame.
    #[test]
    fn an_image_arrives_whole_at_a_client_that_confirms_its_parts() {
        use crate::protocol::{ClientMsg, ServerMsg};
        let (mut app, mut far_end) = confirming("image-confirmed");
        shows_large_image(&app, 0, 1 << 20);
        app.render(true);
        let (mut sent, mut marks) = (String::new(), 0);
        far_end
            .set_read_timeout(Some(std::time::Duration::from_millis(500)))
            .unwrap();
        while let Ok(Some(msg)) = ServerMsg::read_from(&mut far_end) {
            match msg {
                ServerMsg::Output(bytes) => sent.push_str(&String::from_utf8_lossy(&bytes)),
                ServerMsg::Mark(mark) => {
                    marks += 1;
                    app.handle(super::AppEvent::ClientMsg(1, ClientMsg::Marked(mark)));
                }
                msg => panic!("{msg:?}"),
            }
        }
        assert!(marks > 3, "{marks} parts");
        let payload = sent.matches('A').count();
        assert!(payload >= 1 << 20, "{payload} bytes");
        assert!(sent.contains("m=0;") && sent.contains("a=p,"));
    }

    /// Clearing the screen takes the images with it, so none may go out
    /// between a new size and the frame that clears.
    #[test]
    fn no_image_goes_out_before_the_screen_is_cleared_for_a_new_size() {
        use crate::protocol::{ClientMsg, ServerMsg};
        let (mut app, mut far_end) = confirming("image-resize");
        shows_large_image(&app, 0, 1 << 20);
        app.render(true);
        let marks = messages_to(&mut far_end).into_iter();
        app.fit_screen(true);
        let now = app.images_now();
        app.clients[0].images.take_in(&now);
        for mark in marks {
            if let ServerMsg::Mark(mark) = mark {
                app.handle(super::AppEvent::ClientMsg(1, ClientMsg::Marked(mark)));
            }
        }
        app.render(true);
        let sent = output(&messages_to(&mut far_end));
        assert!(sent.starts_with("\x1b[H\x1b[2J"), "{}", &sent[..40]);
        assert!(sent.contains("IMG00"));
    }

    /// On the client's screen only: neither the pane nor its program sees it.
    #[test]
    fn an_image_long_in_coming_is_told_in_its_place_but_not_in_the_pane() {
        use crate::locks::Recover;
        let (mut app, mut far_end) = confirming("image-note");
        let mut command = b"a=T,f=24,s=400,v=100,c=30,r=4,i=1;".to_vec();
        command.resize(3 << 20, b'A');
        app.panes[&0].graphics.lock_ok().handle(&command, (0, 0));
        app.render(true);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        app.render(true);
        let sent = output(&messages_to(&mut far_end));
        assert!(sent.contains("of") && sent.contains("3.0"), "{sent}");
        let pane = app.panes[&0].read(None);
        assert!(!pane.contains("image:") && !pane.contains("3.0"), "{pane}");
    }

    /// Clients of 0.21.228 and before end at a message they do not know.
    #[test]
    fn a_client_that_knows_no_marks_gets_none() {
        let (mut app, mut far_end) = with_images("image-unmarked");
        shows_large_image(&app, 0, 1 << 20);
        app.render(true);
        let sent = messages_to(&mut far_end);
        assert!(output(&sent).contains("IMG00"));
        let marks = |msg: &&protocol::ServerMsg| matches!(msg, protocol::ServerMsg::Mark(_));
        assert_eq!(sent.iter().filter(marks).count(), 0);
    }

    /// An image wider than any terminal (#2081) shows nowhere, and the server
    /// goes on.
    #[test]
    fn an_image_larger_than_can_be_is_not_shown() {
        use crate::locks::Recover;
        let (mut app, mut far_end) = confirming("image-wide");
        let places = [
            ("c=65535,r=1", (0, 5)),
            ("c=1,r=65535", (5, 0)),
            ("c=4294967295,r=1", (0, 9)),
        ];
        for (n, (size, cursor)) in places.iter().enumerate() {
            let command = format!("a=T,f=24,s=10,v=10,i={},{size};AAAA", n + 1);
            app.panes[&0]
                .graphics
                .lock_ok()
                .handle(command.as_bytes(), *cursor);
        }
        app.render(true);
        let sent = output(&messages_to(&mut far_end));
        assert!(sent.contains("a=t") && !sent.contains("a=p"), "{sent}");
    }

    /// What a terminal is left with after `sent`: whether it still waits for
    /// the rest of an image.
    fn waits_for_more(sent: &str) -> bool {
        let mut waits = false;
        for command in sent.split("\x1b_G").skip(1) {
            let keys = command.split([';', '\x1b']).next().unwrap_or_default();
            waits = !keys.contains("a=d") && keys.split(',').any(|key| key == "m=1");
        }
        waits
    }

    /// The image under way was deleted, and the client leaves before the next
    /// frame it gets: nothing is `sending` anymore, but the terminal waits.
    #[test]
    fn a_client_that_leaves_just_after_the_image_was_deleted_is_not_left_waiting() {
        use crate::locks::Recover;
        let (mut app, mut far_end) = confirming("image-leave-deleted");
        shows_large_image(&app, 0, 6 << 20);
        app.render(true);
        app.panes[&0].graphics.lock_ok().handle(b"a=d,d=A", (0, 0));
        app.clients[0].caps.origin = Some(crate::protocol::Origin::default());
        app.clients[0].stays_just_drawn();
        app.render(false);
        assert!(app.clients[0].held);
        app.detach(1);
        let sent = output(&messages_to(&mut far_end));
        assert!(sent.contains("m=1"), "no image was half sent");
        assert!(!waits_for_more(&sent), "the terminal waits for the rest");
    }

    /// The same with a new size right before.
    #[test]
    fn a_client_that_leaves_just_after_a_new_size_is_not_left_waiting() {
        let (mut app, mut far_end) = confirming("image-leave-resized");
        shows_large_image(&app, 0, 6 << 20);
        app.render(true);
        app.fit_screen(true);
        app.detach(1);
        let sent = output(&messages_to(&mut far_end));
        assert!(sent.contains("m=1"), "no image was half sent");
        assert!(!waits_for_more(&sent), "the terminal waits for the rest");
    }

    /// The terminal must not go on waiting for the rest of an image: what
    /// the next program there shows would be taken for it.
    #[test]
    fn a_client_that_leaves_has_its_half_sent_image_ended_first() {
        let (mut app, mut far_end) = confirming("image-leave");
        shows_large_image(&app, 0, 6 << 20);
        app.render(true);
        app.detach(1);
        let sent = messages_to(&mut far_end);
        let [
            ..,
            protocol::ServerMsg::Output(last),
            protocol::ServerMsg::Detached,
        ] = &sent[..]
        else {
            panic!("no goodbye");
        };
        assert_eq!(last, crate::graphics::ABORT);
    }

    /// A client that reads nothing and still needs the images again must not
    /// have them sent to the others with every frame.
    #[test]
    fn a_client_behind_does_not_have_the_images_sent_to_the_others_again() {
        let (mut app, mut far_end) = with_images("image-again");
        shows_an_image(&app);
        app.render(true);
        let (_stuck, server) = std::os::unix::net::UnixStream::pair().unwrap();
        app.connect(server).unwrap();
        app.attach(2, false).unwrap();
        let large = crate::protocol::ServerMsg::Output(vec![b'x'; 1 << 20]);
        let stuck = app.client_mut(2).unwrap();
        stuck.caps.graphics = true;
        stuck.send(&large).unwrap();
        app.render(true);
        sent_to(&app, &mut far_end);
        for _ in 0..5 {
            app.render(true);
        }
        assert_eq!(sent_to(&app, &mut far_end).matches("QUJDRA==").count(), 0);
    }

    fn shows_large_image(app: &App, n: usize, bytes: usize) {
        use crate::locks::Recover;
        let mut command = format!("a=T,f=24,s=10,v=10,i={};IMG{n:02}", n + 1).into_bytes();
        command.resize(command.len() + bytes, b'A');
        let mut graphics = app.panes[&0].graphics.lock_ok();
        graphics.handle(&command, (0, 0));
    }

    /// Images shown while the client does not read, more in all than fits
    /// one message: what it gets after must be something it can read.
    #[test]
    fn images_sent_again_fit_the_protocol() {
        let (mut app, mut far_end) = with_images("image-frame");
        app.render(true);
        sent_to(&app, &mut far_end);
        let large = crate::protocol::ServerMsg::Output(vec![b'x'; 1 << 20]);
        app.clients[0].send(&large).unwrap();
        for n in 0..6 {
            shows_large_image(&app, n, 3 << 20);
            app.render(true);
        }
        let sent = sent_while_drawing(&mut app, &mut far_end);
        assert!((0..6).all(|n| sent.contains(&format!("IMG{n:02}"))));
    }

    /// An image that waited for the client, and one that came when it read
    /// again.
    #[test]
    fn an_image_that_waited_and_a_new_one_both_arrive() {
        let (mut app, mut far_end) = with_images("image-due");
        app.render(true);
        sent_to(&app, &mut far_end);
        let large = crate::protocol::ServerMsg::Output(vec![b'x'; 1 << 20]);
        app.clients[0].send(&large).unwrap();
        shows_large_image(&app, 0, 3 << 20);
        app.render(true);
        sent_to(&app, &mut far_end);
        shows_large_image(&app, 1, 3 << 20);
        let sent = sent_while_drawing(&mut app, &mut far_end);
        assert!(sent.contains("IMG00") && sent.contains("IMG01"));
    }

    /// The first picture of a client: its images and its title in one go.
    #[test]
    fn a_client_with_large_images_gets_its_title_and_stays() {
        let (mut app, mut far_end) = with_images("image-title");
        shows_large_image(&app, 0, 6 << 20);
        app.render(true);
        assert_eq!(app.clients.len(), 1);
        let sent = sent_to(&app, &mut far_end);
        assert!(sent.contains("IMG00") && sent.contains("\x1b]2;"));
    }

    /// The pane's reader takes images in while the screen is drawn. None is
    /// sent a second time after its place, which removes it.
    #[test]
    fn an_image_that_comes_while_drawing_keeps_its_place() {
        const IMAGES: u32 = 500;
        let (mut app, mut far_end) = with_images("image-race");
        app.render(true);
        sent_to(&app, &mut far_end);
        let graphics = std::sync::Arc::clone(&app.panes[&0].graphics);
        let writer = std::thread::spawn(move || {
            use crate::locks::Recover;
            for n in 1..=IMAGES {
                let command = format!("a=T,f=24,s=10,v=10,i={n};N{n:04}");
                graphics.lock_ok().handle(command.as_bytes(), (0, 0));
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        let reader = std::thread::spawn(move || read_to_mark(&mut far_end));
        while !writer.is_finished() {
            app.clients[0].images.restart();
            app.render(true);
            for _ in 0..40 {
                app.render(true);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        mark(&app);
        let sent = reader.join().unwrap();
        for n in 1..=IMAGES {
            let Some(at) = sent.rfind(&format!("N{n:04}\x1b\\")) else {
                continue;
            };
            let start = sent[..at].rfind("\x1b_G").unwrap();
            let id = sent[start..at].split("i=").nth(1).unwrap();
            let place = format!("a=p,i={},", id.split(',').next().unwrap());
            let placed_before = sent[..at].contains(&place);
            assert!(!placed_before || sent[at..].contains(&place), "image {n}");
        }
    }

    /// Mail for a pane whose program has not read what was typed before
    /// (#1933) is never lost: it stays in the mailbox, `imkr mail` says
    /// why it waits, and it goes in once the program reads again.
    #[test]
    fn mail_waits_while_its_pane_does_not_read_and_goes_in_after() {
        let log = log_in("mail-not-reading");
        let rule = "─".repeat(40);
        // Reads nothing for two seconds, then everything; no shell in
        // front, which would hold the message for a reason of its own.
        let pane = running(
            format!(
                "stty raw -echo; printf '%s\\r\\n❯ \\r\\n%s\\r\\n' '{rule}' '{rule}'; \
                 : > '{log}'; exec python3 -c 'import os, sys, time\n\
                 time.sleep(2)\n\
                 out = open(sys.argv[1], \"ab\", buffering=0)\n\
                 while True:\n    out.write(os.read(0, 65536))' '{log}'",
                log = log.display()
            ),
            &log,
        );
        let (mut app, rx) = App::for_test();
        std::mem::forget(rx);
        app.ws = crate::workspace::Workspace::new(0);
        app.panes.insert(0, pane);
        app.next_id = 1;
        let before = vec![b'j'; 1 << 20];
        app.panes.get_mut(&0).unwrap().write(&before).unwrap();
        app.post_mail(0, "test", "hallo", "hallo");
        app.deliver_mail();
        assert_eq!(app.mailbox.len(), 1, "the message did not wait");
        let held = app.mail_log.last().unwrap();
        assert_eq!(held.what, protocol::MailWhat::Held);
        assert_eq!(
            held.why.as_deref(),
            Some("the pane does not read its input")
        );
        let start = std::time::Instant::now();
        while !app.mailbox.is_empty() {
            assert!(start.elapsed().as_secs() < 20, "never delivered");
            std::thread::sleep(std::time::Duration::from_millis(50));
            app.deliver_mail();
        }
        let start = std::time::Instant::now();
        loop {
            let got = std::fs::read(&log).unwrap();
            if got.ends_with(b"hallo\r") {
                assert_eq!(got.len(), before.len() + 6);
                break;
            }
            assert!(start.elapsed().as_secs() < 10, "{} bytes", got.len());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// A pane whose pty is gone refuses what is typed into it, with
    /// nothing waiting: the message stays in the mailbox all the same.
    #[test]
    fn mail_a_pane_refuses_stays_in_the_mailbox() {
        let log = log_in("mail-refused");
        let mut pane = stand_in("❯ ", &log);
        // What a write that failed for good leaves (Linux takes writes to
        // a pty whose program ended, other systems may not).
        pane.break_input();
        assert!(pane.write(b"x").is_err());
        let (mut app, rx) = App::for_test();
        std::mem::forget(rx);
        app.ws = crate::workspace::Workspace::new(0);
        app.panes.insert(0, pane);
        app.next_id = 1;
        app.post_mail(0, "test", "hallo", "hallo");
        app.deliver_mail();
        assert_eq!(app.mailbox.len(), 1, "the message is lost");
        let held = app.mail_log.last().unwrap();
        assert_eq!(held.what, protocol::MailWhat::Held);
        assert_eq!(
            held.why.as_deref(),
            Some("the pane does not read its input")
        );
    }

    /// The Enter after a long text goes in on its own, `KEY_APART` after
    /// the program READ the text's last byte — not when the text was
    /// queued: with a program that reads slowly and a text larger than the
    /// pty takes at once, the Enter came right behind the text, in the same
    /// read, and the text stood unsent in the input line (#9379). Nor when
    /// the last byte went into the pty (#1974): the pty holds 16 KiB and
    /// more, which this program takes 60 ms and more to read, and the Enter
    /// 20 ms after the write came in the same read as the text's end.
    #[test]
    fn send_into_a_slow_reader_types_enter_apart_after_a_long_text() {
        let log = log_in("slow-reader");
        let rule = "─".repeat(40);
        // Reads 500 bytes every 2 ms and notes when it read what.
        let reader = "import os, sys, time\n\
                      out = open(sys.argv[1], \"a\", buffering=1)\n\
                      while True:\n    b = os.read(0, 500)\n    \
                      out.write(\"%d %d %d\\n\" % (time.monotonic_ns(), len(b), b.count(13)))\n    \
                      time.sleep(0.002)";
        let mut pane = running(
            format!(
                "stty raw -echo; printf '%s\\r\\n❯ \\r\\n%s\\r\\n' '{rule}' '{rule}'; \
                 : > '{log}'; exec python3 -c '{reader}' '{log}'",
                log = log.display()
            ),
            &log,
        );
        let text = "w".repeat(64 << 10);
        let done = send_into(&mut pane, &text, true, true, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        let start = std::time::Instant::now();
        let reads: Vec<(u64, usize, usize)> = loop {
            let got = std::fs::read_to_string(&log).unwrap();
            let reads: Vec<(u64, usize, usize)> = got
                .lines()
                .filter_map(|l| {
                    let mut f = l.split(' ').map(|n| n.parse::<u64>().ok());
                    Some((
                        f.next()??,
                        usize::try_from(f.next()??).ok()?,
                        usize::try_from(f.next()??).ok()?,
                    ))
                })
                .collect();
            if reads.iter().any(|r| r.2 > 0) {
                break reads;
            }
            assert!(
                start.elapsed().as_secs() < 20,
                "no Enter came: {} reads",
                reads.len()
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let total: usize = reads.iter().map(|r| r.1).sum();
        assert_eq!(total, text.len() + 1, "not all of it arrived");
        let at = reads.iter().position(|r| r.2 > 0).unwrap();
        assert_eq!(reads[at].1, 1, "the Enter came in one read with text");
        let gap = std::time::Duration::from_nanos(reads[at].0 - reads[at - 1].0);
        assert!(
            gap >= std::time::Duration::from_millis(10),
            "the Enter came {gap:?} after the text"
        );
    }

    /// An empty input line: `send` is what it always was.
    #[test]
    fn send_into_an_empty_input_line_types_as_before() {
        let log = log_in("empty");
        let mut pane = stand_in("❯ ", &log);
        let done = send_into(&mut pane, "hallo", true, true, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert_eq!(received(&mut pane, &log), "hallo\r");
    }

    /// Measured in the test world: a paste typed in without Enter, and an
    /// `imkr send` right after it saw an empty line — Claude Code had not
    /// drawn the paste yet — and sent it along. The stand-in here never
    /// draws what it gets: the slowest program there can be.
    #[test]
    fn send_right_after_keys_waits_for_the_screen() {
        let log = log_in("lately");
        let mut pane = stand_in("❯ ", &log);
        let typed = send_into(&mut pane, "zeile eins", false, false, false).unwrap();
        assert_eq!(typed, super::SendDone::Typed);
        let done = send_into(&mut pane, "/help", true, true, false).unwrap();
        assert!(matches!(done, super::SendDone::Refused(_)), "{done:?}");
        assert_eq!(
            received(&mut pane, &log),
            "zeile eins",
            "the Enter went in after it"
        );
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
    /// Here on a line imkr filled itself — the only one it clears (see
    /// `clear_leaves_what_imkr_did_not_type_alone`).
    #[test]
    fn clearing_the_input_line_sends_nothing() {
        let log = log_in("clear");
        let mut pane = echoing(&log);
        shows_line(&pane, "");
        let typed = send_into(&mut pane, "/help", false, true, false).unwrap();
        assert_eq!(typed, super::SendDone::Typed);
        shows_line(&pane, "/help");
        let done = send_into(&mut pane, "", true, false, true).unwrap();
        assert_eq!(done, super::SendDone::Cleared(Some("/help".into())));
        shows_line(&pane, "");
        let got = received(&mut pane, &log);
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
        send_into(&mut pane, "/help", false, true, false).unwrap();
        shows_line(&pane, "/help");
        send_into(&mut pane, "neu", true, false, true).unwrap();
        assert!(!received(&mut pane, &log).contains("neu"));
    }

    /// `--clear` must not empty any line it could see,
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
        let done = send_into(&mut pane, "", true, false, true).unwrap();
        assert!(
            matches!(&done, super::SendDone::Kept(why) if why.contains("«halber Satz von Hand»")),
            "{done:?}"
        );
        assert_eq!(received(&mut pane, &log), "", "the program got something");

        // imkr filled it, then a person added to it by hand.
        let log = log_in("clear-touched");
        let mut pane = echoing(&log);
        shows_line(&pane, "");
        send_into(&mut pane, "Apfel", false, true, false).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        pane.note_typed(b" Birne");
        pane.write(b" Birne").unwrap();
        shows_line(&pane, "Apfel Birne");
        let done = send_into(&mut pane, "", true, false, true).unwrap();
        assert!(
            matches!(&done, super::SendDone::Kept(why) if why.contains("by hand")),
            "{done:?}"
        );
        assert_eq!(
            received(&mut pane, &log),
            "Apfel Birne",
            "deleting keys went in"
        );
        assert_eq!(pane.input_line().as_deref(), Some("Apfel Birne"));

        // imkr typed after somebody's text with `--append`: the line holds
        // both, and is no longer imkr's alone.
        let log = log_in("clear-appended");
        let mut pane = echoing(&log);
        shows_line(&pane, "");
        pane.note_typed(b"Kirsche");
        pane.write(b"Kirsche").unwrap();
        shows_line(&pane, "Kirsche");
        send_into(&mut pane, " Pflaume", false, false, false).unwrap();
        shows_line(&pane, "Kirsche Pflaume");
        let done = send_into(&mut pane, "", true, false, true).unwrap();
        assert!(matches!(done, super::SendDone::Kept(_)), "{done:?}");
        assert_eq!(
            received(&mut pane, &log),
            "Kirsche Pflaume",
            "deleting keys went in"
        );
    }

    /// Where imkr cannot see the input line — every shell measured, vim, a
    /// program it does not know — `send` does not type. Unknown is a reason not to: in that case the harm
    /// has no bound (in a shell the Enter runs what stands there).
    ///
    /// Not "there is a message": the program in the pane gets NOTHING.
    #[test]
    fn send_types_nothing_where_it_cannot_see_the_input_line() {
        let log = log_in("unseen");
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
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
                accounts: &std::collections::BTreeMap::default(),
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
        let done = send_into(&mut pane, "/help", true, true, false).unwrap();
        assert!(
            matches!(&done, super::SendDone::Refused(why) if why.contains("cannot see")),
            "{done:?}"
        );
        assert_eq!(received(&mut pane, &log), "", "the program got something");
        // `--clear` cannot help there either: it sees nothing to clear.
        let done = send_into(&mut pane, "", true, false, true).unwrap();
        assert_eq!(done, super::SendDone::Cleared(None));
        assert_eq!(received(&mut pane, &log), "", "the program got something");
        // `--append` is the deliberate way past it, typed as always.
        let done = send_into(&mut pane, "/help", true, false, false).unwrap();
        assert_eq!(done, super::SendDone::Typed);
        assert_eq!(received(&mut pane, &log), "/help\r");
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
        let done = send_into(&mut pane, "ls", true, true, false).unwrap();
        assert!(matches!(done, super::SendDone::Refused(_)), "{done:?}");
        assert_eq!(received(&mut pane, &log), "");
    }

    /// Sessions started for another sit under it, in the order they came,
    /// also when the orchestrator runs on another machine.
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
        let ordered = tree_order(
            items,
            |(m, n, _)| (m.clone(), n.clone()),
            |(_, _, by)| by.clone(),
            |_| false,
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
        let groups = root_hosts(&ordered, |(m, _, _)| m.clone());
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

    /// A keeper that another keeper started heads the tree of its machine
    /// all the same, with its own bees under it; the rest keeps its place.
    #[test]
    fn a_keeper_started_by_a_keeper_is_a_root() {
        // (name, who it works for, a keeper's)
        let items = vec![
            ("laravel-rust", None, true),
            ("laravel-rust-starter", Some("laravel-rust"), true),
            ("bee", Some("laravel-rust"), false),
            ("starter-bee", Some("laravel-rust-starter"), false),
        ];
        let ordered = tree_order(
            items,
            |(name, _, _)| (None, (*name).to_owned()),
            |(_, by, _)| by.map(|by| (None, by.to_owned())),
            |(_, _, keeper)| *keeper,
        );
        let seen: Vec<(&str, usize)> = ordered
            .iter()
            .map(|((name, _, _), depth)| (*name, *depth))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("laravel-rust", 0),
                ("bee", 1),
                ("laravel-rust-starter", 0),
                ("starter-bee", 1),
            ]
        );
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
        let ordered = tree_order(
            items,
            |(name, _)| (None, name.clone()),
            |(_, by)| by.clone().map(|by| (None, by)),
            |_| false,
        );
        let mut names: Vec<String> = ordered.iter().map(|((n, _), _)| n.clone()).collect();
        names.sort();
        assert_eq!(names, vec!["a", "b", "c"]);
        assert!(ordered.iter().all(|(_, depth)| *depth == 0));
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
    fn following_views_start_again_after_a_restart() {
        let argv = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        for (words, line) in [
            (
                &["/home/u/bin/imkr", "question", "ls", "--follow"][..],
                "exec /home/u/bin/imkr question ls --follow",
            ),
            (
                &["/home/u/bin/imkr", "answer", "ls", "--follow"][..],
                "exec /home/u/bin/imkr answer ls --follow",
            ),
            (
                &["imkr", "mail", "--follow", "0"][..],
                "exec imkr mail --follow 0",
            ),
        ] {
            assert_eq!(view_command(&argv(words)).as_deref(), Some(line));
        }
        // What does something, or does not follow, is not started again.
        for words in [
            &["imkr", "question", "ls"][..],
            &["imkr", "question", "add", "--follow"][..],
            &["imkr", "send", "--follow"][..],
            &["vim", "mail", "--follow"][..],
            &["zsh"][..],
        ] {
            assert_eq!(view_command(&argv(words)), None, "{words:?}");
        }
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

        // Twice this is 0 in 16 bits: a margin without room is left out.
        let spacing = Spacing {
            outer_x: 1 << 15,
            outer_y: 1 << 15,
            ..spacing
        };
        let layout = screen_layout(screen, &Bars::default(), &spacing);
        assert_eq!(layout.body, Rect::new(0, 0, 80, 23));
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
    fn long_paths_keep_their_end() {
        assert_eq!(
            shorten("~/Development/beehive", 40),
            "~/Development/beehive"
        );
        assert_eq!(shorten("~/Development/beehive", 8), "…beehive");
        assert_eq!(shorten("~/x", 1), "");
    }
}
