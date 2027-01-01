//! User settings, stored as TOML in `$XDG_CONFIG_HOME/imkr/config.toml`.
//!
//! The server loads them at start. The settings menu changes them live and
//! writes them back right away.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::theme;

pub mod tolerant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    #[default]
    Left,
    Right,
}

/// How the sidebar shows its sections: one under the other, or one at a
/// time behind tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarLayout {
    #[default]
    Stacked,
    Tabs,
}

/// Which sessions the sidebar's session tree shows: every one, one
/// machine's, or the one the user is in with its family, its keeper and
/// its bees as the tree draws them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionsView {
    #[default]
    All,
    Machine,
    Here,
}

impl SessionsView {
    pub const ALL: [SessionsView; 3] =
        [SessionsView::Here, SessionsView::Machine, SessionsView::All];

    /// The next one round: here, machine, all.
    pub fn next(self) -> Self {
        step_in(&Self::ALL, &self, true)
    }

    /// Its word, as the config writes it and the sidebar shows it.
    pub fn word(self) -> &'static str {
        match self {
            SessionsView::All => "all",
            SessionsView::Machine => "machine",
            SessionsView::Here => "here",
        }
    }
}

/// Where the session's name shows after a switch: the middle of the
/// screen, or the middle of its top or bottom third.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BannerAt {
    #[default]
    Middle,
    Top,
    Bottom,
}

impl BannerAt {
    pub fn name(self) -> &'static str {
        match self {
            BannerAt::Middle => "middle",
            BannerAt::Top => "top third",
            BannerAt::Bottom => "bottom third",
        }
    }
}

/// Where a pane's notepad (`Ctrl+B t`) shows: along its right side, as
/// an overlay in its middle, or along its bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotesAt {
    #[default]
    Right,
    Middle,
    Bottom,
}

impl NotesAt {
    pub fn name(self) -> &'static str {
        match self {
            NotesAt::Right => "right",
            NotesAt::Middle => "middle",
            NotesAt::Bottom => "bottom",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WhichKey {
    /// Show the key menu after the prefix.
    pub enabled: bool,
    /// Which bottom corner the menu opens in.
    pub position: Side,
    /// Show the copy-mode keys while in copy mode (`i` there toggles it).
    pub copy_mode: bool,
}

impl Default for WhichKey {
    fn default() -> Self {
        Self {
            enabled: true,
            position: Side::Left,
            copy_mode: true,
        }
    }
}

/// Where a bar element is shown: in a line above or below the panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    Top,
    Bottom,
    Off,
}

impl Placement {
    fn name(self) -> &'static str {
        match self {
            Placement::Top => "top",
            Placement::Bottom => "bottom",
            Placement::Off => "off",
        }
    }
}

/// Where a bar line sits: at the very edge of the screen over its full
/// width, or inside the outer margin like the panes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarEdge {
    #[default]
    Edge,
    Inset,
}

impl BarEdge {
    fn name(self) -> &'static str {
        match self {
            BarEdge::Edge => "edge",
            BarEdge::Inset => "inset",
        }
    }

    fn toggled(self) -> Self {
        match self {
            BarEdge::Edge => BarEdge::Inset,
            BarEdge::Inset => BarEdge::Edge,
        }
    }
}

/// Space around and between the panes, in cells. A cell is about twice as
/// tall as it is wide, so columns and rows are set apart: two columns look
/// like one row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spacing {
    /// Columns left and right of the panes.
    pub outer_x: u16,
    /// Rows above and below the panes.
    pub outer_y: u16,
    /// Columns between panes side by side, and before the sidebar.
    pub gap_x: u16,
    /// Rows between panes one above the other, and between an inset bar
    /// and the panes.
    pub gap_y: u16,
    pub top_bar: BarEdge,
    pub bottom_bar: BarEdge,
}

/// The largest spacing the settings menu steps to, in columns and rows.
const MAX_COLUMNS: u16 = 4;
const MAX_ROWS: u16 = 2;

/// `value` one step up or down, wrapping between 0 and `max`.
fn step_cells(value: u16, max: u16, forward: bool) -> u16 {
    let value = value.min(max);
    if forward {
        if value == max { 0 } else { value + 1 }
    } else if value == 0 {
        max
    } else {
        value - 1
    }
}

/// The elements of the bars around the panes. Elements on the same side
/// share one line: the control bar and the workspace tabs on the left, the
/// path on the right.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bars {
    /// The imkr badge, mode and key hints. Never off, it is the only
    /// sign of the prefix when the which-key menu is off.
    pub control: Placement,
    /// The workspace tabs.
    pub tabs: Placement,
    /// The working directory of the focused pane.
    pub path: Placement,
    /// Whether the plugins that ask for it (`bar = true`) show their
    /// status in the control bar. No placement of its own: it rides along
    /// with the control bar, which is always there.
    pub plugin_status: bool,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            control: Placement::Bottom,
            tabs: Placement::Bottom,
            path: Placement::Bottom,
            plugin_status: true,
        }
    }
}

impl Bars {
    /// Whether anything is shown on `side`.
    pub fn uses(&self, side: Placement) -> bool {
        self.control() == side || self.tabs == side || self.path == side
    }

    /// The control bar's side, bottom if the config says off.
    pub fn control(&self) -> Placement {
        match self.control {
            Placement::Off => Placement::Bottom,
            side => side,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Why these are the defaults instead of what the file says: it is there,
    /// but nothing in it could be used. Such a config is never saved.
    #[serde(skip)]
    pub unread: Option<String>,
    /// `imkr`, `omarchy` to follow the desktop, or an Omarchy theme name.
    pub theme: String,
    pub which_key: WhichKey,
    pub bars: Bars,
    pub spacing: Spacing,
    /// Also read from the old `sidebar = true/false`.
    #[serde(deserialize_with = "sidebar_or_switch")]
    pub sidebar: Sidebar,
    /// How to tell the user that an agent waits or finished while they
    /// looked elsewhere.
    pub notifications: Notifications,
    /// When an agent's account is used up: ask, go on in the next one
    /// (`auto`), or `off`.
    pub account_fallback: AccountFallback,
    /// From how many percent used of its week or its five hours a resting
    /// agent moves to the freest account below that, before it runs out
    ///; 0 = never. `account_fallback` decides as at the limit:
    /// `auto` moves, `ask` names the account, `off` does neither.
    pub account_switch_at: u8,
    /// The user's own commands, in the `Ctrl+B c` menu.
    pub commands: Vec<UserCommand>,
    /// Whether agents are resumed after a restart: typed in and started,
    /// typed in for the user to start with Enter, or not at all.
    pub resume: Resume,
    /// The command that resumes each agent, `{session}` for the session id
    /// its hooks report; over `DEFAULT_RESUME`, an empty one turns an agent
    /// off.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub resume_commands: BTreeMap<String, String>,
    /// What `Ctrl+B k` starts for each agent with accounts, e.g.
    /// `claude = "claude --dangerously-skip-permissions"`; else its name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_commands: BTreeMap<String, String>,
    /// Where `Ctrl+B k` starts an agent: `pane`, the focused one (a pane
    /// beside it when a program runs there), or `window`, a new one. `p` in
    /// its list switches for the time imkr runs.
    pub new_agent_in: String,
    /// The agent `<agent>` stands for in templates and commands.
    pub default_agent: String,
    /// What new worktrees get (copied files, links, commands), see
    /// `worktree::Setup`; a project's `.imkr.toml` adds to it.
    #[serde(skip_serializing_if = "crate::worktree::Setup::is_empty")]
    pub worktree: crate::worktree::Setup,
    /// Push to the phone through ntfy or a webhook, see `push`.
    #[serde(skip_serializing_if = "crate::push::Push::is_default")]
    pub push: crate::push::Push,
    /// The speech-to-text service the apps' microphone sends to, see
    /// `transcribe`; without it the apps have no microphone.
    #[serde(skip_serializing_if = "crate::transcribe::Transcribe::is_default")]
    pub transcribe: crate::transcribe::Transcribe,
    /// Programs to treat as coding agents besides those imkr knows, by the
    /// name they run under, e.g. `my-agent`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_agents: Vec<String>,
    /// Text that means an agent asks something, besides imkr's own
    /// ("Do you want to", "(y/n)" …), for agents without hooks.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub question_phrases: Vec<String>,
    /// Shell commands run when something happens, see `Hook`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<Hook>,
    /// Images from programs, with the kitty graphics protocol, where the
    /// terminal shows them.
    pub images: bool,
    /// Windows move up to fill the gap a closed one leaves, so they are
    /// always numbered 1, 2, 3 …, as tmux's `renumber-windows`. Without
    /// it a window keeps its number for good.
    pub renumber_windows: bool,
    /// Alt+1 … Alt+9 jump to the panes marked with `Ctrl+B m`, without the
    /// prefix. Off leaves those keys to the programs.
    pub marks_on_alt: bool,
    /// Panes find imkr as `tmux`, so programs that drive tmux, like Claude
    /// Code's agent teams, open imkr panes. Off by default: with `$TMUX`
    /// set, programs act as inside tmux.
    pub tmux_shim: bool,
    /// Panes side by side share the border between them, instead of each
    /// drawing its own. Only without gaps between panes.
    pub shared_borders: bool,
    /// Each attached terminal shows its own window, like herdr; off, all
    /// show the same one, like tmux.
    pub own_window_per_client: bool,
    /// After the machine restarted, `imkr` starts again every session that
    /// ran when it went down, not just the one it goes to.
    pub revive_sessions: bool,
    /// The same at boot, without anybody attaching: a systemd user unit
    /// runs `imkr boot run` (`boot::sync`). Each machine's own
    /// (`settings::LOCAL_KEYS`), for servers nobody sits at.
    pub revive_at_boot: bool,
    /// After each agent turn, its repository's state as a commit on
    /// `refs/imkr/checkpoints/…`, to go back to; branch, index and files
    /// stay as they are.
    pub checkpoints: bool,
    /// A session started for somebody (`imkr spawn`, `new --by`) tells
    /// them by message when its agent stops: done, blocked or failed
    ///. A keeper learns that a bee is finished without anybody
    /// nudging it.
    pub tell_keeper: bool,
    /// A bee's done or waiting goes into its keeper's conversation as a
    /// message, as before. Off (the default), it stands only in the
    /// keeper's message pane, and the keeper gets one line with the bees
    /// that stopped: with the user's next prompt, or after
    /// `keeper_digest_after` of rest. Blocked and failed always go in.
    pub keeper_pings_in_chat: bool,
    /// A long message a bee writes to its keeper goes into the keeper's
    /// conversation in full, as before. Off (the default), the full text is
    /// kept in the keeper's folder under `berichte/` and the conversation
    /// gets one line with its beginning and where it lies.
    pub keeper_reports_in_chat: bool,
    /// How long, in seconds, a bee may stand done on its resting keeper's
    /// board before the keeper gets the one line about it.
    pub keeper_digest_after: u64,
    /// How long, in seconds, a bee may wait for a background job of its
    /// own with nothing changing on its screen before its keeper is told
    /// after all: the job itself may hang. 0: never.
    pub keeper_waiting_after: u64,
    /// `imkr` opens the session list when it starts, to pick where to go.
    /// Without it, it goes straight to the session used last.
    pub sessions_on_start: bool,
    /// Shows the session's name in the middle of the screen for a moment
    /// after switching to it.
    pub session_banner: bool,
    /// Where it shows: middle, top or bottom (third).
    pub session_banner_at: BannerAt,
    /// Where a pane's notepad shows: right, middle or bottom.
    pub notes_at: NotesAt,
    /// The terminal's font is a Nerd Font: agent dots use its round
    /// numbered circles instead of the number on its state's colour (`❶`
    /// was a thin box in some fonts), and the sidebar's session tree and
    /// tabs the app's icons.
    pub nerd_font: bool,
    /// Keeps `imkr remote` running: the sessions on a phone, in the app or
    /// a browser.
    pub remote: bool,
    /// Puts what agents here do (waiting, done, failed, account used up, a
    /// contact's message) in AI Brain's shared inbox, through the harness
    /// on this machine. On top of the bell and `[push]`, never
    /// instead; nothing happens without a harness. Ticking a line off
    /// there clears the pane's ✦ here.
    pub brain_inbox: bool,
    /// Where `imkr remote` listens, e.g. `100.64.56.232:4657`; without it on
    /// this machine's Tailscale/NetBird address, else only on 127.0.0.1.
    pub remote_listen: Option<String>,
    /// Where `imkr remote` serves the apps over TLS, e.g. `192.168.1.20` to
    /// let them in from the home Wi-Fi; without it on `remote_listen`'s
    /// address, port 4658. The page stays on plain HTTP at `remote_listen`.
    /// Other people's imkrs (`contacts`) come in there too.
    pub remote_tls_listen: Option<String>,
    /// Serves the page of `imkr remote` over plain HTTP outside this machine
    /// and a VPN too, where anyone on the way can read the login. Off, it
    /// stays on 127.0.0.1 when `remote_listen` is such an address.
    pub remote_plain_page: bool,
    /// This machine's name for you and your other machines, e.g. how they
    /// reach it by ssh (`laptop`). Without it, its hostname, which machines
    /// set up alike may share.
    pub name: Option<String>,
    /// Other machines, as `ssh` knows them, whose sessions the session list
    /// and the sidebar show. Hosts used with `imkr --host` are added by
    /// themselves.
    pub hosts: Vec<String>,
    /// Plugin catalogs for `imkr plugin search` and the marketplace in
    /// `Ctrl+B p`: git repositories (`owner/repo`, a URL, private ones by
    /// ssh) or directories, each a `catalog.toml` or directories of plugins.
    pub plugin_catalogs: Vec<String>,
    /// Whether agents may see and drive this machine's screen through
    /// `imkr screen`: `off`, `ask` (imkr asks here before the
    /// first action, the answer holds half an hour) or `on`. Off by
    /// default, and a local setting: it never travels with
    /// `settings sync`, so a machine you sit at keeps its own answer.
    pub computer_use: crate::screen::ComputerUse,
    /// Which screen `imkr screen` means without `--monitor`, e.g. a
    /// headless one made for agents (`hyprctl output create headless
    /// AGENT`), so the real screen may be off. Without it the focused
    /// screen. Local like `computer_use`: the names are this machine's.
    ///
    /// Not a row in the settings menu, deliberately. Its choices are
    /// whatever screens exist right now, so the menu would have to ask
    /// the compositor on every frame — and on a machine with no screens
    /// at all (a build runner) the row would have one value and do
    /// nothing when pressed, which reads as broken.
    /// `imkr screen status` says which screen is used and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_use_monitor: Option<String>,
}

/// A shell command run in the background when `on` happens: an agent
/// becomes `blocked`, `done`, `working` or `idle`, a pane opens
/// (`pane-opened`) or closes (`pane-closed`), another window is shown
/// (`window`), a terminal attaches or detaches (`attach`, `detach`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hook {
    pub on: String,
    /// Run with `sh -c`, with `IMKR_EVENT`, `IMKR_SESSION` and, for a pane,
    /// `IMKR_HOOK_PANE`, `IMKR_HOOK_PROGRAM`, `IMKR_HOOK_STATE` and
    /// `IMKR_HOOK_WINDOW` set.
    pub run: String,
}

/// The events a `Hook` can be `on`.
pub const HOOK_EVENTS: &[&str] = &[
    "blocked",
    "failed",
    "done",
    "working",
    "idle",
    "pane-opened",
    "pane-closed",
    "window",
    "attach",
    "detach",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resume {
    /// Typed in and started.
    #[default]
    Auto,
    /// Typed in, Enter is the user's.
    Ask,
    Off,
}

/// How agents pick up their conversation again: by the session id their
/// hooks report (Claude Code, Codex), else the last one in the directory.
pub const DEFAULT_RESUME: &[(&str, &str)] = &[
    ("claude", "claude --resume {session}"),
    ("codex", "codex resume {session}"),
    ("opencode", "opencode --continue"),
    ("aider", "aider --restore-chat-history"),
    ("goose", "goose session --resume"),
    ("cursor-agent", "cursor-agent resume"),
    ("pi", "pi --session {session}"),
];

impl Config {
    /// The resume command of every agent: the defaults with the user's own
    /// over them, empty ones left out. One that starts with the agent's
    /// name starts it the way `agent_commands` does instead: a
    /// `codex --yolo` came back as plain `codex resume …` after a restart
    /// and asked for every command again.
    pub fn resume_commands(&self) -> BTreeMap<String, String> {
        let mut all: BTreeMap<String, String> = DEFAULT_RESUME
            .iter()
            .map(|(agent, command)| ((*agent).to_owned(), (*command).to_owned()))
            .collect();
        all.extend(self.resume_commands.clone());
        all.retain(|_, command| !command.trim().is_empty());
        for (agent, command) in &mut all {
            let start = self.agent_command(agent);
            if start != *agent && command.split_whitespace().next() == Some(agent.as_str()) {
                let rest = command.trim_start()[agent.len()..].to_owned();
                *command = format!("{start}{rest}");
            }
        }
        all
    }

    /// The command that starts `tool` in a new window (`Ctrl+B k`).
    pub fn agent_command(&self, tool: &str) -> String {
        self.agent_commands
            .get(tool)
            .filter(|command| !command.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| tool.to_owned())
    }

    /// `command` with its agent placeholders filled in: `<claude>`
    /// becomes `agent_command("claude")`, `<agent>` the `default_agent`'s,
    /// and `<claude@work>` that started in the account `claude:work`
    /// through `imkr` (the path to run it by). Placeholders for programs
    /// that are no agent stay as they are.
    pub fn expand_agents(&self, command: &str, imkr: &str) -> String {
        let mut out = String::new();
        let mut rest = command;
        while let Some(start) = rest.find('<') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let filled = after.find('>').and_then(|end| {
                let filled = self.placeholder(&after[..end], imkr)?;
                Some((filled, end))
            });
            if let Some((filled, end)) = filled {
                out.push_str(&filled);
                rest = &after[end + 1..];
            } else {
                out.push('<');
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }

    /// What one placeholder (without `<>`) stands for, `None` if it is none.
    fn placeholder(&self, inner: &str, imkr: &str) -> Option<String> {
        let (name, account) = match inner.split_once('@') {
            Some((name, account)) => (name, Some(account)),
            None => (inner, None),
        };
        let word = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        if !word(name) || account.is_some_and(|a| !word(a)) {
            return None;
        }
        let tool = if name == "agent" {
            self.default_agent.as_str()
        } else {
            name
        };
        if !(crate::agent::is_agent(tool) || self.agent_commands.contains_key(tool)) {
            return None;
        }
        let command = self.agent_command(tool);
        Some(match account {
            Some(account) => format!(
                "{} account run {} -- {command}",
                crate::client::sh_quote(imkr),
                crate::client::sh_quote(&format!("{tool}:{account}")),
            ),
            None => command,
        })
    }

    /// Hooks on events there are none of, e.g. misspelt, as a note.
    pub fn hook_problems(&self) -> Option<String> {
        let unknown: Vec<&str> = self
            .hooks
            .iter()
            .map(|hook| hook.on.as_str())
            .filter(|on| !HOOK_EVENTS.contains(on))
            .collect();
        (!unknown.is_empty()).then(|| {
            format!(
                "hooks on unknown events: {} (known: {})",
                unknown.join(", "),
                HOOK_EVENTS.join(", ")
            )
        })
    }
}

/// A command of the user's, e.g. lazygit, started from the `Ctrl+B c` menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserCommand {
    pub key: char,
    pub name: String,
    /// Run with `sh -c` in the focused pane's directory.
    pub command: String,
    /// In a floating pane, or else split off the focused one.
    #[serde(default = "yes")]
    pub float: bool,
}

fn yes() -> bool {
    true
}

/// What happens when an agent's account is used up, see `account`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountFallback {
    /// Say so, with the freest account, and switch on a key.
    #[default]
    Ask,
    /// Go on in the freest account right away.
    Auto,
    Off,
}

impl AccountFallback {
    /// In the order the settings menu and `Ctrl+B s U` step through, as
    /// `screen::ComputerUse::ALL` does for the screen: one order, so the
    /// key and the menu never disagree about what comes next.
    pub const ALL: [AccountFallback; 3] = [
        AccountFallback::Off,
        AccountFallback::Ask,
        AccountFallback::Auto,
    ];

    pub fn word(self) -> &'static str {
        match self {
            AccountFallback::Ask => "ask",
            AccountFallback::Auto => "auto",
            AccountFallback::Off => "off",
        }
    }

    /// What `imkr account ls` says happens when an account runs out —
    /// for *this* setting, naming it.
    ///
    /// That line once promised the fallback as a plain fact, on a
    /// machine where the setting was `ask` and therefore nothing ever
    /// switched by itself. The keeper read it, saw an agent stand at a
    /// full account, and concluded the fallback was broken; it was
    /// switched off. A line that describes one mode while another is set
    /// does not just fail to help, it sends people looking in the wrong
    /// place — so the mode is named here, and `ask` says outright that
    /// nothing moves on its own.
    pub fn explained(self) -> String {
        let freest = "by what it has used (`imkr account usage`)";
        // Written on one line each on purpose: a `\`-continued literal
        // keeps the indentation of the next line inside the text, and
        // that showed up as a gap in the middle of a sentence.
        match self {
            AccountFallback::Off => format!(
                "a used up account is left alone (account_fallback = off): nothing switches by itself. Ctrl+B s C moves the focused agent to the freest account — {freest}, else to the next in this order; {CHOOSE_ACCOUNT}."
            ),
            AccountFallback::Ask => format!(
                "when an account runs out, imkr says which one is freest and waits (account_fallback = ask): Ctrl+B s C moves the agent there, {CHOOSE_ACCOUNT}. It does NOT switch by itself. Freest {freest}, else the next in this order."
            ),
            // Only here is the restart worth saying: nowhere else does
            // imkr do it unasked. For off and ask it stands where it is
            // needed, in the receipt of `account switch`.
            AccountFallback::Auto => format!(
                "when an account runs out, imkr moves the agent to the freest of these by itself (account_fallback = auto) — {freest}, else the next in this order. A switch RESTARTS the agent in its own conversation; one that has nothing saved yet is left alone instead."
            ),
        }
    }
}

/// Where a used up account is told, the freest is only a suggestion:
/// this is the way to the others. `Ctrl+B s c` lists every account
/// with what it has used, and Enter restarts the focused agent there in
/// its own conversation, or says why it cannot.
pub const CHOOSE_ACCOUNT: &str = "Ctrl+B s c to choose another account";

/// `Config::account_switch_at` unless set: AI Brain leaves an account
/// out as a fallback from 98 %, so 95 % leaves an agent the room to
/// finish a turn after its move.
pub const SWITCH_AT_DEFAULT: u8 = 95;

/// The thresholds the settings menu steps through, 0 = off.
pub const SWITCH_AT_STEPS: [u8; 5] = [0, 80, 90, 95, 98];

/// `Config::account_switch_at` as the settings menu shows it.
pub fn switch_at_word(at: u8) -> String {
    if at == 0 {
        "off".to_owned()
    } else {
        format!("{at} %")
    }
}

/// What `imkr account ls` says about the threshold: where it is
/// set, what it does, and that `account_fallback` decides here too — the
/// keeper looked for a 95 % threshold the user knew of and found it
/// nowhere, because there was none yet. Named with its key, so nobody has
/// to search again.
pub fn switch_at_explained(at: u8, fallback: AccountFallback) -> String {
    if at == 0 {
        return "before the limit: nothing (account_switch_at = 0 in config.toml, settings \"Account nearly used up\"). New bees and keepers start in the freest account.".to_owned();
    }
    let does = match fallback {
        AccountFallback::Auto => "moves it by itself",
        AccountFallback::Ask => {
            "names the account for Ctrl+B s C, it does NOT move it (account_fallback = ask)"
        }
        AccountFallback::Off => "does nothing, as account_fallback = off",
    };
    format!(
        "before the limit (account_switch_at = {at} in config.toml, settings \"Account nearly used up\"): when the account of a resting agent (idle or done, never working or asking) reaches {at} % of its week or five hours, imkr {does} — to the freest account below {at} % in every window, same conversation; with none below, it stays and imkr says so once. New bees and keepers (imkr spawn, imkr keeper without --account) start in the freest account below {at} %."
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Notifications {
    /// A desktop notification through `notify-send`.
    #[default]
    System,
    /// OSC 9, which terminals like Ghostty and `WezTerm` turn into one.
    Terminal,
    Off,
}

/// The sidebar with workspaces and agents, like the rail in TUIOS.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sidebar {
    pub enabled: bool,
    pub side: Side,
    /// The file tree of the focused pane's project.
    pub files: bool,
    /// Its sections one under the other, or behind tabs.
    pub layout: SidebarLayout,
    /// Its width in columns, border included, from `sidebar::MIN_WIDTH`
    /// to `sidebar::MAX_WIDTH`. Dragging its edge or `Ctrl+B e` with
    /// Ctrl/Alt ←→ changes it without touching this file, see
    /// `persist::SidebarWidth`.
    pub width: u16,
    /// Every session in its session tree, one machine's, or only the one
    /// the user is in with its family. `a` in the sidebar or a click on its
    /// heading changes it without touching this file, see
    /// `persist::SidebarSessions`.
    pub sessions: SessionsView,
    /// The session tree in its short form: a window of one pane on one
    /// line, `1 ✢ claude`. By default every window has a line of its own
    /// with its panes under it, as the app draws it.
    pub compact: bool,
}

/// `[sidebar]` as a table, or `sidebar = false` as imkr wrote it before the
/// sidebar had more than one setting.
fn sidebar_or_switch<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Sidebar, D::Error> {
    struct Either;
    impl<'de> serde::de::Visitor<'de> for Either {
        type Value = Sidebar;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a [sidebar] table, or true or false")
        }
        fn visit_bool<E>(self, enabled: bool) -> Result<Sidebar, E> {
            Ok(Sidebar {
                enabled,
                ..Sidebar::default()
            })
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Sidebar, A::Error> {
            Sidebar::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_any(Either)
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            enabled: true,
            side: Side::Right,
            files: true,
            layout: SidebarLayout::Stacked,
            width: crate::sidebar::DEFAULT_WIDTH,
            sessions: SessionsView::All,
            compact: false,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            unread: None,
            theme: theme::default_name(),
            which_key: WhichKey::default(),
            bars: Bars::default(),
            spacing: Spacing::default(),
            sidebar: Sidebar::default(),
            notifications: Notifications::default(),
            account_fallback: AccountFallback::default(),
            account_switch_at: SWITCH_AT_DEFAULT,
            commands: vec![UserCommand {
                key: 'g',
                name: "lazygit".into(),
                command: "lazygit".into(),
                float: true,
            }],
            hooks: Vec::new(),
            extra_agents: Vec::new(),
            question_phrases: Vec::new(),
            resume: Resume::default(),
            resume_commands: BTreeMap::new(),
            agent_commands: BTreeMap::new(),
            new_agent_in: "pane".into(),
            default_agent: "claude".into(),
            push: crate::push::Push::default(),
            transcribe: crate::transcribe::Transcribe::default(),
            worktree: crate::worktree::Setup::default(),
            images: true,
            renumber_windows: false,
            marks_on_alt: true,
            tmux_shim: false,
            shared_borders: false,
            own_window_per_client: true,
            revive_sessions: true,
            revive_at_boot: false,
            checkpoints: false,
            tell_keeper: true,
            keeper_pings_in_chat: false,
            keeper_reports_in_chat: false,
            keeper_digest_after: 600,
            keeper_waiting_after: 1800,
            sessions_on_start: false,
            session_banner: true,
            session_banner_at: BannerAt::Middle,
            notes_at: NotesAt::Right,
            nerd_font: false,
            remote: false,
            brain_inbox: true,
            remote_listen: None,
            remote_tls_listen: None,
            remote_plain_page: false,
            name: None,
            hosts: Vec::new(),
            plugin_catalogs: Vec::new(),
            computer_use: crate::screen::ComputerUse::Off,
            computer_use_monitor: None,
        }
    }
}

impl Config {
    /// Parses a config file. Missing keys take their default.
    pub fn parse(text: &str) -> Result<Self> {
        Ok(toml::from_str(text)?)
    }

    /// Loads the config file. A missing file means all defaults. A setting
    /// that cannot be used is left out on its own, every other one applies
    /// (`tolerant`); what was left out comes back alongside, one line each
    /// with file and line. Outside the server it is also said on stderr,
    /// once per state of the file, so no command runs on defaults unsaid.
    pub fn load() -> (Self, Option<String>) {
        let path = match path() {
            Ok(path) => path,
            Err(e) => return (Self::default(), Some(format!("{e:#}"))),
        };
        Self::load_from(&path)
    }

    fn load_from(path: &Path) -> (Self, Option<String>) {
        let (text, config, problems) = match read(path) {
            Ok(None) => return (Self::default(), None),
            Ok(Some(text)) => {
                let (config, problems) = tolerant::parse(&text);
                (text, config, problems)
            }
            Err(e) => {
                let why = format!("{e:#}");
                let said = format!("{why}; {}", tolerant::ALL_DEFAULTS);
                if !QUIET.load(std::sync::atomic::Ordering::Relaxed) {
                    tolerant::report_once(path, &why, std::slice::from_ref(&said));
                }
                let config = Self {
                    unread: Some(why),
                    ..Self::default()
                };
                return (config, Some(said));
            }
        };
        if problems.is_empty() {
            return (config, None);
        }
        let file = path.display().to_string();
        let lines: Vec<String> = problems.iter().map(|p| p.describe(&file)).collect();
        if !QUIET.load(std::sync::atomic::Ordering::Relaxed) {
            tolerant::report_once(path, &text, &lines);
        }
        (config, Some(lines.join("\n")))
    }

    /// Writes the config file. Not over one that could not be used when this
    /// was loaded, or cannot be now: the user's settings in it would be lost
    /// to the defaults (#2077).
    pub fn save(&self) -> Result<PathBuf> {
        let path = path()?;
        self.save_to(&path)?;
        Ok(path)
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(why) = &self.unread {
            bail!("{why}; repair it, then reload the config");
        }
        let before = read(path)?.unwrap_or_default();
        if let Some(why) = tolerant::parse(&before).0.unread {
            bail!("{}: {why}; repair it first", path.display());
        }
        // One with a bad line in it has settings too.
        let said = before.parse::<toml::Table>().ok();
        let Some(said) = said.filter(|said| said.is_empty() || begun_anew(&before)) else {
            return replace(path, &toml::to_string_pretty(self)?);
        };
        let mut all = toml::Table::try_from(self)?;
        let usual = toml::Table::try_from(Config::default())?;
        all.retain(|key, value| said.contains_key(key) || usual.get(key) != Some(value));
        replace(path, &format!("{ANEW}\n{}", toml::to_string_pretty(&all)?))
    }
}

/// First line of a config saved where there was none, or nothing in it. It
/// says only what was set since: with every default in it, the next sync took
/// them all for settings changed here and put them on the other machine, whose
/// own ones were lost (#2093). Goes with that sync.
const ANEW: &str =
    "# Begun anew by imkr: what is not set here was not taken out, a settings sync brings it back.";

/// How `ANEW` begins, in every version: all that counts of it.
const ANEW_BEGINS: &str = "# Begun anew by imkr";

/// Whether what the config `text` leaves out was never in it, see `ANEW`.
/// The user may have written comments of their own above that line; below the
/// first setting it may be part of a value.
pub fn begun_anew(text: &str) -> bool {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .take_while(|line| line.is_empty() || line.starts_with('#'))
        .any(|line| line.starts_with(ANEW_BEGINS))
}

/// Writes the settings file at `path` through a new one beside it: a crash on
/// the way leaves the old one, never an empty one, which reads like a config
/// whose settings were all taken out (#2093). A link into the user's dotfiles
/// stays a link, and the file keeps its mode, owner and group. One that may not be
/// written is an error, as the rename alone would not ask; one that may, in a
/// folder that may not, is written as it stands.
pub fn replace(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    replace_file(path, text).with_context(|| format!("failed to write {}", path.display()))
}

fn replace_file(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::ErrorKind;

    let target = fs::canonicalize(path).unwrap_or_else(|_| match fs::read_link(path) {
        // A link to a file that is not there yet.
        Ok(to) => path.parent().unwrap_or(path).join(to),
        Err(_) => path.to_path_buf(),
    });
    let old = match fs::OpenOptions::new().write(true).open(&target) {
        Ok(file) => Some(file.metadata()?),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    // Nothing to put a file in the place of, such as /dev/null.
    if old.as_ref().is_some_and(|m| !m.is_file()) {
        return fs::write(&target, text);
    }
    match replace_beside(&target, old.as_ref(), text) {
        // Mounted by itself, into a container say, it cannot be replaced, nor
        // can it in a folder of somebody else's.
        Err(e)
            if old.is_some()
                && matches!(
                    e.kind(),
                    ErrorKind::ResourceBusy
                        | ErrorKind::PermissionDenied
                        | ErrorKind::ReadOnlyFilesystem
                ) =>
        {
            fs::write(&target, text)
        }
        written => written,
    }
}

/// Puts a new file with `text` in the place of `target`, which was `old`.
fn replace_beside(target: &Path, old: Option<&fs::Metadata>, text: &str) -> std::io::Result<()> {
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};

    let name = target.file_name().unwrap_or_default().to_string_lossy();
    // Never into a file that is there: every session writes the same config,
    // and one cut off may have left its own.
    let (part, mut file) = (0..100)
        .map(|n| target.with_file_name(format!(".{name}.{}-{n}.part", std::process::id())))
        .find_map(|part| {
            let opened = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(if old.is_some() { 0o600 } else { 0o666 })
                .open(&part);
            match opened {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => None,
                opened => Some(opened.map(|file| (part, file))),
            }
        })
        .unwrap_or_else(|| Err(ErrorKind::AlreadyExists.into()))?;
    let written = (|| {
        if let Some(old) = old {
            // Only root may give it back; anyone else writes into the old one.
            if file.metadata()?.uid() != old.uid() {
                fchown(&file, Some(old.uid()), None)?;
            }
            let same_group =
                file.metadata()?.gid() == old.gid() || fchown(&file, None, Some(old.gid())).is_ok();
            // What the old group might read is not for another one.
            let mode = old.mode() & if same_group { 0o777 } else { 0o700 };
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&part, target)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

/// The text of the config file at `path`, `None` if there is none. One that
/// is there but cannot be read is an error, not a config without settings.
pub fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        read => read
            .map(Some)
            .with_context(|| format!("could not read {}", path.display())),
    }
}

/// Set in the server: it shows what `Config::load` left out in its own
/// note, and its stderr is a log nobody reads, so the stamp that
/// `tolerant::report_once` keeps stays for a command somebody sees.
static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The server's one line about what `Config::load` left out: the first
/// problem, and how many more `imkr settings check` lists.
pub fn note(problems: &str) -> String {
    let mut lines = problems.lines();
    let first = lines.next().unwrap_or_default();
    match lines.count() {
        0 => format!("config: {first}"),
        more => format!("config: {first} (+{more} more: imkr settings check)"),
    }
}

/// For the server: `Config::load` says nothing on stderr.
pub fn quiet() {
    QUIET.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// `$IMKR_CONFIG` if set, otherwise `imkr/config.toml` in
/// `$XDG_CONFIG_HOME`, or in `~/.config` without it.
pub fn path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("IMKR_CONFIG") {
        return Ok(PathBuf::from(path));
    }
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".config"),
    };
    Ok(base.join("imkr").join("config.toml"))
}

/// One line in the settings menu. `step` moves to the next value, or the
/// previous one when `forward` is false.
pub struct Setting {
    pub name: &'static str,
    pub value: fn(&Config) -> String,
    pub step: fn(&mut Config, bool),
}

/// bottom → top → off → bottom, or without off for elements that must stay.
fn step_placement(p: Placement, allow_off: bool, forward: bool) -> Placement {
    let order: &[Placement] = if allow_off {
        &[Placement::Bottom, Placement::Top, Placement::Off]
    } else {
        &[Placement::Bottom, Placement::Top]
    };
    step_in(order, &p, forward)
}

/// The item after (or before) `current` in `items`, wrapping around. The
/// first item when `current` is not among them.
pub(crate) fn step_in<T: Clone + PartialEq>(items: &[T], current: &T, forward: bool) -> T {
    let len = items.len();
    let next = match items.iter().position(|item| item == current) {
        Some(i) if forward => (i + 1) % len,
        Some(i) => (i + len - 1) % len,
        None => 0,
    };
    items[next].clone()
}

pub const SETTINGS: &[Setting] = &[
    Setting {
        name: "Theme",
        value: |c| match c.theme.as_str() {
            theme::FOLLOW => match theme::omarchy_current() {
                Some(name) => format!("omarchy: {name}"),
                None => theme::FOLLOW.to_owned(),
            },
            name => name.to_owned(),
        },
        step: |c, forward| c.theme = step_in(&theme::available(), &c.theme, forward),
    },
    Setting {
        name: "Sidebar",
        value: |c| if c.sidebar.enabled { "on" } else { "off" }.to_owned(),
        step: |c, _| c.sidebar.enabled = !c.sidebar.enabled,
    },
    Setting {
        name: "Sidebar files",
        value: |c| if c.sidebar.files { "on" } else { "off" }.to_owned(),
        step: |c, _| c.sidebar.files = !c.sidebar.files,
    },
    Setting {
        name: "Sidebar side",
        value: |c| {
            match c.sidebar.side {
                Side::Left => "left",
                Side::Right => "right",
            }
            .to_owned()
        },
        step: |c, _| {
            c.sidebar.side = match c.sidebar.side {
                Side::Left => Side::Right,
                Side::Right => Side::Left,
            }
        },
    },
    Setting {
        name: "Sidebar layout",
        value: |c| {
            match c.sidebar.layout {
                SidebarLayout::Stacked => "stacked",
                SidebarLayout::Tabs => "tabs",
            }
            .to_owned()
        },
        step: |c, _| {
            c.sidebar.layout = match c.sidebar.layout {
                SidebarLayout::Stacked => SidebarLayout::Tabs,
                SidebarLayout::Tabs => SidebarLayout::Stacked,
            }
        },
    },
    Setting {
        name: "Sidebar sessions",
        value: |c| c.sidebar.sessions.word().to_owned(),
        step: |c, forward| {
            c.sidebar.sessions = step_in(&SessionsView::ALL, &c.sidebar.sessions, forward);
        },
    },
    Setting {
        name: "Sidebar compact",
        value: |c| if c.sidebar.compact { "on" } else { "off" }.to_owned(),
        step: |c, _| c.sidebar.compact = !c.sidebar.compact,
    },
    Setting {
        name: "Agents may use this screen",
        value: |c| c.computer_use.word().to_owned(),
        step: |c, forward| {
            c.computer_use = step_in(&crate::screen::ComputerUse::ALL, &c.computer_use, forward);
        },
    },
    Setting {
        name: "Account used up: switch to the freest",
        value: |c| c.account_fallback.word().to_owned(),
        step: |c, forward| {
            c.account_fallback = step_in(&AccountFallback::ALL, &c.account_fallback, forward);
        },
    },
    Setting {
        name: "Account nearly used up: switch before, from",
        value: |c| switch_at_word(c.account_switch_at),
        step: |c, forward| {
            c.account_switch_at = step_in(&SWITCH_AT_STEPS, &c.account_switch_at, forward);
        },
    },
    Setting {
        name: "Notifications",
        value: |c| {
            match c.notifications {
                Notifications::System => "system",
                Notifications::Terminal => "terminal",
                Notifications::Off => "off",
            }
            .to_owned()
        },
        step: |c, forward| {
            c.notifications = step_in(
                &[
                    Notifications::System,
                    Notifications::Terminal,
                    Notifications::Off,
                ],
                &c.notifications,
                forward,
            );
        },
    },
    Setting {
        name: "Resume agents after a restart",
        value: |c| {
            match c.resume {
                Resume::Auto => "start them",
                Resume::Ask => "type, Enter starts",
                Resume::Off => "off",
            }
            .to_owned()
        },
        step: |c, forward| {
            c.resume = step_in(
                &[Resume::Auto, Resume::Ask, Resume::Off],
                &c.resume,
                forward,
            );
        },
    },
    Setting {
        name: "Shared pane borders",
        value: |c| if c.shared_borders { "on" } else { "off" }.to_owned(),
        step: |c, _| c.shared_borders = !c.shared_borders,
    },
    Setting {
        name: "Remote control for phones (imkr remote)",
        value: |c| if c.remote { "on" } else { "off" }.to_owned(),
        step: |c, _| c.remote = !c.remote,
    },
    Setting {
        name: "Restart all sessions after a reboot",
        value: |c| if c.revive_sessions { "on" } else { "off" }.to_owned(),
        step: |c, _| c.revive_sessions = !c.revive_sessions,
    },
    Setting {
        name: "Restart sessions at boot, without a client",
        value: |c| crate::boot::shown(c.revive_at_boot),
        step: |c, _| c.revive_at_boot = !c.revive_at_boot,
    },
    Setting {
        name: "Own window per attached terminal",
        value: |c| if c.own_window_per_client { "on" } else { "off" }.to_owned(),
        step: |c, _| c.own_window_per_client = !c.own_window_per_client,
    },
    Setting {
        name: "imkr events in AI Brain's inbox",
        value: |c| if c.brain_inbox { "on" } else { "off" }.to_owned(),
        step: |c, _| c.brain_inbox = !c.brain_inbox,
    },
    Setting {
        name: "Git checkpoint after each agent turn",
        value: |c| if c.checkpoints { "on" } else { "off" }.to_owned(),
        step: |c, _| c.checkpoints = !c.checkpoints,
    },
    Setting {
        name: "Tell the keeper when a bee stops",
        value: |c| if c.tell_keeper { "on" } else { "off" }.to_owned(),
        step: |c, _| c.tell_keeper = !c.tell_keeper,
    },
    Setting {
        name: "Bee done/waiting into the keeper's chat",
        value: |c| if c.keeper_pings_in_chat { "on" } else { "off" }.to_owned(),
        step: |c, _| c.keeper_pings_in_chat = !c.keeper_pings_in_chat,
    },
    Setting {
        name: "Bee reports in full into the keeper's chat",
        value: |c| {
            if c.keeper_reports_in_chat {
                "on"
            } else {
                "off"
            }
            .to_owned()
        },
        step: |c, _| c.keeper_reports_in_chat = !c.keeper_reports_in_chat,
    },
    Setting {
        name: "tmux for agent teams (new panes)",
        value: |c| if c.tmux_shim { "on" } else { "off" }.to_owned(),
        step: |c, _| c.tmux_shim = !c.tmux_shim,
    },
    Setting {
        name: "Marks on Alt+1-9",
        value: |c| if c.marks_on_alt { "on" } else { "off" }.to_owned(),
        step: |c, _| c.marks_on_alt = !c.marks_on_alt,
    },
    Setting {
        name: "Renumber windows",
        value: |c| if c.renumber_windows { "on" } else { "off" }.to_owned(),
        step: |c, _| c.renumber_windows = !c.renumber_windows,
    },
    Setting {
        name: "Session list on start",
        value: |c| if c.sessions_on_start { "on" } else { "off" }.to_owned(),
        step: |c, _| c.sessions_on_start = !c.sessions_on_start,
    },
    Setting {
        name: "Session name on switch",
        value: |c| if c.session_banner { "on" } else { "off" }.to_owned(),
        step: |c, _| c.session_banner = !c.session_banner,
    },
    Setting {
        name: "Session name position",
        value: |c| c.session_banner_at.name().to_owned(),
        step: |c, forward| {
            const ALL: [BannerAt; 3] = [BannerAt::Top, BannerAt::Middle, BannerAt::Bottom];
            let i = ALL
                .iter()
                .position(|a| *a == c.session_banner_at)
                .unwrap_or(1);
            let next = if forward { i + 1 } else { i + ALL.len() - 1 };
            c.session_banner_at = ALL[next % ALL.len()];
        },
    },
    Setting {
        name: "Notepad at",
        value: |c| c.notes_at.name().to_owned(),
        step: |c, forward| {
            const ALL: [NotesAt; 3] = [NotesAt::Right, NotesAt::Middle, NotesAt::Bottom];
            let i = ALL.iter().position(|a| *a == c.notes_at).unwrap_or(0);
            let next = if forward { i + 1 } else { i + ALL.len() - 1 };
            c.notes_at = ALL[next % ALL.len()];
        },
    },
    Setting {
        name: "Nerd Font",
        value: |c| if c.nerd_font { "on" } else { "off" }.to_owned(),
        step: |c, _| c.nerd_font = !c.nerd_font,
    },
    Setting {
        name: "Images",
        value: |c| if c.images { "on" } else { "off" }.to_owned(),
        step: |c, _| c.images = !c.images,
    },
    Setting {
        name: "Which-key menu",
        value: |c| if c.which_key.enabled { "on" } else { "off" }.to_owned(),
        step: |c, _| c.which_key.enabled = !c.which_key.enabled,
    },
    Setting {
        name: "Copy-mode keys",
        value: |c| if c.which_key.copy_mode { "on" } else { "off" }.to_owned(),
        step: |c, _| c.which_key.copy_mode = !c.which_key.copy_mode,
    },
    Setting {
        name: "Which-key position",
        value: |c| {
            match c.which_key.position {
                Side::Left => "left",
                Side::Right => "right",
            }
            .to_owned()
        },
        step: |c, _| {
            c.which_key.position = match c.which_key.position {
                Side::Left => Side::Right,
                Side::Right => Side::Left,
            }
        },
    },
    Setting {
        name: "Control bar",
        value: |c| c.bars.control().name().to_owned(),
        step: |c, forward| c.bars.control = step_placement(c.bars.control(), false, forward),
    },
    Setting {
        name: "Window tabs",
        value: |c| c.bars.tabs.name().to_owned(),
        step: |c, forward| c.bars.tabs = step_placement(c.bars.tabs, true, forward),
    },
    Setting {
        name: "Path",
        value: |c| c.bars.path.name().to_owned(),
        step: |c, forward| c.bars.path = step_placement(c.bars.path, true, forward),
    },
    Setting {
        name: "Plugin status in the bar",
        value: |c| if c.bars.plugin_status { "on" } else { "off" }.to_owned(),
        step: |c, _| c.bars.plugin_status = !c.bars.plugin_status,
    },
    Setting {
        name: "Outer margin ↔",
        value: |c| format!("{} col", c.spacing.outer_x),
        step: |c, forward| c.spacing.outer_x = step_cells(c.spacing.outer_x, MAX_COLUMNS, forward),
    },
    Setting {
        name: "Outer margin ↕",
        value: |c| format!("{} row", c.spacing.outer_y),
        step: |c, forward| c.spacing.outer_y = step_cells(c.spacing.outer_y, MAX_ROWS, forward),
    },
    Setting {
        name: "Gap side by side",
        value: |c| format!("{} col", c.spacing.gap_x),
        step: |c, forward| c.spacing.gap_x = step_cells(c.spacing.gap_x, MAX_COLUMNS, forward),
    },
    Setting {
        name: "Gap above/below",
        value: |c| format!("{} row", c.spacing.gap_y),
        step: |c, forward| c.spacing.gap_y = step_cells(c.spacing.gap_y, MAX_ROWS, forward),
    },
    Setting {
        name: "Top bar",
        value: |c| c.spacing.top_bar.name().to_owned(),
        step: |c, _| c.spacing.top_bar = c.spacing.top_bar.toggled(),
    },
    Setting {
        name: "Bottom bar",
        value: |c| c.spacing.bottom_bar.name().to_owned(),
        step: |c, _| c.spacing.bottom_bar = c.spacing.bottom_bar.toggled(),
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    /// #2077: the next change in the settings menu wrote the defaults over
    /// a file that only could not be read.
    #[test]
    fn a_config_that_could_not_be_used_is_never_written_over() {
        let dir = crate::testdir::root().join("config-unread");
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        quiet();
        // None yet: the defaults, and they may be saved.
        let (good, said) = Config::load_from(&path);
        assert_eq!((&good.unread, said), (&None, None));
        good.save_to(&path).unwrap();
        let whole = fs::read(&path).unwrap();

        let too_many = (0..80).fold(String::new(), |all, n| all + &format!("x{n} = = 1\n"));
        for broken in [b"name = \"B\xfcro\"\n".as_slice(), too_many.as_bytes()] {
            fs::write(&path, broken).unwrap();
            let (config, said) = Config::load_from(&path);
            assert!(config.unread.is_some());
            let said = said.unwrap();
            assert!(said.contains(tolerant::ALL_DEFAULTS), "{said}");
            // Neither these defaults nor settings loaded before.
            assert!(config.save_to(&path).is_err());
            assert!(good.save_to(&path).is_err());
            assert_eq!(fs::read(&path).unwrap(), broken);
            // Repaired, but not loaded again yet.
            fs::write(&path, &whole).unwrap();
            assert!(config.save_to(&path).is_err());
            assert_eq!(fs::read(&path).unwrap(), whole);
        }
        // One bad line is left out by itself, the rest is known and saved.
        fs::write(&path, "name = \"x\"\nbroken = = 1\n").unwrap();
        let (config, said) = Config::load_from(&path);
        assert!(said.is_some());
        config.save_to(&path).unwrap();
        // Those at their default too: that may be what the user set.
        let saved = fs::read_to_string(&path).unwrap();
        assert!(
            !begun_anew(&saved) && saved.contains("nerd_font"),
            "{saved}"
        );
    }

    /// #2093: cut off before it was written, the config was empty after a
    /// crash at the wrong moment.
    #[test]
    fn a_config_is_replaced_whole_and_stays_what_it_was() {
        use std::io::Read;
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = crate::testdir::root().join("config-replaced");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("dotfiles")).unwrap();
        let (path, kept) = (dir.join("config.toml"), dir.join("dotfiles/imkr.toml"));
        symlink("dotfiles/imkr.toml", &path).unwrap();
        // The link's file is not there yet.
        replace(&path, "theme = \"old\"\n").unwrap();
        fs::set_permissions(&kept, fs::Permissions::from_mode(0o640)).unwrap();

        // Whoever has the old file open still has all of it.
        let mut open = fs::File::open(&path).unwrap();
        Config::default().save_to(&path).unwrap();
        let mut old = String::new();
        open.read_to_string(&mut old).unwrap();
        assert_eq!(old, "theme = \"old\"\n");
        assert!(fs::read_to_string(&kept).unwrap().len() > old.len());
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        let mode = fs::metadata(&kept).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);

        // Not over one that is not to be written, nor into what somebody
        // else put at the name of the new one.
        let guarded = dir.join("guarded.toml");
        fs::write(&guarded, "theme = \"mine\"\n").unwrap();
        fs::set_permissions(&guarded, fs::Permissions::from_mode(0o444)).unwrap();
        let root = fs::OpenOptions::new().write(true).open(&guarded).is_ok();
        assert!(root || replace(&guarded, "x").is_err());
        let trap = dir.join(format!(".new.toml.{}-0.part", std::process::id()));
        symlink(&kept, &trap).unwrap();
        let before = fs::read(&kept).unwrap();
        replace(&dir.join("new.toml"), "theme = \"new\"\n").unwrap();
        assert_eq!(fs::read(&kept).unwrap(), before);
        fs::remove_file(trap).unwrap();
        // A device stays one; root would lose it for good if not.
        if !root {
            replace(Path::new("/dev/null"), "x").unwrap();
        }
        assert!(replace(&dir, "x").is_err());
        for folder in [&dir, &dir.join("dotfiles")] {
            let left = fs::read_dir(folder).unwrap().flatten();
            let left: Vec<_> = left
                .map(|e| e.file_name().into_string().unwrap())
                .filter(|name| name.contains(".part"))
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// #2093: in a container or in somebody else's dotfiles the file may be
    /// writable and its folder not; no setting could be saved there.
    #[test]
    fn a_config_is_written_in_a_folder_that_is_not() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = crate::testdir::root().join("config-folder-guarded");
        let folder = dir.join("dotfiles");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&folder).unwrap();
        let (kept, link) = (folder.join("imkr.toml"), dir.join("config.toml"));
        fs::write(&kept, "theme = \"old\"\n").unwrap();
        symlink(&kept, &link).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        let root = fs::write(folder.join("probe"), "").is_ok();

        let written = [(&kept, "a = 1\n"), (&link, "a = 2\n")].map(|(path, text)| {
            let done = replace(path, text).map_err(|e| format!("{e:#}"));
            (done, fs::read_to_string(&kept).unwrap() == text)
        });
        let new = replace(&folder.join("new.toml"), "a = 3\n");
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(written, [(Ok(()), true), (Ok(()), true)]);
        assert!(root || new.is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    /// #2093: one setting saved over an emptied config made it one of nothing
    /// but defaults, which the next sync put on the other machine.
    #[test]
    fn a_config_begun_anew_says_only_what_was_set() {
        let dir = crate::testdir::root().join("config-anew");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let keys = || {
            let text = fs::read_to_string(&path).unwrap();
            let table: toml::Table = text.parse().unwrap();
            (begun_anew(&text), table.keys().cloned().collect::<Vec<_>>())
        };
        for nothing in [None, Some(""), Some("# only a note\n")] {
            let _ = fs::remove_file(&path);
            if let Some(text) = nothing {
                fs::write(&path, text).unwrap();
            }
            let mut config = Config::default();
            let usual = config.nerd_font;
            config.nerd_font = !usual;
            config.save_to(&path).unwrap();
            assert_eq!(keys(), (true, vec!["nerd_font".to_owned()]), "{nothing:?}");
            // Set back it is still a choice of the user.
            config.nerd_font = usual;
            config.save_to(&path).unwrap();
            assert_eq!(keys(), (true, vec!["nerd_font".to_owned()]), "{nothing:?}");
        }
        // With comments of the user's own above it, or said in other words.
        assert!(ANEW.starts_with(ANEW_BEGINS));
        for own in ["# mine\n", "\n", "\u{feff}", "#\n\r\n  # mine\n\n  "] {
            fs::write(&path, format!("{own}{ANEW}\nmarks_on_alt = true\n")).unwrap();
            let mut config = Config::load_from(&path).0;
            config.nerd_font = !Config::default().nerd_font;
            config.save_to(&path).unwrap();
            let both = ["marks_on_alt", "nerd_font"].map(str::to_owned).to_vec();
            assert_eq!(keys(), (true, both), "{own:?}");
        }
        assert!(begun_anew("# Begun anew by imkr.\nscroll = 5\n"));
        // Said further down it may be part of a value.
        assert!(!begun_anew(&format!("name = \"\"\"\n{ANEW}\n\"\"\"\n")));
        // One with settings in it is written in full, as ever.
        fs::write(&path, "nerd_font = true\n").unwrap();
        Config::default().save_to(&path).unwrap();
        let (anew, all) = keys();
        assert!(!anew && all.len() > 20, "{all:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resuming_keeps_the_options_agents_start_with() {
        let config = Config::parse(
            "[agent_commands]\ncodex = \"codex --yolo\"\n\
             claude = \"claude --dangerously-skip-permissions\"\n\
             [resume_commands]\naider = \"aider --restore-chat-history\"\n\
             goose = \"my-goose --resume\"\n",
        )
        .unwrap();
        let resume = config.resume_commands();
        assert_eq!(resume["codex"], "codex --yolo resume {session}");
        assert_eq!(
            resume["claude"],
            "claude --dangerously-skip-permissions --resume {session}"
        );
        // Without options of its own, or by another program: as it is.
        assert_eq!(resume["aider"], "aider --restore-chat-history");
        assert_eq!(resume["goose"], "my-goose --resume");
        assert_eq!(
            Config::default().resume_commands()["codex"],
            "codex resume {session}"
        );
    }

    #[test]
    fn agent_placeholders_are_filled_in() {
        let config = Config::parse(
            "default_agent = \"codex\"\n[agent_commands]\nclaude = \"claude --dangerously-skip-permissions\"\n",
        )
        .unwrap();
        let x = |c: &str| config.expand_agents(c, "/bin/imkr");
        assert_eq!(x("<claude>"), "claude --dangerously-skip-permissions");
        assert_eq!(
            x("<claude> -p 'fix it'"),
            "claude --dangerously-skip-permissions -p 'fix it'"
        );
        assert_eq!(x("<agent>"), "codex");
        assert_eq!(
            x("<claude@work>"),
            "/bin/imkr account run claude:work -- claude --dangerously-skip-permissions"
        );
        assert_eq!(x("sort <in> out"), "sort <in> out");
        assert_eq!(x("a < b"), "a < b");
        assert_eq!(x("claude"), "claude");
    }

    #[test]
    fn agent_commands_default_to_the_agent() {
        assert_eq!(Config::default().agent_command("codex"), "codex");
        assert_eq!(Config::default().new_agent_in, "pane");
        assert_eq!(
            Config::parse("new_agent_in = \"window\"\n")
                .unwrap()
                .new_agent_in,
            "window"
        );
        let config = Config::parse(
            "[agent_commands]\nclaude = \"claude --dangerously-skip-permissions\"\ncodex = \"\"\n",
        )
        .unwrap();
        assert_eq!(
            config.agent_command("claude"),
            "claude --dangerously-skip-permissions"
        );
        assert_eq!(config.agent_command("codex"), "codex");
    }

    #[test]
    fn spacing_defaults_to_none_and_parses() {
        assert_eq!(Config::default().spacing, Spacing::default());
        let config =
            Config::parse("[spacing]\nouter_x = 2\ngap_y = 1\nbottom_bar = \"inset\"\n").unwrap();
        assert_eq!(config.spacing.outer_x, 2);
        assert_eq!(config.spacing.gap_y, 1);
        assert_eq!(config.spacing.bottom_bar, BarEdge::Inset);
        assert_eq!(config.spacing.top_bar, BarEdge::Edge);
    }

    #[test]
    fn spacing_steps_wrap_around() {
        assert_eq!(step_cells(0, 2, true), 1);
        assert_eq!(step_cells(2, 2, true), 0);
        assert_eq!(step_cells(0, 2, false), 2);
    }

    #[test]
    fn hooks_come_from_the_config() {
        let config: Config = toml::from_str(
            "[[hooks]]\non = \"blocked\"\nrun = \"notify-send waiting\"\n\n[[hooks]]\non = \"blockd\"\nrun = \"true\"\n",
        )
        .unwrap();
        assert_eq!(config.hooks.len(), 2);
        assert_eq!(config.hooks[0].run, "notify-send waiting");
        assert!(config.hook_problems().unwrap().contains("blockd"));
        assert!(Config::default().hook_problems().is_none());
        // No empty `hooks = []` in a saved config.
        assert!(
            !toml::to_string_pretty(&Config::default())
                .unwrap()
                .contains("hooks")
        );
    }

    #[test]
    fn commands_come_from_the_config() {
        let config = Config::parse(
            "[[commands]]\nkey = \"t\"\nname = \"btop\"\ncommand = \"btop\"\nfloat = false\n",
        )
        .unwrap();
        assert_eq!(config.commands.len(), 1);
        assert_eq!(config.commands[0].key, 't');
        assert!(!config.commands[0].float);
        assert_eq!(Config::default().commands[0].name, "lazygit");
    }

    #[test]
    fn empty_file_means_defaults() {
        let config = Config::parse("").unwrap();
        assert_eq!(config, Config::default());
        assert!(config.which_key.enabled);
        assert_eq!(config.which_key.position, Side::Left);
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let config = Config::parse("[which_key]\nposition = \"right\"\n").unwrap();
        assert_eq!(config.which_key.position, Side::Right);
        assert!(config.which_key.enabled);
    }

    #[test]
    fn the_server_note_names_the_first_problem_and_counts_the_rest() {
        assert_eq!(note("c:1: a; b"), "config: c:1: a; b");
        assert_eq!(
            note("c:1: a; b\nc:2: x; y\nc:3: z; w"),
            "config: c:1: a; b (+2 more: imkr settings check)"
        );
    }

    #[test]
    fn invalid_value_is_an_error() {
        assert!(Config::parse("[which_key]\nposition = \"middle\"\n").is_err());
    }

    #[test]
    fn round_trips_through_toml() {
        let mut config = Config::default();
        for setting in SETTINGS {
            (setting.step)(&mut config, true);
        }
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(Config::parse(&text).unwrap(), config);
        assert!(text.contains("position = \"right\""));
    }

    #[test]
    fn cycling_comes_back_to_the_start() {
        for setting in SETTINGS {
            let mut config = Config::default();
            let before = (setting.value)(&config);
            (setting.step)(&mut config, true);
            assert_ne!((setting.value)(&config), before, "{}", setting.name);
            let mut steps = 1;
            while (setting.value)(&config) != before {
                (setting.step)(&mut config, true);
                steps += 1;
                assert!(steps <= 50, "{} never comes back", setting.name);
            }
        }
    }

    /// Messages that tell somebody where to change a setting name the
    /// row in the menu. Renaming the row without the message leaves a
    /// pointer to something that is not there — and nobody notices,
    /// because the message only shows when the answer is already no.
    #[test]
    fn messages_that_name_a_settings_row_name_one_that_exists() {
        // Only the rows actually quoted somewhere are checked: the point
        // is that every quote matches a row, not that every row is quoted.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/cli");
        let mut cli = String::new();
        for file in std::fs::read_dir(dir).unwrap() {
            cli += &std::fs::read_to_string(file.unwrap().path()).unwrap();
        }
        assert!(cli.contains("settings menu: "), "no quote found in {dir}");
        for quoted in cli.match_indices("settings menu: ").map(|(i, _)| {
            let rest = &cli[i + "settings menu: ".len()..];
            let rest = rest.trim_start_matches(['\\', '"']);
            rest.split(['\\', '"'])
                .next()
                .unwrap_or_default()
                .to_owned()
        }) {
            assert!(
                SETTINGS.iter().any(|s| s.name == quoted),
                "a message points at a settings row {quoted:?} that does not exist"
            );
        }
    }

    /// The sidebar's sections stay one under the other unless the config
    /// or the settings row asks for tabs; both write the same value.
    #[test]
    fn the_sidebar_layout_is_stacked_until_tabs_are_chosen() {
        assert_eq!(Config::default().sidebar.layout, SidebarLayout::Stacked);
        let config = Config::parse("[sidebar]\nlayout = \"tabs\"\n").unwrap();
        assert_eq!(config.sidebar.layout, SidebarLayout::Tabs);
        assert!(config.sidebar.enabled, "the rest keeps its defaults");
        assert!(Config::parse("[sidebar]\nlayout = \"tiles\"\n").is_err());
        let row = SETTINGS
            .iter()
            .find(|s| s.name == "Sidebar layout")
            .unwrap();
        let mut config = Config::default();
        assert_eq!((row.value)(&config), "stacked");
        (row.step)(&mut config, true);
        assert_eq!(config.sidebar.layout, SidebarLayout::Tabs);
        assert_eq!((row.value)(&config), "tabs");
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(saved.contains("layout = \"tabs\""), "{saved}");
        assert_eq!(
            Config::parse(&saved).unwrap().sidebar.layout,
            SidebarLayout::Tabs
        );
    }

    /// The session tree draws every window on a line of its own, as the
    /// app does, unless the config or the settings row asks for the
    /// compact tree; both write the same value.
    #[test]
    fn the_session_tree_is_the_apps_until_compact_is_chosen() {
        assert!(!Config::default().sidebar.compact);
        let config = Config::parse("[sidebar]\ncompact = true\n").unwrap();
        assert!(config.sidebar.compact);
        assert!(config.sidebar.enabled, "the rest keeps its defaults");
        let row = SETTINGS
            .iter()
            .find(|s| s.name == "Sidebar compact")
            .unwrap();
        let mut config = Config::default();
        assert_eq!((row.value)(&config), "off");
        (row.step)(&mut config, true);
        assert!(config.sidebar.compact);
        assert_eq!((row.value)(&config), "on");
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(saved.contains("compact = true"), "{saved}");
        assert!(Config::parse(&saved).unwrap().sidebar.compact);
    }

    /// The session tree shows every session unless the config or the
    /// settings row says "here"; both write the same value.
    #[test]
    fn the_sidebar_shows_all_sessions_until_here_is_chosen() {
        assert_eq!(Config::default().sidebar.sessions, SessionsView::All);
        let config = Config::parse("[sidebar]\nsessions = \"here\"\n").unwrap();
        assert_eq!(config.sidebar.sessions, SessionsView::Here);
        assert_eq!(config.sidebar.layout, SidebarLayout::Stacked);
        assert!(Config::parse("[sidebar]\nsessions = \"mine\"\n").is_err());
        let row = SETTINGS
            .iter()
            .find(|s| s.name == "Sidebar sessions")
            .unwrap();
        let mut config = Config::default();
        assert_eq!((row.value)(&config), "all");
        (row.step)(&mut config, true);
        assert_eq!((row.value)(&config), "here");
        (row.step)(&mut config, true);
        assert_eq!((row.value)(&config), "machine");
        (row.step)(&mut config, false);
        assert_eq!((row.value)(&config), "here");
        assert_eq!(
            Config::parse("[sidebar]\nsessions = \"machine\"\n")
                .unwrap()
                .sidebar
                .sessions,
            SessionsView::Machine
        );
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(saved.contains("sessions = \"here\""), "{saved}");
        assert_eq!(
            Config::parse(&saved).unwrap().sidebar.sessions,
            SessionsView::Here
        );
    }

    #[test]
    fn stepping_back_undoes_stepping_forward() {
        for setting in SETTINGS {
            let mut config = Config::default();
            let before = (setting.value)(&config);
            (setting.step)(&mut config, true);
            (setting.step)(&mut config, false);
            assert_eq!((setting.value)(&config), before, "{}", setting.name);
        }
    }

    /// `Ctrl+B s e` writes the config file, and `Config::save` writes
    /// the whole config — so the question is whether anything else gets
    /// lost on the way. Everything imkr knows survives,
    /// `computer_use` among the keys that stay on this machine
    /// (`settings::LOCAL_KEYS`): the switch changes one value and
    /// nothing else.
    #[test]
    fn stepping_computer_use_keeps_the_rest_of_the_config() {
        let text = "\
theme = \"catppuccin\"
default_agent = \"codex\"
nerd_font = true
images = false
name = \"workstation\"
hosts = [\"laptop\", \"desktop\"]
plugin_catalogs = [\"imkr/plugins\"]
remote = true
remote_listen = \"100.64.0.1:4657\"
computer_use = \"off\"
computer_use_monitor = \"AGENT\"
extra_agents = [\"pi\"]

[sidebar]
enabled = false
width = 30

[bars]
tabs = \"top\"

[which_key]
position = \"right\"

[push]
ntfy = \"https://ntfy.sh/imkr\"

[agent_commands]
claude = \"claude --resume\"

[[commands]]
key = \"g\"
name = \"lazygit\"
command = \"lazygit\"

[[hooks]]
on = \"blocked\"
run = \"notify-send blocked\"
";
        let before = Config::parse(text).unwrap();
        let mut after = before.clone();
        after.computer_use = step_in(&crate::screen::ComputerUse::ALL, &after.computer_use, true);
        // What `Config::save` would write, read back as imkr reads it.
        let written = Config::parse(&toml::to_string_pretty(&after).unwrap()).unwrap();
        assert_eq!(written.computer_use, crate::screen::ComputerUse::Ask);
        let mut back = written;
        back.computer_use = before.computer_use;
        assert_eq!(back, before);
    }

    /// All three modes, not just the one set here. The line that was
    /// once wrong described `auto` while this machine stood on
    /// `ask` — a test that only checks the current setting is blind to
    /// exactly that.
    #[test]
    fn account_ls_describes_every_fallback_mode_truthfully() {
        for mode in AccountFallback::ALL {
            let text = mode.explained();
            // Each line says which setting it is talking about, so that
            // the reader can see there is one at all.
            assert!(
                text.contains(&format!("account_fallback = {}", mode.word())),
                "{mode:?} does not name its setting: {text}"
            );
            // And how the freest one is picked, in every mode.
            assert!(text.contains("imkr account usage"), "{mode:?}: {text}");
            assert!(text.contains("in this order"), "{mode:?}: {text}");
        }
        // Only `auto` may claim that imkr moves an agent on its own.
        let by_itself = |mode: AccountFallback| mode.explained().contains("by itself");
        assert!(by_itself(AccountFallback::Auto));
        // off and ask must say the opposite, and say it plainly.
        for quiet in [AccountFallback::Off, AccountFallback::Ask] {
            let text = quiet.explained();
            assert!(
                text.contains("nothing switches by itself") || text.contains("does NOT switch"),
                "{quiet:?} must say that nothing moves on its own: {text}"
            );
            assert!(
                text.contains("Ctrl+B s C"),
                "{quiet:?} must say what to press instead: {text}"
            );
            // The freest is a suggestion; the way to the others is said
            // in the same breath.
            assert!(
                text.contains(CHOOSE_ACCOUNT),
                "{quiet:?} must say how to choose another account: {text}"
            );
        }
        // The restart belongs where imkr does it unasked, and nowhere
        // else: in the other modes a human presses the key and reads the
        // receipt of `account switch`.
        assert!(AccountFallback::Auto.explained().contains("RESTARTS"));
        for quiet in [AccountFallback::Off, AccountFallback::Ask] {
            assert!(
                !quiet.explained().contains("RESTARTS"),
                "{quiet:?} should not talk about restarting"
            );
        }
        // Nothing may promise the fallback as a plain fact any more:
        // that was the sentence the keeper believed.
        for mode in AccountFallback::ALL {
            assert!(
                !mode.explained().contains("falls back to the freest"),
                "{mode:?} still promises the fallback without its condition"
            );
        }
    }

    /// The hotkey `Ctrl+B s U` and the settings menu step the same three
    /// values in the same order, and saving from the key keeps the
    /// rest of the config — the key writes the whole file, as every switch
    /// in imkr does.
    #[test]
    fn account_ls_says_where_the_threshold_is_and_what_it_does() {
        let auto = switch_at_explained(95, AccountFallback::Auto);
        assert!(auto.contains("account_switch_at = 95"), "{auto}");
        assert!(auto.contains("95 %") && auto.contains("moves it by itself"));
        // Under ask nothing moves on its own, and it says so.
        let ask = switch_at_explained(95, AccountFallback::Ask);
        assert!(ask.contains("does NOT move") && !ask.contains("by itself"));
        assert!(switch_at_explained(0, AccountFallback::Auto).contains("nothing"));
    }

    #[test]
    fn the_switch_ahead_threshold_is_95_and_steps_to_off() {
        let config = Config::parse("theme = \"catppuccin\"\n").unwrap();
        assert_eq!(config.account_switch_at, 95);
        let setting = SETTINGS
            .iter()
            .find(|s| s.name.starts_with("Account nearly used up"))
            .unwrap();
        assert_eq!((setting.value)(&config), "95 %");
        let mut config = config;
        (setting.step)(&mut config, true);
        assert_eq!(config.account_switch_at, 98);
        (setting.step)(&mut config, true);
        assert_eq!((setting.value)(&config), "off");
        let written = Config::parse(&toml::to_string_pretty(&config).unwrap()).unwrap();
        assert_eq!(written.account_switch_at, 0);
    }

    #[test]
    fn account_fallback_steps_the_same_way_for_key_and_menu() {
        let text = "theme = \"catppuccin\"
account_fallback = \"off\"
hosts = [\"laptop\"]

[agent_commands]
claude = \"claude --resume\"
";
        let before = Config::parse(text).unwrap();
        assert_eq!(before.account_fallback, AccountFallback::Off);
        let setting = SETTINGS
            .iter()
            .find(|s| s.name == "Account used up: switch to the freest")
            .unwrap();
        let (mut key, mut menu) = (before.clone(), before.clone());
        for expected in [
            AccountFallback::Ask,
            AccountFallback::Auto,
            AccountFallback::Off,
        ] {
            // As `App::step_account_fallback` steps it.
            key.account_fallback = step_in(&AccountFallback::ALL, &key.account_fallback, true);
            (setting.step)(&mut menu, true);
            assert_eq!(key.account_fallback, expected);
            assert_eq!(menu.account_fallback, expected);
            assert_eq!((setting.value)(&menu), expected.word());
        }
        // What the key saves, read back as imkr reads it: only the one
        // value differs.
        key.account_fallback = AccountFallback::Auto;
        let written = Config::parse(&toml::to_string_pretty(&key).unwrap()).unwrap();
        assert_eq!(written.account_fallback, AccountFallback::Auto);
        let mut back = written;
        back.account_fallback = before.account_fallback;
        assert_eq!(back, before);
    }

    #[test]
    fn control_bar_is_never_off() {
        let mut config = Config::parse("[bars]\ncontrol = \"off\"\n").unwrap();
        assert_eq!(config.bars.control(), Placement::Bottom);
        let setting = SETTINGS.iter().find(|s| s.name == "Control bar").unwrap();
        for _ in 0..4 {
            (setting.step)(&mut config, true);
            assert_ne!(config.bars.control, Placement::Off);
        }
    }

    #[test]
    fn bars_tell_which_sides_are_used() {
        let config = Config::parse("[bars]\ntabs = \"top\"\npath = \"off\"\n").unwrap();
        assert!(config.bars.uses(Placement::Top));
        assert!(config.bars.uses(Placement::Bottom));
        let config =
            Config::parse("[bars]\ncontrol = \"top\"\ntabs = \"top\"\npath = \"top\"\n").unwrap();
        assert!(!config.bars.uses(Placement::Bottom));
    }
}
