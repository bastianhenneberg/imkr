//! The sidebar, like the rail in TUIOS and herdr's sidebar: every workspace
//! with what its agents are doing, every session on every machine as a
//! tree with its windows and panes (as the app draws it), and the git
//! branch of the focused pane and the files of its project. Rows are
//! clickable.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use crate::agent::AgentState;
use crate::config::SessionsView;
use crate::filetree::Entry;
use crate::layout::PaneId;
use crate::protocol::SESSION_ORDER;
use crate::theme;

/// The fewest cells the heading's view word is cut to, `…` included,
/// before it gives way: three letters of a machine's name still tell it.
const VIEW_WORD_MIN: usize = 4;

/// The sidebar's width, border included, unless the config's
/// `[sidebar] width` or the user's dragging says otherwise.
pub const DEFAULT_WIDTH: u16 = 38;
/// The narrowest and widest the sidebar can be set to. It is never wider
/// than the panes beside it either, see `App::areas`.
pub const MIN_WIDTH: u16 = 20;
pub const MAX_WIDTH: u16 = 80;

/// `width` within `MIN_WIDTH` and `MAX_WIDTH`.
pub fn clamp_width(width: u16) -> u16 {
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

pub struct WorkspaceRow {
    pub number: u8,
    /// The project: the directory name of the workspace's focused pane.
    pub name: String,
    pub active: bool,
    /// The state that needs attention most among its agents.
    pub state: Option<AgentState>,
    pub agents: usize,
}

/// A plugin or popup in the sidebar.
pub struct PopupRow {
    pub title: String,
    pub shown: bool,
    /// Its program runs, shown or not.
    pub running: bool,
    /// A plugin, as opposed to a popup opened by hand.
    pub plugin: bool,
    /// Its key, e.g. `^B p p`.
    pub key: Option<String>,
    /// What its status command last printed.
    pub status: Vec<String>,
    /// The state of an agent running in it, `None` without one.
    pub state: Option<AgentState>,
    /// A plugin file that could not be read: its row says why.
    pub broken: bool,
}

/// A session in the sidebar, here or on another machine.
pub struct SessionRow {
    /// The machine, `None` for this one.
    pub host: Option<String>,
    /// The machine as the user sees it, e.g. `⇄ workstation` or
    /// `⌂ omarchy`; `None` for the one they sit at when that is this one.
    pub machine: Option<String>,
    pub name: String,
    pub current: bool,
    /// A dot per agent: its state and its window, see `agent_dots`.
    pub dots: Vec<(AgentState, Option<u8>)>,
    /// Why the host's sessions are unknown; the row is then about the host.
    pub problem: Option<String>,
    /// Last seen on a machine that is off now: shown, but not to go to.
    pub offline: bool,
    /// Not running, but it can come back: stopped or closed.
    pub dormant: bool,
    /// Who had it started, as `by laptop:imker/0` — only when that
    /// session is not right above it in the list.
    pub by: Option<String>,
    /// How far under its orchestrator it sits: 0 for a session of its
    /// own, 1 and more for one started for another.
    pub depth: usize,
    /// Its own machine, when that is not the one of the group it sits in:
    /// a worker under an orchestrator on another machine.
    pub elsewhere: Option<String>,
    /// A keeper's session: ⚑ in front of its name.
    pub keeper: bool,
    /// Marked "later at the computer": ◷ in front of its name.
    pub later: bool,
    /// Its open questions to the user: `?N` before its name.
    pub questions: usize,
    /// Its panes, window by window, under it in the tree.
    pub panes: Vec<PaneLeaf>,
}

/// A pane of a session, under it in the sidebar's tree.
pub struct PaneLeaf {
    pub pane: PaneId,
    pub window: u8,
    /// Its window's name, else its directory's.
    pub window_name: String,
    /// The program in it, e.g. `claude`, or the shell.
    pub program: String,
    /// Its agent's state, `None` for a pane without an agent.
    pub state: Option<AgentState>,
    /// How long its agent has been in this state.
    pub since: Duration,
    /// What its agent says it does (its terminal title), shown under it.
    pub title: String,
    /// Its agent's model and context (`opus 5.5 · 300k`), shown under it
    /// while it is this session's focused pane.
    pub meta: String,
    /// This session's focused pane.
    pub focused: bool,
}

pub struct Data {
    pub workspaces: Vec<WorkspaceRow>,
    /// Every session, this one included, grouped by machine, each one
    /// started for another right after it (`SessionRow::depth`), with its
    /// panes: drawn as a tree.
    pub sessions: Vec<SessionRow>,
    /// The popups, shown only when there are any.
    pub popups: Vec<PopupRow>,
    pub branch: Option<String>,
    /// Changed files in the focused pane's repository, as `git status`
    /// shows them: two status letters and the path from the repository root.
    pub changes: Vec<Change>,
    /// The file tree: the root's name and what is shown of it.
    pub files: Option<(String, Vec<Entry>)>,
    /// Devices with `imkr remote` of this machine open, and the pane each
    /// shows as a terminal. Shown only when there are any.
    pub phones: Vec<(String, Option<String>)>,
    /// The open tab, with the sections behind tabs; `None` for them one
    /// under the other.
    pub tab: Option<Tab>,
    /// The terminal's font is a Nerd Font (`Config::nerd_font`): the
    /// session tree and the tab bar draw the app's icons, see `Icons`.
    pub nerd_font: bool,
    /// `[sidebar] compact`: a window of one pane is that pane's line, as
    /// the tree was drawn before; else every window has a line of its own
    /// with its panes under it, as the app draws it.
    pub compact: bool,
    /// The sidebar's width, border included, as it is drawn.
    pub width: u16,
    /// Every session in the tree, one machine's, or the one the user is in
    /// with its family (`family`); but for every session a line for what
    /// waits elsewhere.
    pub view: SessionsView,
    /// The machine view "machine" shows, by its label (`SessionRow::machine`):
    /// `None` for the user's session's, see `shown_machine`.
    pub machine: Option<String>,
}

/// The columns inside the sidebar's border: what its rows are laid out
/// for, as `draw` does.
fn inner_width(data: &Data) -> u16 {
    data.width.saturating_sub(2)
}

/// What the session tree and the tab bar mark things with: plain
/// characters, or with a Nerd Font the icons the app draws, its Material
/// Symbols as Nerd Fonts carry them (`md-*`). Each icon is followed by a
/// space: Ghostty and foot draw one up to two cells wide over it.
struct Icons {
    /// A session that is neither a keeper's nor started for another:
    /// Material's "terminal", `md-console`.
    session: &'static str,
    /// A keeper's session: Material's "hive", `md-hexagon_multiple_outline`.
    keeper: &'static str,
    /// A session started for another, a keeper's bee: `md-bee`.
    bee: &'static str,
    /// Marked "later at the computer": Material's "schedule",
    /// `md-clock_outline`.
    later: &'static str,
    /// In front of a window's number: Material's `web_asset`,
    /// `md-application_outline`.
    window: &'static str,
    /// A pane without an agent: the app's prompt, `md-console_line`.
    shell: &'static str,
    /// A session's open questions: Material's `contact_support`, the
    /// app's, `md-comment_question`.
    questions: &'static str,
}

impl Icons {
    fn new(nerd: bool) -> Self {
        if nerd {
            Icons {
                session: "\u{F018D}",
                keeper: "\u{F10F2}",
                bee: "\u{F0FA1}",
                later: "\u{F0150}",
                window: "\u{F0614}",
                shell: "\u{F07B7}",
                questions: "\u{F0817}",
            }
        } else {
            Icons {
                session: "",
                keeper: crate::keeper::MARK,
                bee: "",
                later: crate::protocol::LATER_MARK,
                window: "",
                shell: "$",
                questions: "?",
            }
        }
    }

    /// `icon` and the space after it, nothing for no icon.
    fn spaced(icon: &str) -> String {
        if icon.is_empty() {
            String::new()
        } else {
            format!("{icon} ")
        }
    }
}

/// A section of the sidebar, as a tab when they are shown one at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Windows,
    /// Plugins and the popups opened by hand: not a window's, they show
    /// over any.
    Plugins,
    Sessions,
    Git,
    Files,
}

impl Tab {
    /// Its name on the tab bar: short, so that all fit into the sidebar.
    pub fn label(self) -> &'static str {
        match self {
            Tab::Windows => "Win",
            Tab::Plugins => "Plug",
            Tab::Sessions => "Sess",
            Tab::Git => "Git",
            Tab::Files => "Files",
        }
    }

    /// Its icon on the tab bar with a Nerd Font: the app's window for
    /// windows (`md-application_outline`), a puzzle piece for plugins
    /// (`md-puzzle`), its terminal for sessions (`md-console`),
    /// `md-source_branch` and `md-folder_outline`.
    fn icon(self) -> &'static str {
        match self {
            Tab::Windows => "\u{F0614}",
            // `md-puzzle`.
            Tab::Plugins => "\u{F0431}",
            Tab::Sessions => "\u{F018D}",
            Tab::Git => "\u{F062C}",
            Tab::Files => "\u{F0256}",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub status: String,
    pub path: String,
}

/// At most this many changed files are listed, the rest as a count.
const MAX_CHANGES: usize = 12;

/// What a click on a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Workspace(u8),
    /// The session at this index in `Data::sessions`.
    Session(usize),
    /// The popup at this index in `Data::popups`.
    Popup(usize),
    /// A pane of the session at this index in `Data::sessions`, another
    /// than this one.
    SessionPane(usize, PaneId),
    /// A window of the session at this index in `Data::sessions`, another
    /// than this one: goes to the pane given, its first agent's or else its
    /// first, as the app opens a window. Its own target, so that the
    /// window's line and its pane's are two rows to select.
    SessionWindow(usize, PaneId),
    Pane(PaneId),
    /// The changed file at this index in `Data::changes`.
    Change(usize),
    /// A tab of the tab bar.
    Tab(Tab),
    /// The file tree's entry at this index.
    File(usize),
    /// This session's questions and answers: its `?N`, opened in a
    /// dialog over the window.
    Questions,
    /// The questions of the session at this index in `Data::sessions`: a
    /// click on its `?N`, the rest of its row goes there.
    SessionQuestions(usize),
    /// The session tree's heading: switches between the one the user is
    /// in with its family, its machine's and every session.
    SessionsView,
    /// A machine's line in the tree: shows only the sessions of the
    /// machine of the session at this index in `Data::sessions`.
    Machine(usize),
    /// The line saying what waits outside the sessions shown: goes to the
    /// next session that does (`next_waiting`).
    NextWaiting,
}

/// The order agents are listed in: those that need the user first.
pub fn urgency(state: AgentState) -> u8 {
    match state {
        AgentState::Blocked => 0,
        AgentState::Failed => 1,
        AgentState::Done => 2,
        AgentState::Working => 3,
        AgentState::Background => 4,
        AgentState::Idle => 5,
    }
}

/// Whether the terminal's font is a Nerd Font, see `Config::nerd_font`.
static NERD_FONT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_nerd_font(on: bool) {
    NERD_FONT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// A dot per agent in its state's colour with the number of its window
/// inside, waiting first: `❶ ❷` is window 1 working and window 2 waiting,
/// two dots with one number are two agents in that window. Quiet ones are
/// dim; past window 10, or without a known window, the number follows a
/// plain dot. The sidebar and `Ctrl+B S` both show them.
pub fn agent_dots(dots: &[(AgentState, Option<u8>)]) -> Vec<(Style, String)> {
    dots_in(dots, NERD_FONT.load(std::sync::atomic::Ordering::Relaxed))
}

/// `agent_dots` for a font that is (`nerd`) or is not a Nerd Font. Tests
/// call this rather than flip `NERD_FONT`: the flag is the process's, and
/// a test running beside one that had it on saw Nerd Font circles where it
/// expected ❶.
fn dots_in(dots: &[(AgentState, Option<u8>)], nerd: bool) -> Vec<(Style, String)> {
    let dim = Style::new().fg(theme::current().muted);
    let mut drawn = Vec::new();
    for &(state, window) in dots {
        let style = match state {
            AgentState::Idle => dim,
            state => state_style(state),
        };
        let dot = match window {
            // Nerd Font `md-numeric_N_circle`, drawn round for one cell;
            // each is followed by its outline, hence two apart.
            Some(n @ 1..=9) if nerd => {
                char::from_u32(0xF0CA0 + 2 * (u32::from(n) - 1)).map(String::from)
            }
            // Without one the number on its state's colour, a chip:
            // dingbat circled digits (❶) are thin boxes in some fonts.
            Some(n @ 1..=10) if !nerd => {
                drawn.push((number_chip(style), n.to_string()));
                drawn.push((Style::new(), " ".to_owned()));
                continue;
            }
            _ => None,
        };
        let dot = dot.unwrap_or_else(|| match window {
            Some(n) => format!("●{n}"),
            None => "●".to_owned(),
        });
        // A space after each, not before: Ghostty draws a Nerd Font
        // symbol up to two cells wide when a space follows it.
        drawn.push((style, format!("{dot} ")));
    }
    drawn
}

/// A window's number on its state's colour (`style`'s), in a colour that
/// reads on it.
fn number_chip(style: Style) -> Style {
    style.fg.map_or(style, |colour| {
        style
            .bg(colour)
            .fg(theme::readable_on(colour))
            .add_modifier(Modifier::BOLD)
    })
}

/// What the session tree's symbols mean, a line each, drawn as the tree
/// draws them in the theme and font in use: the help (`Ctrl+B ?`) shows it.
pub fn legend() -> Vec<Line<'static>> {
    legend_in(NERD_FONT.load(std::sync::atomic::Ordering::Relaxed))
}

/// `legend` for a font that is (`nerd`) or is not a Nerd Font.
fn legend_in(nerd: bool) -> Vec<Line<'static>> {
    let t = theme::current();
    let icons = Icons::new(nerd);
    let dim = Style::new().fg(t.muted);
    // The symbol in a column of its own, then what it means.
    let row = |symbol: Vec<Span<'static>>, meaning: &str| {
        let width: usize = symbol.iter().map(Span::width).sum();
        let mut spans = symbol;
        spans.push(Span::raw(" ".repeat(LEGEND_COLUMN.saturating_sub(width))));
        spans.push(Span::raw(meaning.to_owned()));
        Line::from(spans)
    };
    let mut lines = vec![Line::styled(
        "Symbols in the session tree",
        Style::new().fg(t.cyan).add_modifier(Modifier::BOLD),
    )];
    for (state, meaning) in [
        (AgentState::Working, "an agent at work, in window 1"),
        (
            AgentState::Background,
            "its turn is over, a job of its own still runs",
        ),
        (
            AgentState::Blocked,
            "waits for you: a question or a permission",
        ),
        (AgentState::Failed, "failed"),
        (AgentState::Done, "done, not looked at yet"),
        (AgentState::Idle, "idle"),
    ] {
        let dots = dots_in(&[(state, Some(1))], nerd);
        let symbol = dots
            .into_iter()
            .filter(|(_, dot)| !dot.trim().is_empty())
            .map(|(style, dot)| Span::styled(dot.trim_end().to_owned(), style))
            .collect();
        lines.push(row(symbol, meaning));
    }
    // A keeper and a bee's bee in the keeper's colour, a bee's name in the
    // text's, as in the tree.
    let keeper = Style::new().fg(t.keeper);
    lines.push(row(
        vec![Span::styled(format!("{} name", icons.keeper), keeper)],
        "a keeper, in the keeper's colour: it starts bees",
    ));
    if nerd {
        lines.push(row(
            vec![Span::styled(icons.bee, keeper), Span::raw(" name")],
            "a bee, its bee in the keeper's colour: a keeper started it",
        ));
    }
    let bee = if nerd { icons.bee } else { HIVE_MARK };
    lines.push(row(
        vec![
            Span::styled(format!("{bee}3"), hive_style(AgentState::Working)),
            Span::styled(" ", dim),
            Span::styled(format!("{bee}1"), hive_style(AgentState::Blocked)),
        ],
        "after the circles: its bees, coloured by the most urgent of them,",
    ));
    lines.push(row(
        Vec::new(),
        "and how many are in that state (3 at work, 1 waits)",
    ));
    lines.push(row(
        vec![Span::styled(questions_chip(2, nerd), chip_style())],
        "2 open questions: a click or Ctrl+B K opens them",
    ));
    lines.push(row(
        vec![
            Span::styled("├ ", keeper),
            Span::styled("└ ", Style::new().fg(t.workspace(1))),
        ],
        "a line has the colour of what it comes from",
    ));
    lines
}

/// Where the meanings start in `legend`'s lines.
const LEGEND_COLUMN: usize = 10;

pub fn state_style(state: AgentState) -> Style {
    let t = theme::current();
    match state {
        AgentState::Working => Style::new().fg(t.warning),
        AgentState::Background => Style::new().fg(t.warning).add_modifier(Modifier::DIM),
        AgentState::Blocked => Style::new().fg(t.danger).add_modifier(Modifier::BOLD),
        AgentState::Done => Style::new().fg(t.success).add_modifier(Modifier::BOLD),
        AgentState::Idle => Style::new().fg(t.success),
        AgentState::Failed => Style::new().fg(t.magenta).add_modifier(Modifier::BOLD),
    }
}

/// The sidebar's rows for an inner width of `width`, each with what a click
/// on it does: every section one under the other, or with tabs the open
/// one's (the tab bar is drawn above them, `tab_bar`).
pub fn lines(data: &Data, width: u16) -> Vec<(Line<'static>, Option<Target>)> {
    let sections = sections(data, width);
    match data.tab {
        None => sections.into_iter().flat_map(|(_, rows)| rows).collect(),
        Some(tab) => {
            let open = open_tab(&sections, tab);
            sections
                .into_iter()
                .filter(|(tab, _)| *tab == open)
                .flat_map(|(_, rows)| rows)
                .skip_while(|(line, _)| line.width() == 0)
                .collect()
        }
    }
}

/// A row of the sidebar and what a click on it does.
type Row = (Line<'static>, Option<Target>);

/// The sidebar's sections, each with its rows; one without any is left out.
fn sections(data: &Data, width: u16) -> Vec<(Tab, Vec<Row>)> {
    let mut sections = Vec::new();
    let width = usize::from(width);
    let t = theme::current();
    // Each section has a colour of its own, workspaces the colour they have
    // everywhere.
    let heading = |color| Style::new().fg(color).add_modifier(Modifier::BOLD);
    let dim = Style::new().fg(t.muted);
    let mut out = Vec::new();

    out.push((Line::styled("Windows", heading(t.blue)), None));
    for ws in &data.workspaces {
        let marker = if ws.active { "▸ " } else { "  " };
        let mut right = String::new();
        if let Some(state) = ws.state {
            right = format!("{} {}", state.symbol(), ws.agents);
        }
        let left = format!("{marker}{} {}", ws.number, ws.name);
        let room = width.saturating_sub(right.chars().count() + 1);
        let left = fit(&left, room);
        let pad = width.saturating_sub(left.chars().count() + right.chars().count());
        let style = if ws.active {
            Style::new()
                .fg(t.workspace(ws.number))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(t.workspace(ws.number))
        };
        let mut spans = vec![Span::styled(left, style), Span::raw(" ".repeat(pad))];
        if let Some(state) = ws.state {
            spans.push(Span::styled(right, state_style(state)));
        }
        out.push((Line::from(spans), Some(Target::Workspace(ws.number))));
    }

    sections.push((Tab::Windows, std::mem::take(&mut out)));

    if !data.popups.is_empty() {
        let plugins = data.popups.iter().any(|p| p.plugin);
        out.push((Line::default(), None));
        out.push((
            Line::styled(
                if plugins { "Plugins" } else { "Popups" },
                heading(t.accent),
            ),
            None,
        ));
        for (i, popup) in data.popups.iter().enumerate() {
            // ◆ runs, ◇ starts on a click.
            let symbol = if popup.running { "◆" } else { "◇" };
            let marker = if popup.shown { "▸" } else { " " };
            let right = popup.key.clone().unwrap_or_default();
            let left = fit(
                &format!("{marker} {symbol} {}", popup.title),
                width.saturating_sub(right.chars().count() + 1),
            );
            let pad = width.saturating_sub(left.chars().count() + right.chars().count());
            let style = if popup.shown {
                Style::new().fg(t.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(t.accent)
            };
            let line = Line::from(vec![
                Span::styled(left, style),
                Span::raw(" ".repeat(pad)),
                Span::styled(right, dim),
            ]);
            out.push((line, Some(Target::Popup(i))));
            for status in &popup.status {
                out.push((
                    Line::styled(fit(&format!("    {status}"), width), dim),
                    Some(Target::Popup(i)),
                ));
            }
        }
    }

    sections.push((Tab::Plugins, std::mem::take(&mut out)));

    session_tree(data, width, &mut out);

    if !data.phones.is_empty() {
        out.push((Line::default(), None));
        out.push((Line::styled("Phones", heading(t.success)), None));
        for (device, viewing) in &data.phones {
            let mut spans = vec![Span::raw(fit(&format!("  {device}"), width))];
            if let Some(viewing) = viewing {
                let room = width.saturating_sub(device.chars().count() + 2);
                spans.push(Span::styled(fit(&format!(" · {viewing}"), room), dim));
            }
            out.push((Line::from(spans), None));
        }
    }

    sections.push((Tab::Sessions, std::mem::take(&mut out)));

    if let Some(branch) = &data.branch {
        out.push((Line::default(), None));
        out.push((
            Line::from(vec![
                Span::styled("Git ", heading(t.orange)),
                Span::styled(
                    fit(&format!(" {branch}"), width.saturating_sub(4)),
                    Style::new().fg(t.accent),
                ),
            ]),
            None,
        ));
        for (i, change) in data.changes.iter().take(MAX_CHANGES).enumerate() {
            let color = match change.status.trim() {
                "??" => t.success,
                s if s.contains('D') => t.danger,
                _ => t.warning,
            };
            let status = format!("{:>2} ", change.status.trim());
            let path = fit_end(&change.path, width.saturating_sub(3));
            out.push((
                Line::from(vec![
                    Span::styled(status, Style::new().fg(color).add_modifier(Modifier::BOLD)),
                    Span::raw(path),
                ]),
                Some(Target::Change(i)),
            ));
        }
        if data.changes.len() > MAX_CHANGES {
            out.push((
                Line::styled(
                    format!("   +{} more", data.changes.len() - MAX_CHANGES),
                    dim,
                ),
                None,
            ));
        }
    }

    sections.push((Tab::Git, std::mem::take(&mut out)));

    if let Some((root, entries)) = &data.files {
        out.push((Line::default(), None));
        out.push((
            Line::from(vec![
                Span::styled("Files ", heading(t.cyan)),
                Span::styled(fit(root, width.saturating_sub(6)), dim),
            ]),
            None,
        ));
        if entries.is_empty() {
            out.push((Line::styled("  empty", dim), None));
        }
        for (i, entry) in entries.iter().enumerate() {
            let indent = "  ".repeat(usize::from(entry.depth));
            let (marker, name, style) = if entry.dir {
                let marker = if entry.open { "▾ " } else { "▸ " };
                (marker, format!("{}/", entry.name), Style::new().fg(t.blue))
            } else if entry.changed {
                ("  ", entry.name.clone(), Style::new().fg(t.warning))
            } else {
                ("  ", entry.name.clone(), Style::new())
            };
            let room = width.saturating_sub(indent.chars().count() + 2);
            out.push((
                Line::from(vec![
                    Span::raw(indent),
                    Span::styled(marker, dim),
                    Span::styled(fit(&name, room), style),
                ]),
                Some(Target::File(i)),
            ));
        }
    }
    sections.push((Tab::Files, out));
    sections.retain(|(_, rows)| !rows.is_empty());
    sections
}

/// The tab that shows of `wanted`: itself, or the first while it has
/// nothing to show (no repository, the file tree off).
fn open_tab<T>(sections: &[(Tab, T)], wanted: Tab) -> Tab {
    if sections.iter().any(|(tab, _)| *tab == wanted) {
        wanted
    } else {
        Tab::Windows
    }
}

/// The tabs that have something to show, in their order.
pub fn tabs(data: &Data) -> Vec<Tab> {
    sections(data, inner_width(data))
        .into_iter()
        .map(|(tab, _)| tab)
        .collect()
}

/// The tab bar over the open section, `None` with the sections one under
/// the other. A tab that is not open says what needs the user most in
/// it: the state of the agent that does in its colour, `?N` for open
/// questions, the number of changed files.
fn tab_bar(data: &Data, width: u16) -> Option<Vec<(Tab, Span<'static>)>> {
    let open = open_tab(&sections(data, width), data.tab?);
    let t = theme::current();
    let shown = |state: Option<AgentState>| state.filter(|s| *s != AgentState::Idle);
    let mut spans = Vec::new();
    for tab in tabs(data) {
        let mut parts: Vec<Span<'static>> = Vec::new();
        if tab != open {
            match tab {
                Tab::Windows => {
                    let state = data
                        .workspaces
                        .iter()
                        .filter_map(|ws| ws.state)
                        .min_by_key(|s| urgency(*s));
                    if let Some(state) = shown(state) {
                        parts.push(Span::styled(state.symbol(), state_style(state)));
                    }
                }
                // As a shut row: the questions button, then the bee for
                // the sessions in their most urgent state, quiet ones left
                // out.
                Tab::Sessions => {
                    let questions: usize = data.sessions.iter().map(|s| s.questions).sum();
                    if questions > 0 {
                        parts.push(Span::styled(
                            questions_chip(questions, data.nerd_font),
                            chip_style(),
                        ));
                    }
                    let shown_hive =
                        hive_state(&data.sessions).filter(|(state, _)| *state != AgentState::Idle);
                    if let Some((state, n)) = shown_hive {
                        let (style, text) = bee_mark(state, n, data.nerd_font);
                        parts.push(Span::styled(text, style));
                    }
                }
                Tab::Plugins => {
                    let state = data
                        .popups
                        .iter()
                        .filter_map(|p| p.state)
                        .min_by_key(|s| urgency(*s));
                    if let Some(state) = shown(state) {
                        parts.push(Span::styled(state.symbol(), state_style(state)));
                    }
                    let broken = data.popups.iter().filter(|p| p.broken).count();
                    if broken > 0 {
                        let failed = AgentState::Failed;
                        parts.push(Span::styled(
                            format!("{}{broken}", failed.symbol()),
                            state_style(failed),
                        ));
                    }
                }
                Tab::Git if !data.changes.is_empty() => {
                    parts.push(Span::styled(
                        data.changes.len().to_string(),
                        Style::new().fg(t.warning),
                    ));
                }
                Tab::Git | Tab::Files => {}
            }
        }
        let style = if tab == open {
            Style::new()
                .fg(t.accent)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::new().fg(t.muted)
        };
        // With a Nerd Font a tab is its icon; the open one names itself too.
        let name = match (data.nerd_font, tab == open) {
            (false, _) => format!(" {}", tab.label()),
            (true, true) => format!(" {} {}", tab.icon(), tab.label()),
            (true, false) => format!(" {} ", tab.icon()),
        };
        spans.push((tab, Span::styled(name, style)));
        for part in parts {
            spans.push((
                tab,
                part.patch_style(if tab == open { style } else { Style::new() }),
            ));
        }
        spans.push((tab, Span::styled(" ", style)));
    }
    // Too wide: the room between the tabs goes first.
    let used: usize = spans.iter().map(|(_, s)| s.width()).sum();
    if used > usize::from(width) {
        for (_, span) in &mut spans {
            if span.content == " " {
                span.content = "".into();
            }
        }
    }
    Some(spans)
}

/// A node of the session tree: a session with its windows, panes and the
/// sessions started for it, or a line about a machine.
enum Node<'a> {
    /// The session at this index in `Data::sessions`.
    Session(usize),
    /// Why a machine's sessions are not shown.
    Problem(&'a str),
    /// A window of the session at this index, its panes under it: every
    /// window, or in the compact tree one with more than one pane.
    Window(usize, &'a [PaneLeaf]),
    /// A pane of the session at this index, with its window's number in
    /// front when its window has no line of its own.
    Pane(usize, &'a PaneLeaf, bool),
}

struct Tree<'a> {
    node: Node<'a>,
    kids: Vec<Tree<'a>>,
}

/// The rails in front of a line: each two cells wide, in the style of
/// what it comes from (`origin`).
type Rails = Vec<(&'static str, Style)>;

/// The sessions as a tree, as the app draws it: each machine, its
/// sessions, their windows and panes, and the sessions started for each
/// under it, with lines between them. The user's own machine first.
fn session_tree(data: &Data, width: usize, out: &mut Vec<(Line<'static>, Option<Target>)>) {
    if data.sessions.is_empty() {
        return;
    }
    let t = theme::current();
    out.push((Line::default(), None));
    // The view at the right, a click on it switches. A machine's name too
    // long for it is cut — a Mac's `…-MacBook-Pro.local` did not fit the
    // default width, and the heading said nothing of what it showed; on a
    // sidebar too narrow for even a cut name the heading alone, which
    // switches all the same.
    let room = width.saturating_sub("Sessions ".len());
    let word = room.saturating_sub(" ▾".chars().count());
    let view = if word >= VIEW_WORD_MIN {
        format!("{} ▾", fit(&view_word(data), word))
    } else {
        String::new()
    };
    let pad = room.saturating_sub(view.chars().count()) + 1;
    out.push((
        Line::from(vec![
            Span::styled(
                fit("Sessions", width),
                Style::new().fg(t.cyan).add_modifier(Modifier::BOLD),
            ),
            Span::raw(if view.is_empty() {
                String::new()
            } else {
                " ".repeat(pad)
            }),
            Span::styled(view, Style::new().fg(t.muted)),
        ]),
        Some(Target::SessionsView),
    ));
    let shown = in_view(data);
    for (machine, rows) in machine_groups(data) {
        let rows: Vec<usize> = rows
            .into_iter()
            .filter(|&i| shown.as_ref().is_none_or(|shown| shown[i]))
            .collect();
        if rows.is_empty() {
            continue;
        }
        let roots = forest(data, &rows);
        let rails: Rails = Vec::new();
        match machine {
            Some(name) => {
                out.push((
                    Line::styled(
                        fit(name, width),
                        Style::new().fg(t.cyan).add_modifier(Modifier::BOLD),
                    ),
                    Some(Target::Machine(rows[0])),
                ));
                for (n, tree) in roots.iter().enumerate() {
                    let last = n + 1 == roots.len();
                    let joint = Some((machine_origin(), last));
                    draw_node(data, tree, &rails, joint, n > 0, width, out);
                }
            }
            // No machine to tell apart: the sessions are the roots.
            None => {
                for (n, tree) in roots.iter().enumerate() {
                    draw_node(data, tree, &rails, None, n > 0, width, out);
                }
            }
        }
    }
    out.extend(elsewhere_line(data, width));
}

/// Machine by machine, the indices of `data.sessions`: the user's own
/// machine first, each in one piece, as the tree lists them.
fn machine_groups(data: &Data) -> Vec<(Option<&str>, Vec<usize>)> {
    let mut groups: Vec<(Option<&str>, Vec<usize>)> = Vec::new();
    for (i, session) in data.sessions.iter().enumerate() {
        let machine = session.machine.as_deref();
        match groups.iter_mut().find(|(m, _)| *m == machine) {
            Some((_, rows)) => rows.push(i),
            None => groups.push((machine, vec![i])),
        }
    }
    groups.sort_by_key(|(machine, _)| !machine.is_none_or(|m| m.starts_with('⌂')));
    groups
}

/// The sessions in the order the tree lists them, as indices of
/// `data.sessions`; a line about a machine is none.
pub fn list_order(data: &Data) -> Vec<usize> {
    machine_groups(data)
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .filter(|&i| data.sessions[i].problem.is_none())
        .collect()
}

/// The tree the user's session sits in, as the range of `sessions` it
/// takes: its topmost orchestrator (a keeper, or the session itself) and
/// everything under it, its bees and theirs, on any machine. `None` when
/// the user's session is not among them.
pub fn family(sessions: &[SessionRow]) -> Option<std::ops::Range<usize>> {
    let at = sessions
        .iter()
        .position(|s| s.current && s.host.is_none())?;
    // Rows come in tree order: an orchestrator is the nearest shallower
    // row above, its tree ends at the next row as high as its own.
    let root = (0..=at)
        .rev()
        .find(|&i| sessions[i].depth == 0 || sessions[i].problem.is_some())
        .unwrap_or(0);
    let end = (root + 1..sessions.len())
        .find(|&i| sessions[i].depth == 0 || sessions[i].problem.is_some())
        .unwrap_or(sessions.len());
    Some(root..end)
}

/// The machine view "machine" shows, by its label: the one chosen
/// (`Data::machine`) while it is listed, else the user's session's.
/// `None` when no machine is told apart: only this one is known.
pub fn shown_machine(data: &Data) -> Option<&str> {
    let listed = |m: &str| {
        data.sessions
            .iter()
            .any(|s| s.machine.as_deref() == Some(m))
    };
    data.machine.as_deref().filter(|m| listed(m)).or_else(|| {
        data.sessions
            .iter()
            .find(|s| s.current && s.host.is_none())
            .and_then(|s| s.machine.as_deref())
    })
}

/// For each row of `data.sessions`, whether the tree shows it in the
/// view: in "here" the family, in "machine" that machine's; `None` for
/// every row, in view "all" or when there is nothing to narrow it to.
fn in_view(data: &Data) -> Option<Vec<bool>> {
    match data.view {
        SessionsView::All => None,
        SessionsView::Here => {
            let family = family(&data.sessions)?;
            Some(
                (0..data.sessions.len())
                    .map(|i| family.contains(&i))
                    .collect(),
            )
        }
        SessionsView::Machine => {
            let machine = shown_machine(data)?;
            Some(
                data.sessions
                    .iter()
                    .map(|s| s.machine.as_deref() == Some(machine))
                    .collect(),
            )
        }
    }
}

/// The word at the right of the tree's heading: `here`, `all`, or the
/// machine view "machine" shows.
fn view_word(data: &Data) -> String {
    match (data.view, shown_machine(data)) {
        (SessionsView::Machine, Some(machine)) => machine
            .trim_start_matches(['⌂', '⇄'])
            .trim_start()
            .to_owned(),
        (view, _) => view.word().to_owned(),
    }
}

/// The machine after the one view "machine" shows, in the tree's order,
/// round to the first; from another view the user's session's: what `m`
/// in the sidebar goes to.
pub fn next_machine(data: &Data) -> Option<String> {
    let machines: Vec<&str> = machine_groups(data)
        .into_iter()
        .filter_map(|(machine, _)| machine)
        .collect();
    let shown = shown_machine(data);
    let at = shown.and_then(|m| machines.iter().position(|x| *x == m));
    let next = match (data.view, at) {
        (SessionsView::Machine, Some(at)) => machines.get((at + 1) % machines.len()),
        (_, Some(at)) => machines.get(at),
        (_, None) => machines.first(),
    };
    next.map(|m| (*m).to_owned())
}

/// Whether `session` waits for the user: what needs their answer, open
/// questions or an agent waiting for a yes. Failed and done do not count
/// (they show in the tree all the same), as in the phone app's "Needs me".
/// One that cannot be gone to, on a machine that is off, never waits.
pub fn waits(session: &SessionRow) -> bool {
    !session.offline
        && session.problem.is_none()
        && (session.questions > 0
            || session
                .dots
                .iter()
                .any(|(state, _)| *state == AgentState::Blocked))
}

/// The session `NextWaiting` goes to: the next that waits (`waits`) in the
/// tree's order (`list_order`) after the user's own, round to the top; in
/// views "here" and "machine" only one the view does not show. Never the
/// user's own.
pub fn next_waiting(data: &Data) -> Option<usize> {
    let order = list_order(data);
    let shown = in_view(data);
    let at = order
        .iter()
        .position(|&i| data.sessions[i].current && data.sessions[i].host.is_none())
        .map_or(0, |p| p + 1);
    order
        .iter()
        .cycle()
        .skip(at)
        .take(order.len())
        .copied()
        .find(|&i| {
            let session = &data.sessions[i];
            !(session.current && session.host.is_none())
                && waits(session)
                && shown.as_ref().is_none_or(|shown| !shown[i])
        })
}

/// What waits outside the sessions the view shows (`waits`): their open
/// questions, and how many have an agent waiting for a yes. `None` when
/// nothing does, or in view "all".
fn elsewhere(data: &Data) -> Option<(usize, usize)> {
    let shown = in_view(data)?;
    let outside: Vec<&SessionRow> = data
        .sessions
        .iter()
        .zip(&shown)
        .filter(|(s, shown)| !**shown && waits(s))
        .map(|(s, _)| s)
        .collect();
    if outside.is_empty() {
        return None;
    }
    let questions = outside.iter().map(|s| s.questions).sum();
    let blocked = outside
        .iter()
        .filter(|s| {
            s.dots
                .iter()
                .any(|(state, _)| *state == AgentState::Blocked)
        })
        .count();
    Some((questions, blocked))
}

/// The line under the tree in views "here" and "machine" saying what
/// waits elsewhere: `elsewhere ?2 ◆1`, a click goes to the next of them.
fn elsewhere_line(data: &Data, width: usize) -> Option<Row> {
    let (questions, blocked) = elsewhere(data)?;
    let t = theme::current();
    let mut spans = vec![Span::styled("elsewhere", Style::new().fg(t.muted))];
    // As a shut row: the questions button, then a red bee for the
    // sessions that wait for a yes.
    if questions > 0 {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            questions_chip(questions, data.nerd_font),
            chip_style(),
        ));
    }
    if blocked > 0 {
        let (style, text) = bee_mark(AgentState::Blocked, blocked, data.nerd_font);
        spans.push(Span::raw(" "));
        spans.push(Span::styled(text, style));
    }
    let mut used = 0;
    spans.retain(|span| {
        used += span.width();
        used <= width
    });
    Some((Line::from(spans), Some(Target::NextWaiting)))
}

/// The trees of the sessions at `rows`, which come in tree order with
/// their depth: each takes the deeper ones after it.
fn forest<'a>(data: &'a Data, rows: &[usize]) -> Vec<Tree<'a>> {
    fn take<'a>(data: &'a Data, rows: &[usize], at: &mut usize, depth: usize) -> Vec<Tree<'a>> {
        let mut trees = Vec::new();
        while let Some(&i) = rows.get(*at) {
            let session = &data.sessions[i];
            if session.problem.is_none() && session.depth < depth {
                break;
            }
            *at += 1;
            if let Some(problem) = &session.problem {
                trees.push(Tree {
                    node: Node::Problem(problem),
                    kids: Vec::new(),
                });
                continue;
            }
            let mut kids = windows(i, session, data.compact);
            kids.extend(take(data, rows, at, session.depth + 1));
            trees.push(Tree {
                node: Node::Session(i),
                kids,
            });
        }
        trees
    }
    let mut at = 0;
    let mut trees = Vec::new();
    // A session deeper than the one before it (its orchestrator left the
    // list) is a root all the same.
    while at < rows.len() {
        trees.extend(take(data, rows, &mut at, 0));
        if let Some(&i) = rows.get(at) {
            let depth = data.sessions[i].depth;
            trees.extend(take(data, rows, &mut at, depth));
        }
    }
    trees
}

/// A session's windows, as the app draws them: each a line with its panes
/// under it, one pane too. In the `compact` tree a window of one pane is
/// that pane's line.
fn windows(i: usize, session: &SessionRow, compact: bool) -> Vec<Tree<'_>> {
    session
        .panes
        .chunk_by(|a, b| a.window == b.window)
        .map(|panes| match panes {
            [pane] if compact => Tree {
                node: Node::Pane(i, pane, true),
                kids: Vec::new(),
            },
            panes => Tree {
                node: Node::Window(i, panes),
                kids: panes
                    .iter()
                    .map(|pane| Tree {
                        node: Node::Pane(i, pane, false),
                        kids: Vec::new(),
                    })
                    .collect(),
            },
        })
        .collect()
}

/// The style of the lines that come from `node`, down to what is under
/// it: the colour of its sign or title, as Bastian set it (14.12.2026) —
/// a line has the colour of what it comes from. A keeper's and a bee's in
/// the keeper's colour, a window's in the window's, a session's of its own
/// in its title's; a state colours no line. Never bold or dim.
fn origin(data: &Data, node: &Node) -> Style {
    let t = theme::current();
    let fg = match node {
        Node::Session(i) => {
            let session = &data.sessions[*i];
            if session.keeper || session.depth > 0 {
                Some(t.keeper)
            } else if session.offline || session.dormant {
                Some(t.muted)
            } else {
                None
            }
        }
        Node::Window(_, panes) => Some(t.workspace(panes[0].window)),
        // Nothing comes from them; their notes hang on blank rails.
        Node::Pane(..) | Node::Problem(_) => None,
    };
    Style { fg, ..Style::new() }
}

/// The style of the lines that come from a machine's heading: its cyan.
fn machine_origin() -> Style {
    Style::new().fg(theme::current().cyan)
}

/// Where `state` stands in `SESSION_ORDER`: the smaller, the more urgent.
fn rank(state: &AgentState) -> Option<usize> {
    SESSION_ORDER.iter().position(|s| s == state)
}

/// Draws `tree` behind `rails`; `joint` is `None` for a root without a
/// parent, else the style of the lines from its parent (`origin`) and
/// whether it is the parent's last child. Every line has the colour of
/// what it comes from: the joint and the parent's line on past it the
/// parent's, its own line down to its children its own. `gap` sets a
/// session off from the sibling above it by an empty row, the parent's
/// line passing through it.
fn draw_node(
    data: &Data,
    tree: &Tree,
    rails: &Rails,
    joint: Option<(Style, bool)>,
    gap: bool,
    width: usize,
    out: &mut Vec<(Line<'static>, Option<Target>)>,
) {
    let t = theme::current();
    let dim = Style::new().fg(t.muted);
    let own = origin(data, &tree.node);
    if gap && matches!(tree.node, Node::Session(_)) {
        let mut spacer = rails.clone();
        if let Some((parent, _)) = joint {
            spacer.push(("│ ", parent));
        }
        let spans: Vec<Span<'static>> = spacer
            .iter()
            .map(|(rail, style)| Span::styled(*rail, *style))
            .collect();
        out.push((Line::from(spans), None));
    }
    let mut lead = rails.clone();
    // Under this one's line: its parent's line goes on past it unless it
    // is the last, and its own line down starts if it has children.
    let mut under = rails.clone();
    if let Some((parent, last)) = joint {
        lead.push((if last { "└ " } else { "├ " }, parent));
        under.push((if last { "  " } else { "│ " }, parent));
    }
    let mut text = under.clone();
    text.push((if tree.kids.is_empty() { "  " } else { "│ " }, own));
    let used = 2 * lead.len();
    let room = width.saturating_sub(used);
    let (spans, right, target, notes) = match tree.node {
        Node::Session(i) => session_line(data, i, room),
        Node::Problem(problem) => (
            vec![Span::styled(fit(problem, room), dim)],
            Vec::new(),
            None,
            Vec::new(),
        ),
        Node::Window(i, panes) => {
            let pane = &panes[0];
            let right = match panes.len() {
                1 => "1 pane".to_owned(),
                n => format!("{n} panes"),
            };
            let room = room.saturating_sub(right.chars().count() + 1);
            // Its number in bold, as in the app; the name gives way first.
            let number = fit(
                &format!(
                    "{}{}",
                    Icons::spaced(Icons::new(data.nerd_font).window),
                    pane.window
                ),
                room,
            );
            let name = fit(
                &format!(" {}", pane.window_name),
                room.saturating_sub(number.chars().count()),
            );
            let color = Style::new().fg(t.workspace(pane.window));
            (
                vec![
                    Span::styled(number, color.add_modifier(Modifier::BOLD)),
                    Span::styled(name, color),
                ],
                vec![Span::styled(right, dim)],
                window_target(data, i, panes),
                Vec::new(),
            )
        }
        Node::Pane(i, pane, numbered) => pane_line(data, i, pane, numbered, room),
    };
    let left: usize = spans.iter().map(Span::width).sum();
    let right_width: usize = right.iter().map(Span::width).sum();
    let mut line: Vec<Span<'static>> = lead
        .iter()
        .map(|(rail, style)| Span::styled(*rail, *style))
        .collect();
    line.extend(spans);
    line.push(Span::raw(
        " ".repeat(room.saturating_sub(left + right_width)),
    ));
    line.extend(right);
    out.push((Line::from(line), target));
    for note in notes {
        let mut spans: Vec<Span<'static>> = text
            .iter()
            .map(|(rail, style)| Span::styled(*rail, *style))
            .collect();
        spans.extend(fit_spans(note, width.saturating_sub(2 * text.len())));
        out.push((Line::from(spans), target));
    }
    for (n, kid) in tree.kids.iter().enumerate() {
        let last = n + 1 == tree.kids.len();
        draw_node(data, kid, &under, Some((own, last)), n > 0, width, out);
    }
}

/// What a click on the line of a window of session `i` does: in this
/// session it shows the window, as its row under Windows does; in another
/// it goes there, to its first agent's pane or else its first, as the app
/// opens a window; on a machine that is off, nothing.
fn window_target(data: &Data, i: usize, panes: &[PaneLeaf]) -> Option<Target> {
    let session = &data.sessions[i];
    if session.current {
        return Some(Target::Workspace(panes[0].window));
    }
    let pane = panes
        .iter()
        .find(|p| p.state.is_some())
        .unwrap_or(&panes[0]);
    (!session.offline).then_some(Target::SessionWindow(i, pane.pane))
}

/// A line's spans, what stands at its right edge, what a click on it does
/// and the lines under it, each as its spans.
type Drawn = (
    Vec<Span<'static>>,
    Vec<Span<'static>>,
    Option<Target>,
    Vec<Vec<Span<'static>>>,
);

/// The keys that open this session's questions, as the sidebar names them
/// under its line.
const QUESTIONS_KEY: &str = "Ctrl+B K";

/// The button a session's open questions are drawn as, in the accent's
/// colours: ` ?2 `, with a Nerd Font the app's speech bubble ` 󰠗 2 `. Its
/// span is this text alone, which is how a click finds it.
fn questions_chip(questions: usize, nerd_font: bool) -> String {
    // A Nerd Font's icon is drawn up to two cells wide over the space after it.
    let icon = Icons::new(nerd_font).questions;
    let space = if nerd_font { " " } else { "" };
    format!(" {icon}{space}{questions} ")
}

/// `spans` cut to `room` cells, an ellipsis where they are cut.
fn fit_spans(spans: Vec<Span<'static>>, room: usize) -> Vec<Span<'static>> {
    let mut left = room;
    let mut out = Vec::new();
    let total: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    if total <= room {
        return spans;
    }
    for span in spans {
        if left == 0 {
            break;
        }
        let n = span.content.chars().count();
        if n < left {
            left -= n;
            out.push(span);
        } else {
            out.push(Span::styled(fit(&span.content, left), span.style));
            left = 0;
        }
    }
    out
}

/// The bee that stands for the sessions under one in the tree without a
/// Nerd Font: three dots, a small swarm, one cell wide in the common
/// monospace fonts and unlike every state's glyph (`⬢` looked like `●` at
/// a terminal's size).
pub const HIVE_MARK: &str = "∴";

/// A session's state as its keeper counts it: the most urgent of its
/// agents' (`SESSION_ORDER`), idle without one.
pub fn session_state(session: &SessionRow) -> AgentState {
    // Its dots, and its panes' states where the dots came short: a server
    // lists both, an old one the dots alone.
    session
        .dots
        .iter()
        .map(|(state, _)| *state)
        .chain(session.panes.iter().filter_map(|pane| pane.state))
        .min_by_key(rank)
        .unwrap_or(AgentState::Idle)
}

/// How the bees in `below` are, in one mark: the state of the most urgent
/// of them — waiting for the user, failed, working, done, idle — and how
/// many of them are in it. One waiting for a job in the background counts
/// as working: not done, and nothing for the user to do; the mark is
/// `Background` (dim) only when every working one waits so. `None` without
/// bees.
pub fn hive_state<'a>(
    below: impl IntoIterator<Item = &'a SessionRow>,
) -> Option<(AgentState, usize)> {
    let states: Vec<AgentState> = below.into_iter().map(session_state).collect();
    let class = |state: AgentState| match state {
        AgentState::Background => AgentState::Working,
        state => state,
    };
    let rank = |state: AgentState| SESSION_ORDER.iter().position(|s| *s == class(state));
    let top = class(*states.iter().min_by_key(|s| rank(**s))?);
    let those: Vec<AgentState> = states.into_iter().filter(|s| class(*s) == top).collect();
    let all_background = those.iter().all(|s| *s == AgentState::Background);
    let shown = if top == AgentState::Working && all_background {
        AgentState::Background
    } else {
        top
    };
    Some((shown, those.len()))
}

/// The style of the hive mark for bees in `state`: its state's colour,
/// idle ones grey as their dots are.
pub fn hive_style(state: AgentState) -> Style {
    match state {
        AgentState::Idle => Style::new().fg(theme::current().muted),
        state => state_style(state),
    }
}

/// The bees under session `i` in the tree (those after it while deeper,
/// down to the deepest), after its own dots: a bee in the colour of the
/// most urgent state among them, and how many are in it (`hive_state`) —
/// `󰾡3`, `∴3` without a Nerd Font. What each does shows under it.
fn below_marks(sessions: &[SessionRow], i: usize, nerd_font: bool) -> Vec<(Style, String)> {
    let depth = sessions[i].depth;
    let below = sessions[i + 1..].iter().take_while(|s| s.depth > depth);
    let Some((state, n)) = hive_state(below) else {
        return Vec::new();
    };
    vec![bee_mark(state, n, nerd_font)]
}

/// The bee for `n` sessions in `state`, in its colour (`hive_style`):
/// `󰾡3`, `∴3` without a Nerd Font. No space after the bee: a Nerd Font's
/// icon stays one cell wide when no space follows it.
fn bee_mark(state: AgentState, n: usize, nerd_font: bool) -> (Style, String) {
    let bee = if nerd_font {
        Icons::new(true).bee
    } else {
        HIVE_MARK
    };
    (hive_style(state), format!("{bee}{n}"))
}

/// The style of the questions button (`questions_chip`): the accent behind.
fn chip_style() -> Style {
    let t = theme::current();
    Style::new()
        .fg(t.on_accent)
        .bg(t.accent)
        .add_modifier(Modifier::BOLD)
}

/// A session's line in `room` cells: `?N` for its questions, ⚑ for a
/// keeper's, ◷ marked for later, its name and its machine if it sits in
/// another's group; at the right a circle per agent with its window's
/// number, in its state's colour, then what goes on in the sessions under
/// it (`below_marks`).
fn session_line(data: &Data, i: usize, room: usize) -> Drawn {
    let t = theme::current();
    let dim = Style::new().fg(t.muted);
    let session = &data.sessions[i];
    let style = if session.offline || session.dormant {
        dim
    } else if session.current {
        Style::new().add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    // A button of its own, a space after it: a click on it opens the
    // questions.
    let (asks, gap) = if session.questions > 0 {
        (questions_chip(session.questions, data.nerd_font), " ")
    } else {
        (String::new(), "")
    };
    // What it is, as the app shows it: a keeper's, a bee, or a session of
    // its own. A keeper's hive and name and a bee's bee in the keeper's
    // colour, which is neither the text's nor a window's; a bee's name in
    // the text's.
    let icons = Icons::new(data.nerd_font);
    let keeper = style.fg(t.keeper);
    let (kind, kind_style) = if session.keeper {
        (icons.keeper, keeper)
    } else if session.depth > 0 {
        (icons.bee, keeper)
    } else {
        (icons.session, style)
    };
    let kind = Icons::spaced(kind);
    let flag = if session.later {
        Icons::spaced(icons.later)
    } else {
        String::new()
    };
    let mut badge = dots_in(&session.dots, data.nerd_font);
    badge.extend(below_marks(&data.sessions, i, data.nerd_font));
    let badge_width: usize = badge.iter().map(|(_, b)| b.chars().count()).sum();
    let room = room.saturating_sub(
        badge_width
            + 1
            + asks.chars().count()
            + gap.len()
            + kind.chars().count()
            + flag.chars().count(),
    );
    let name = fit(&session.name, room);
    // A worker from another machine names it after its own name, the name
    // first when the width runs out.
    let place = session.elsewhere.as_ref().map_or_default(|m| {
        fit(
            &format!(" · {m}"),
            room.saturating_sub(name.chars().count()),
        )
    });
    let spans = vec![
        Span::styled(asks, chip_style()),
        Span::raw(gap),
        Span::styled(kind, kind_style),
        Span::styled(flag, style.fg(t.accent)),
        Span::styled(name, if session.keeper { keeper } else { style }),
        Span::styled(place, dim),
    ];
    let right = badge
        .into_iter()
        .map(|(style, part)| Span::styled(part, style))
        .collect();
    // This session's own line opens its questions, the others go there.
    let target = if session.current {
        (session.questions > 0).then_some(Target::Questions)
    } else {
        (!session.offline).then_some(Target::Session(i))
    };
    // Its orchestrator is not above it: somewhere else, gone, or it is a
    // keeper, which heads its own tree.
    let mut notes: Vec<Vec<Span<'static>>> = session
        .by
        .iter()
        .map(|by| vec![Span::styled(by.clone(), dim)])
        .collect();
    // For this session the key that opens its questions, under its line.
    if session.current && session.questions > 0 {
        notes.push(vec![
            Span::styled(
                QUESTIONS_KEY,
                Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" answers", dim),
        ]);
    }
    (spans, right, target, notes)
}

/// A pane's line in `room` cells: its window's number (and name, if not
/// the session's) when `numbered`, its agent's state or `$` for a shell,
/// its program and how long its agent has been so; under it what the
/// agent says it does, and for this session's focused agent its model.
fn pane_line(data: &Data, i: usize, pane: &PaneLeaf, numbered: bool, room: usize) -> Drawn {
    let t = theme::current();
    let dim = Style::new().fg(t.muted);
    let session = &data.sessions[i];
    let icons = Icons::new(data.nerd_font);
    let age = pane.state.map_or_default(|_| age(pane.since));
    let (symbol, style) = match pane.state {
        Some(state) => (state.symbol(), state_style(state)),
        None => (icons.shell, dim),
    };
    let program_style = match pane.state {
        Some(_) if pane.focused => style.add_modifier(Modifier::UNDERLINED),
        Some(_) => style,
        None => Style::new(),
    };
    let mut window = String::new();
    if numbered {
        let _ = write!(window, "{}{} ", Icons::spaced(icons.window), pane.window);
    }
    let symbol = format!("{symbol} ");
    let used = window.chars().count()
        + symbol.chars().count()
        + pane.program.chars().count()
        + age.chars().count()
        + 1;
    // The window's name gives way first, then the program.
    let label = if numbered && !pane.window_name.is_empty() && pane.window_name != session.name {
        fit(
            &format!("{} › ", pane.window_name),
            room.saturating_sub(used),
        )
    } else {
        String::new()
    };
    let program = fit(
        &pane.program,
        room.saturating_sub(used - pane.program.chars().count() + label.chars().count()),
    );
    let color = Style::new().fg(t.workspace(pane.window));
    let spans = vec![
        Span::styled(window, color.add_modifier(Modifier::BOLD)),
        Span::styled(label, color),
        Span::styled(symbol, style),
        Span::styled(program, program_style),
    ];
    let target = if session.current {
        Some(Target::Pane(pane.pane))
    } else {
        (!session.offline).then_some(Target::SessionPane(i, pane.pane))
    };
    let mut notes = Vec::new();
    if pane.state.is_some() && !pane.title.is_empty() {
        notes.push(vec![Span::styled(pane.title.clone(), dim)]);
    }
    if pane.focused && !pane.meta.is_empty() {
        notes.push(vec![Span::styled(pane.meta.clone(), dim)]);
    }
    (spans, vec![Span::styled(age, dim)], target, notes)
}

/// For each row, its place among the rows the keyboard selects. A row
/// under one with the same target (an agent's title, its model) belongs
/// to that one: it is selected along with it, not on its own.
fn selection_index(lines: &[(Line, Option<Target>)]) -> Vec<Option<usize>> {
    let mut next = 0;
    let mut previous: Option<Target> = None;
    lines
        .iter()
        .map(|(_, target)| {
            let target = (*target)?;
            if previous != Some(target) {
                next += 1;
            }
            previous = Some(target);
            Some(next - 1)
        })
        .collect()
}

/// How far to scroll a sidebar of `height` rows so the `selected` clickable
/// row shows, starting from `scroll`.
pub fn scroll_to_show(data: &Data, height: u16, selected: usize, scroll: usize) -> usize {
    let height = usize::from(content_height(data, height).max(1));
    let Some(row) = selection_index(&lines(data, inner_width(data)))
        .iter()
        .position(|index| *index == Some(selected))
    else {
        return scroll;
    };
    if row < scroll {
        // One more, so the heading of the first section shows.
        row.saturating_sub(1)
    } else if row >= scroll + height {
        row + 1 - height
    } else {
        scroll
    }
}

/// The furthest the sidebar can scroll with `height` rows.
pub fn max_scroll(data: &Data, height: u16) -> usize {
    lines(data, inner_width(data))
        .len()
        .saturating_sub(usize::from(content_height(data, height)))
}

/// The rows the tab bar takes at the top: its own and an empty one that
/// keeps it off the open section's heading. They do not scroll.
const TAB_BAR_ROWS: u16 = 2;

/// The rows at the top that do not scroll: the tab bar's, with tabs.
fn bar_rows(data: &Data) -> u16 {
    if data.tab.is_some() { TAB_BAR_ROWS } else { 0 }
}

/// The rows of a sidebar `height` high that scroll: all but the tab bar.
fn content_height(data: &Data, height: u16) -> u16 {
    height.saturating_sub(bar_rows(data))
}

/// `text` cut to `room` characters keeping its end, for paths.
fn fit_end(text: &str, room: usize) -> String {
    let len = text.chars().count();
    if len <= room {
        return text.to_owned();
    }
    if room == 0 {
        return String::new();
    }
    let tail: String = text.chars().skip(len - (room - 1)).collect();
    format!("…{tail}")
}

/// Parses `git status --porcelain` output.
pub fn parse_changes(porcelain: &str) -> Vec<Change> {
    porcelain
        .lines()
        .filter(|line| line.len() > 3)
        .map(|line| {
            let path = &line[3..];
            // A rename shows as `old -> new`, the new name is the file now.
            let path = path.rsplit(" -> ").next().unwrap_or(path);
            Change {
                status: line[..2].to_owned(),
                path: path.trim_matches('"').to_owned(),
            }
        })
        .collect()
}

/// Draws the sidebar. `selected` is the index of the highlighted row among
/// the clickable ones, when the sidebar has the keyboard.
pub fn draw(frame: &mut Frame, area: Rect, data: &Data, selected: Option<usize>, scroll: usize) {
    let border = match selected {
        Some(_) => theme::current().accent,
        None => theme::current().subtle,
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(border))
        .title(Span::styled(
            " ⬢ imkr ",
            Style::new()
                .fg(theme::current().accent)
                .add_modifier(Modifier::BOLD),
        ));
    let mut inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    if let Some(bar) = tab_bar(data, inner.width) {
        let bar: Vec<Span> = bar.into_iter().map(|(_, span)| span).collect();
        frame.render_widget(Paragraph::new(Line::from(bar)), Rect { height: 1, ..inner });
        let rows = TAB_BAR_ROWS.min(inner.height);
        inner.y += rows;
        inner.height -= rows;
    }
    let all = lines(data, inner.width);
    let indices = selection_index(&all);
    let rows: Vec<Line> = all
        .into_iter()
        .zip(indices)
        .map(|((line, _), index)| {
            if index.is_some() && index == selected {
                let width = usize::from(inner.width).saturating_sub(line.width());
                let mut line = line;
                line.spans.push(Span::raw(" ".repeat(width)));
                line.patch_style(Style::new().bg(theme::current().subtle))
            } else {
                line
            }
        })
        .collect();
    let scroll = u16::try_from(scroll).unwrap_or(u16::MAX);
    frame.render_widget(Paragraph::new(rows).scroll((scroll, 0)), inner);
}

/// The clickable rows' targets, top to bottom.
pub fn targets(data: &Data) -> Vec<Target> {
    let mut targets: Vec<Target> = lines(data, inner_width(data))
        .into_iter()
        .filter_map(|(_, target)| target)
        .collect();
    // Rows under an agent with the same target are part of it.
    targets.dedup();
    targets
}

/// What the row at `pos` does when clicked, for a sidebar drawn at `area`.
pub fn target_at(data: &Data, area: Rect, pos: Position, scroll: usize) -> Option<Target> {
    let mut inner = Block::bordered().inner(area);
    if !inner.contains(pos) {
        return None;
    }
    if let Some(bar) = tab_bar(data, inner.width) {
        if pos.y == inner.y {
            let col = usize::from(pos.x - inner.x);
            let mut at = 0;
            for (tab, span) in bar {
                at += span.width();
                if col < at {
                    return Some(Target::Tab(tab));
                }
            }
            return None;
        }
        // The empty row under the bar.
        if pos.y < inner.y + TAB_BAR_ROWS {
            return None;
        }
        inner.y += TAB_BAR_ROWS;
    }
    let row = usize::from(pos.y - inner.y) + scroll;
    let lines = lines(data, inner.width);
    let (line, target) = lines.get(row)?;
    // On a session's questions button its questions, beside it the session.
    if let Some(Target::Session(i)) = target {
        let col = usize::from(pos.x - inner.x);
        let chip = questions_chip(data.sessions[*i].questions, data.nerd_font);
        let mut at = 0;
        for span in &line.spans {
            let width = span.width();
            if span.content == chip && (at..at + width).contains(&col) {
                return Some(Target::SessionQuestions(*i));
            }
            at += width;
        }
    }
    *target
}

/// `text` cut to `room` characters with an ellipsis.
fn fit(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_owned();
    }
    if room == 0 {
        return String::new();
    }
    let mut cut: String = text.chars().take(room - 1).collect();
    cut.push('…');
    cut
}

/// A short age like `12s`, `3m` or `2h`.
pub fn age(since: Duration) -> String {
    let secs = since.as_secs();
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// The branch checked out in the repository containing `dir`, or the short
/// commit when detached. Reads `.git` directly instead of running git, since
/// this runs on every redraw.
pub fn git_branch(dir: &Path) -> Option<String> {
    let mut current = Some(dir);
    while let Some(d) = current {
        let git = d.join(".git");
        let head = if git.is_dir() {
            fs::read_to_string(git.join("HEAD")).ok()
        } else if git.is_file() {
            // A worktree: `.git` names the real git directory.
            let pointer = fs::read_to_string(&git).ok()?;
            let gitdir = pointer.trim().strip_prefix("gitdir: ")?;
            fs::read_to_string(d.join(gitdir).join("HEAD")).ok()
        } else {
            None
        };
        if let Some(head) = head {
            let head = head.trim();
            return Some(match head.strip_prefix("ref: refs/heads/") {
                Some(branch) => branch.to_owned(),
                None => head.chars().take(7).collect(),
            });
        }
        current = d.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    /// A session row with nothing on it: here, running, no panes.
    fn row(name: &str) -> SessionRow {
        SessionRow {
            host: None,
            machine: None,
            name: name.into(),
            current: false,
            dots: Vec::new(),
            problem: None,
            offline: false,
            dormant: false,
            by: None,
            depth: 0,
            elsewhere: None,
            keeper: false,
            later: false,
            questions: 0,
            panes: Vec::new(),
        }
    }

    /// A pane in window `window` (named `name`) running `program`, an
    /// agent in `state` or a shell.
    fn leaf(
        pane: PaneId,
        window: u8,
        name: &str,
        program: &str,
        state: Option<AgentState>,
    ) -> PaneLeaf {
        PaneLeaf {
            pane,
            window,
            window_name: name.into(),
            program: program.into(),
            state,
            since: Duration::from_secs(185),
            title: String::new(),
            meta: String::new(),
            focused: false,
        }
    }

    fn data() -> Data {
        Data {
            phones: Vec::new(),
            // This session, with its agent in window 2.
            sessions: vec![SessionRow {
                current: true,
                dots: vec![(AgentState::Blocked, Some(2))],
                panes: vec![PaneLeaf {
                    title: "Fix the login".into(),
                    meta: "opus 5.5 · 300k".into(),
                    ..leaf(7, 2, "api", "claude", Some(AgentState::Blocked))
                }],
                ..row("default")
            }],
            popups: Vec::new(),
            workspaces: vec![
                WorkspaceRow {
                    number: 1,
                    name: "imkr".into(),
                    active: true,
                    state: Some(AgentState::Working),
                    agents: 1,
                },
                WorkspaceRow {
                    number: 2,
                    name: "a-very-long-project-name-indeed".into(),
                    active: false,
                    state: Some(AgentState::Blocked),
                    agents: 2,
                },
            ],
            branch: Some("main".into()),
            changes: vec![Change {
                status: " M".into(),
                path: "src/app.rs".into(),
            }],
            files: None,
            tab: None,
            nerd_font: false,
            compact: false,
            width: DEFAULT_WIDTH,
            view: SessionsView::All,
            machine: None,
        }
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    /// A keeper with six bees (four work, one waits, one is done), the
    /// last with a bee of its own that asks and is idle, then a session
    /// of its own with an agent at work in each of its two windows.
    fn keeper_and_bees() -> Data {
        let mut data = data();
        let bee = |name: &str, state: AgentState, id: PaneId| SessionRow {
            depth: 1,
            dots: vec![(state, Some(1))],
            panes: vec![leaf(id, 1, name, "claude", Some(state))],
            ..row(name)
        };
        data.sessions = vec![
            SessionRow {
                keeper: true,
                dots: vec![(AgentState::Working, Some(1))],
                panes: vec![leaf(1, 1, "imkr", "claude", Some(AgentState::Working))],
                ..row("imkr")
            },
            bee("eins", AgentState::Working, 2),
            bee("zwei", AgentState::Blocked, 3),
            bee("drei", AgentState::Working, 4),
            bee("vier", AgentState::Done, 5),
            bee("fuenf", AgentState::Working, 6),
            bee("sechs", AgentState::Working, 7),
            SessionRow {
                depth: 2,
                questions: 1,
                ..bee("sieben", AgentState::Idle, 8)
            },
            SessionRow {
                dots: vec![
                    (AgentState::Working, Some(1)),
                    (AgentState::Working, Some(2)),
                ],
                panes: vec![
                    leaf(9, 1, "site", "claude", Some(AgentState::Working)),
                    leaf(10, 2, "docs", "codex", Some(AgentState::Working)),
                ],
                ..row("site")
            },
        ];
        data.tab = Some(Tab::Sessions);
        data
    }

    /// The tree's line of the session `name`, as text.
    fn session_text(data: &Data, width: u16, name: &str) -> String {
        tree_text(&lines(data, width))
            .into_iter()
            .find(|l| l.contains(name) && !l.contains('›') && !l.contains("claude"))
            .unwrap_or_else(|| panic!("no line for {name}"))
    }

    /// A session's own agents are a chip each with its window's number,
    /// on its state's colour: two windows at work are two chips.
    #[test]
    fn a_session_shows_a_circle_per_agent_with_its_window() {
        let data = keeper_and_bees();
        assert!(
            session_text(&data, 40, "site").ends_with("1 2"),
            "{}",
            session_text(&data, 40, "site")
        );
        let rows = lines(&data, 40);
        let (line, _) = rows
            .iter()
            .find(|(l, _)| l.to_string().contains("site"))
            .unwrap();
        let dots: Vec<_> = line
            .spans
            .iter()
            .filter(|s| s.content == "1" || s.content == "2")
            .collect();
        assert_eq!(dots.len(), 2);
        let t = theme::current();
        for dot in dots {
            assert_eq!(dot.style, number_chip(state_style(AgentState::Working)));
            assert_eq!(dot.style.bg, Some(t.warning));
            assert_eq!(dot.style.fg, Some(Color::Black));
        }
    }

    /// Each session but the first of its level stands an empty row below
    /// the one above it: between trees an empty row, between a keeper's
    /// bees the keeper's line passing through it, in the keeper's colour.
    /// The rows do nothing on a click; the sessions below
    /// them still get theirs.
    #[test]
    fn sessions_are_set_apart_by_an_empty_row() {
        let data = keeper_and_bees();
        let rows = lines(&data, 40);
        let tree = tree_text(&rows);
        let gaps: Vec<&String> = tree
            .iter()
            .filter(|line| line.chars().all(|c| c == ' ' || c == '│'))
            .collect();
        // Nine sessions, eight gaps: no row before the first.
        assert_eq!(gaps.len(), 8, "{tree:#?}");
        assert!(tree[0].contains("imkr"), "{tree:#?}");
        let row_of = |name: &str| {
            rows.iter()
                .position(|(line, target)| {
                    text(line).contains(name) && matches!(target, Some(Target::Session(_)))
                })
                .unwrap_or_else(|| panic!("{name}: {tree:#?}"))
        };
        // Between the keeper's tree and the next root: nothing at all.
        let site = row_of("site");
        assert_eq!(text(&rows[site - 1].0), "");
        assert_eq!(rows[site - 1].1, None);
        // Between two bees: the keeper's line in the keeper's colour, not
        // red for the bee under it that waits.
        let zwei = row_of("zwei");
        let (gap, target) = &rows[zwei - 1];
        assert_eq!(text(gap).trim_end(), "│");
        assert_eq!(gap.spans[0].style.fg, Some(theme::current().keeper));
        assert_eq!(*target, None);
        // A bee's bee, after its window: the line of its keeper, the last
        // bee's, has ended above.
        let sieben = row_of("sieben");
        assert_eq!(text(&rows[sieben - 1].0).trim_end(), "  │");
        // A click on a gap does nothing, the session under it opens.
        let area = Rect::new(0, 0, 42, 80);
        let click = |row: usize| {
            let y = u16::try_from(row).unwrap() + 1 + TAB_BAR_ROWS;
            target_at(&data, area, Position::new(10, y), 0)
        };
        for row in [site - 1, zwei - 1, sieben - 1] {
            assert_eq!(click(row), None, "{:?}", rows[row]);
        }
        assert_eq!(click(site), Some(Target::Session(8)));
        assert_eq!(click(zwei), Some(Target::Session(2)));
        assert_eq!(click(sieben), Some(Target::Session(7)));
        // The keyboard passes them by: from sieben to its window, its
        // agent, then site.
        let order = targets(&data);
        let at = |target| order.iter().position(|t| *t == target).unwrap();
        assert_eq!(at(Target::Session(8)), at(Target::Session(7)) + 3);
    }

    /// A keeper's row says how its bees are, down to the deepest, in one
    /// mark after its own circles: a bee in the colour of the most urgent
    /// state among them and how many bees are in it. A bee counts only its
    /// own bees, a session with none shows no bee, and one after the tree
    /// is not counted. Questions stay their sessions' own buttons.
    #[test]
    fn a_keeper_shows_how_its_bees_are_in_one_bee() {
        let data = keeper_and_bees();
        // zwei waits for the user: one bee in red, before the four at work.
        assert_eq!(
            session_text(&data, 40, "imkr"),
            "⚑ imkr                              1 ∴1"
        );
        let mark = |data: &Data, name: &str| {
            let rows = lines(data, 40);
            let (line, _) = rows
                .iter()
                .find(|(l, _)| text(l).contains(name) && !text(l).contains("claude"))
                .unwrap_or_else(|| panic!("no line for {name}"));
            line.spans.last().cloned().unwrap()
        };
        assert_eq!(mark(&data, "imkr").style, state_style(AgentState::Blocked));
        // sechs has one bee, idle: grey, its question left to its own button.
        assert!(session_text(&data, 40, "sechs").ends_with("1 ∴1"));
        assert_eq!(
            mark(&data, "sechs").style,
            Style::new().fg(theme::current().muted)
        );
        let eins = session_text(&data, 40, "eins");
        assert!(eins.ends_with('1') && !eins.contains('∴'), "{eins}");
        assert!(session_text(&data, 40, "site").ends_with("1 2"));
        // Narrow, the name gives way and the mark stays whole.
        assert!(session_text(&data, 20, "imkr").ends_with("1 ∴1"));
        // With a Nerd Font it is the bee that marks a bee's session.
        let mut nerd = keeper_and_bees();
        nerd.nerd_font = true;
        assert!(session_text(&nerd, 40, "imkr").ends_with("\u{F0CA0} \u{F0FA1}1"));
    }

    /// The bees' state, most urgent first: waiting for the user, failed,
    /// working, done, idle; the count is of the bees in it, not of their
    /// agents.
    #[test]
    fn the_bee_takes_the_most_urgent_state_of_the_bees() {
        let bee = |states: &[AgentState]| SessionRow {
            depth: 1,
            dots: states.iter().map(|s| (*s, Some(1))).collect(),
            ..row("bee")
        };
        use AgentState::{Background, Blocked, Done, Failed, Idle, Working};
        // The bees' agents' states, and the mark they make.
        type Case<'a> = (&'a [&'a [AgentState]], Option<(AgentState, usize)>);
        let cases: [Case; 9] = [
            (&[], None),
            (&[&[Done], &[Done], &[Idle]], Some((Done, 2))),
            (&[&[Done], &[Working], &[Idle]], Some((Working, 1))),
            // A bee's own most urgent agent is its state; two agents, one bee.
            (&[&[Working, Blocked], &[Working]], Some((Blocked, 1))),
            (&[&[Failed], &[Working], &[Done]], Some((Failed, 1))),
            (&[&[Failed], &[Blocked]], Some((Blocked, 1))),
            (&[&[Idle], &[]], Some((Idle, 2))),
            // In the background counts as working; dim only if all are.
            (
                &[&[Background], &[Background], &[Done]],
                Some((Background, 2)),
            ),
            (&[&[Background], &[Working], &[Done]], Some((Working, 2))),
        ];
        for (n, (bees, want)) in cases.into_iter().enumerate() {
            let bees: Vec<SessionRow> = bees.iter().map(|s| bee(s)).collect();
            assert_eq!(hive_state(&bees), want, "case {n}");
        }
        assert_eq!(hive_style(Done), state_style(Done));
        assert_eq!(hive_style(Background), state_style(Background));
        assert_eq!(hive_style(Idle), Style::new().fg(theme::current().muted));
    }

    /// The legend draws each symbol as the tree does, in the theme in use
    /// and with or without a Nerd Font: a circle per state in its style,
    /// the bee after the circles in its state's, the questions button.
    #[test]
    fn the_legend_draws_the_trees_symbols() {
        let t = theme::Theme {
            accent: Color::Rgb(136, 57, 239),
            ..theme::HONEY
        };
        theme::set(t);
        for nerd in [false, true] {
            let legend = legend_in(nerd);
            let find = |content: &str| {
                legend
                    .iter()
                    .flat_map(|l| &l.spans)
                    .find(|s| s.content == content)
                    .cloned()
                    .unwrap_or_else(|| panic!("{content:?} in {legend:#?}"))
            };
            let one = if nerd { "\u{F0CA0}" } else { "1" };
            let circles: Vec<Style> = legend
                .iter()
                .flat_map(|l| &l.spans)
                .filter(|s| s.content == one)
                .map(|s| s.style)
                .collect();
            let want: Vec<Style> = [
                AgentState::Working,
                AgentState::Background,
                AgentState::Blocked,
                AgentState::Failed,
                AgentState::Done,
                AgentState::Idle,
            ]
            .into_iter()
            .map(|state| dots_in(&[(state, Some(1))], nerd)[0].0)
            .collect();
            assert_eq!(circles, want);
            let bee = if nerd { "\u{F0FA1}" } else { HIVE_MARK };
            assert_eq!(
                find(&format!("{bee}3")).style,
                hive_style(AgentState::Working)
            );
            assert_eq!(
                find(&format!("{bee}1")).style,
                hive_style(AgentState::Blocked)
            );
            assert_eq!(find(&questions_chip(2, nerd)).style.bg, Some(t.accent));
            let keeper = if nerd { "\u{F10F2} name" } else { "⚑ name" };
            assert_eq!(find(keeper).style.fg, Some(t.keeper));
            // The bee before a name is the Nerd Font's alone, in the
            // keeper's colour; its name in the text's.
            // The lines: the colour of what they come from, a keeper's and
            // a window's, no state's.
            let lines = legend
                .iter()
                .find(|l| text(l).contains("a line has the colour of what it comes from"))
                .unwrap_or_else(|| panic!("{legend:#?}"));
            assert_eq!(lines.spans[0].style.fg, Some(t.keeper));
            assert_eq!(lines.spans[1].style.fg, Some(t.workspace(1)));
            assert!(!legend.iter().any(|l| text(l).contains("leads to")));
            let marked = legend.iter().any(|l| text(l).contains("a bee, its bee"));
            assert_eq!(marked, nerd);
            if nerd {
                assert_eq!(find("\u{F0FA1}").style.fg, Some(t.keeper));
                assert_eq!(find(" name").style.fg, None);
            }
        }
        theme::set(theme::HONEY);
    }

    /// A bee at work whose own bee is done: its keeper's bee is yellow for
    /// it (one at work), its own bee green (its bee is done), and the line
    /// to it in the keeper's colour, for a line has the colour of what it
    /// comes from, not of a state.
    #[test]
    fn a_bee_at_work_with_a_bee_that_is_done() {
        let t = apart();
        theme::set(t);
        let agent = |name: &str, state: AgentState, depth: usize, id: PaneId| SessionRow {
            depth,
            dots: vec![(state, Some(1))],
            panes: vec![leaf(id, 1, name, "claude", Some(state))],
            ..row(name)
        };
        let mut data = data();
        data.tab = Some(Tab::Sessions);
        data.sessions = vec![
            SessionRow {
                keeper: true,
                ..agent("imkr", AgentState::Working, 0, 1)
            },
            agent("api", AgentState::Working, 1, 2),
            agent("api-tests", AgentState::Done, 2, 3),
            agent("docs", AgentState::Done, 1, 4),
        ];
        let rows = lines(&data, 40);
        let line = |name: &str| {
            rows.iter()
                .map(|(l, _)| l)
                .find(|l| text(l).contains(name) && !text(l).contains("claude"))
                .unwrap_or_else(|| panic!("{name}"))
        };
        let mark = |name: &str| line(name).spans.last().cloned().unwrap();
        assert_eq!(mark(" imkr").content, "∴1");
        assert_eq!(mark(" imkr").style, hive_style(AgentState::Working));
        assert_eq!(mark(" api ").content, "∴1");
        assert_eq!(mark(" api ").style, hive_style(AgentState::Done));
        let joint = line(" api ")
            .spans
            .iter()
            .find(|s| s.content.contains('├'))
            .unwrap();
        assert_eq!(joint.style.fg, Some(t.keeper));
        theme::set(theme::HONEY);
    }

    /// In a window of two panes the lines to its panes have the window's
    /// colour, whatever its agents do; the line to the window that of its
    /// session, a session of its own: the text's.
    #[test]
    fn a_windows_panes_hang_on_lines_in_its_colour() {
        let t = theme::current();
        let mut data = data();
        data.tab = Some(Tab::Sessions);
        data.sessions = vec![SessionRow {
            dots: vec![(AgentState::Blocked, Some(1))],
            panes: vec![
                leaf(1, 1, "web", "claude", Some(AgentState::Blocked)),
                leaf(2, 1, "web", "zsh", None),
            ],
            ..row("split")
        }];
        let rows = lines(&data, 40);
        let joint = |text: &str| {
            let (line, _) = rows
                .iter()
                .find(|(l, _)| l.to_string().contains(text))
                .unwrap_or_else(|| panic!("{text}"));
            line.spans
                .iter()
                .find(|s| !s.content.trim().is_empty())
                .unwrap()
                .style
                .fg
        };
        assert_eq!(joint("2 panes"), None);
        assert_eq!(joint("◆ claude"), Some(t.workspace(1)));
        assert_eq!(joint("$ zsh"), Some(t.workspace(1)));
    }

    /// Bug #1804: a bee waiting for a job in the background counts with
    /// the working ones in its keeper's mark, not as done and not apart;
    /// its own circle has its own style.
    #[test]
    fn a_bee_waiting_in_the_background_counts_as_working() {
        let mut data = keeper_and_bees();
        data.sessions.retain(|s| s.name != "zwei");
        let fuenf = data
            .sessions
            .iter_mut()
            .find(|s| s.name == "fuenf")
            .unwrap();
        fuenf.dots = vec![(AgentState::Background, Some(1))];
        // Four at work, fuenf among them.
        assert!(session_text(&data, 40, "imkr").ends_with("1 ∴4"));
        let rows = lines(&data, 40);
        let (line, _) = rows
            .iter()
            .find(|(l, _)| l.to_string().contains("fuenf"))
            .unwrap();
        let circle = line.spans.iter().find(|s| s.content == "1").unwrap();
        assert_eq!(
            circle.style,
            number_chip(state_style(AgentState::Background))
        );
    }

    #[test]
    fn rows_fit_and_click_to_their_target() {
        let rows = lines(&data(), 28);
        for (line, _) in &rows {
            assert!(line.width() <= 28, "{:?} too wide", text(line));
        }
        let texts: Vec<String> = rows.iter().map(|(l, _)| text(l)).collect();
        assert!(texts[1].starts_with("▸ 1 imkr") && texts[1].ends_with("✢ 1"));
        assert!(texts[2].contains('…') && texts[2].ends_with("◆ 2"));
        assert_eq!(rows[2].1, Some(Target::Workspace(2)));
        // The agent's window on a line of its own, the agent under it.
        let window = texts
            .iter()
            .position(|t| t.starts_with("└ 2 api") && t.ends_with("1 pane"))
            .unwrap_or_else(|| panic!("{texts:#?}"));
        assert_eq!(rows[window].1, Some(Target::Workspace(2)));
        let agent = window + 1;
        assert!(texts[agent].starts_with("  └ ◆ claude"), "{texts:#?}");
        assert!(texts[agent].ends_with("3m"));
        assert_eq!(rows[agent].1, Some(Target::Pane(7)));
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("Git") && t.contains("main"))
        );
        assert_eq!(texts.last().unwrap(), " M src/app.rs");
        assert_eq!(rows.last().unwrap().1, Some(Target::Change(0)));
    }

    #[test]
    fn click_positions_map_to_rows() {
        let area = Rect::new(70, 0, 30, 20);
        let data = data();
        // Row 0 is the heading, row 1 workspace 1, inside the border.
        assert_eq!(
            target_at(&data, area, Position::new(72, 2), 0),
            Some(Target::Workspace(1))
        );
        assert_eq!(target_at(&data, area, Position::new(72, 1), 0), None);
        assert_eq!(target_at(&data, area, Position::new(70, 2), 0), None);
        // Scrolled down one row, the same place is workspace 2.
        assert_eq!(
            target_at(&data, area, Position::new(72, 2), 1),
            Some(Target::Workspace(2))
        );
    }

    #[test]
    fn targets_list_workspaces_then_agents() {
        assert_eq!(
            targets(&data()),
            vec![
                Target::Workspace(1),
                Target::Workspace(2),
                Target::SessionsView,
                Target::Workspace(2),
                Target::Pane(7),
                Target::Change(0)
            ]
        );
    }

    #[test]
    fn parses_git_status() {
        let changes =
            parse_changes(" M src/app.rs\n?? notes.md\nR  old.rs -> new.rs\nD  gone.rs\n");
        let paths: Vec<&str> = changes.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, vec!["src/app.rs", "notes.md", "new.rs", "gone.rs"]);
        assert_eq!(changes[1].status, "??");
    }

    #[test]
    fn ages() {
        assert_eq!(age(Duration::from_secs(12)), "12s");
        assert_eq!(age(Duration::from_secs(185)), "3m");
        assert_eq!(age(Duration::from_secs(7300)), "2h");
    }

    #[test]
    fn finds_the_branch_of_this_repository() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(git_branch(&here).is_some());
        assert_eq!(git_branch(Path::new("/")), None);
    }

    #[test]
    fn file_tree_rows_indent_and_scroll_into_view() {
        let entry = |name: &str, depth, dir, open| Entry {
            path: name.into(),
            name: name.into(),
            depth,
            dir,
            open,
            changed: false,
        };
        let mut data = data();
        data.files = Some((
            "imkr".into(),
            vec![
                entry("src", 0, true, true),
                entry("app.rs", 1, false, false),
            ],
        ));
        let rows = lines(&data, 28);
        let texts: Vec<String> = rows.iter().map(|(l, _)| text(l)).collect();
        assert!(texts.iter().any(|t| t == "Files imkr"));
        assert!(texts.iter().any(|t| t == "▾ src/"));
        assert_eq!(texts.last().unwrap(), "    app.rs");
        assert_eq!(rows.last().unwrap().1, Some(Target::File(1)));
        // The last clickable row, in a sidebar of 5 rows, needs scrolling.
        let last = targets(&data).len() - 1;
        let scroll = scroll_to_show(&data, 5, last, 0);
        assert_eq!(scroll, rows.len() - 5);
        assert_eq!(scroll_to_show(&data, 5, 0, scroll), 0);
    }

    #[test]
    fn sessions_are_grouped_by_machine_and_clickable() {
        let session = |host: Option<&str>, name: &str, current| SessionRow {
            host: host.map(str::to_owned),
            machine: host.map(|h| format!("⇄ {h}")),
            current,
            ..row(name)
        };
        let mut data = data();
        data.sessions = vec![
            // One agent done, one still working: both counted, in the
            // colour of the working one.
            SessionRow {
                dots: vec![(AgentState::Working, Some(1)), (AgentState::Done, Some(2))],
                ..session(None, "default", true)
            },
            session(Some("workstation"), "brain", false),
            SessionRow {
                problem: Some("not reachable".into()),
                ..session(Some("gpu-box"), "", false)
            },
        ];
        let rows: Vec<(String, Option<Target>)> = lines(&data, 28)
            .into_iter()
            .map(|(line, target)| (line.to_string(), target))
            .collect();
        let find = |text: &str| rows.iter().find(|(line, _)| line.contains(text)).cloned();
        assert!(find("Sessions").is_some());
        // This session is not a target, the other machine's is.
        assert_eq!(find("default").unwrap().1, None);
        // Its agent's circle, with its window's number: 2.
        assert!(find("default").unwrap().0.ends_with("2 "), "{rows:#?}");
        let dots = [
            (AgentState::Working, Some(3)),
            (AgentState::Working, Some(3)),
            (AgentState::Done, Some(12)),
            (AgentState::Idle, None),
        ];
        let dots: Vec<String> = agent_dots(&dots).into_iter().map(|(_, d)| d).collect();
        assert_eq!(dots, ["3", " ", "3", " ", "●12 ", "● "]);
        // With a Nerd Font, round circles: 1 is U+F0CA0, 3 two each later.
        let round: Vec<String> = dots_in(&[(AgentState::Working, Some(3))], true)
            .into_iter()
            .map(|(_, d)| d)
            .collect();
        assert_eq!(round, ["\u{F0CA4} "]);
        assert!(find("⇄ workstation").is_some());
        assert_eq!(find("brain").unwrap().1, Some(Target::Session(1)));
        assert_eq!(find("not reachable").unwrap().1, None);
    }

    /// A session started for another hangs from it; one whose
    /// orchestrator is elsewhere or gone says so underneath, and that line
    /// goes to the same session.
    #[test]
    fn worker_sessions_sit_under_their_orchestrator() {
        let mut data = data();
        data.sessions = vec![
            SessionRow {
                current: true,
                keeper: true,
                questions: 2,
                ..row("imker")
            },
            SessionRow {
                depth: 1,
                later: true,
                ..row("worker")
            },
            SessionRow {
                by: Some("by laptop:imker/0 — gone".into()),
                ..row("lonely")
            },
        ];
        let rows: Vec<(String, Option<Target>)> = lines(&data, 32)
            .into_iter()
            .map(|(line, target)| (line.to_string(), target))
            .collect();
        let find = |text: &str| rows.iter().find(|(line, _)| line.contains(text)).cloned();
        // One marked "later at the computer" carries ◷, on its
        // orchestrator's line.
        assert!(find("└ ◷ worker").is_some(), "{rows:#?}");
        // A keeper's session carries its mark.
        // And its open questions to the user.
        // A click on them opens them.
        assert_eq!(find(" ?2  ⚑ imker").unwrap().1, Some(Target::Questions));
        assert_eq!(find("└ ◷ worker").unwrap().1, Some(Target::Session(1)));
        // No line in for the one whose orchestrator is not above it.
        assert!(
            rows.iter().any(|(line, _)| line.starts_with("lonely")),
            "{rows:#?}"
        );
        let orphan = find("by laptop:imker/0 — gone").unwrap();
        assert_eq!(orphan.1, Some(Target::Session(2)));
    }

    /// A worker from another machine sits under its orchestrator, in its
    /// group, and names its own machine; clicking it goes there.
    #[test]
    fn workers_from_other_machines_name_their_machine() {
        let mut data = data();
        let row = |host: Option<&str>, name: &str, depth, elsewhere: Option<&str>| SessionRow {
            host: host.map(str::to_owned),
            machine: Some("⌂ laptop".into()),
            dots: vec![(AgentState::Working, Some(1))],
            depth,
            elsewhere: elsewhere.map(str::to_owned),
            keeper: depth == 0,
            ..row(name)
        };
        data.sessions = vec![
            row(None, "imker", 0, None),
            row(
                Some("workstation"),
                "brain-waechter",
                1,
                Some("workstation"),
            ),
            row(None, "kurz", 1, None),
        ];
        let rows: Vec<(String, Option<Target>)> = lines(&data, 40)
            .into_iter()
            .map(|(line, target)| (line.to_string(), target))
            .collect();
        let at = |text: &str| rows.iter().position(|(line, _)| line.contains(text));
        let bee = at("├ brain-waechter · workstation").expect("in the line");
        assert_eq!(rows[bee].1, Some(Target::Session(1)));
        // Its state shows as for every other session.
        assert!(rows[bee].0.contains('1'), "{rows:#?}");
        // One heading for the group, and no group of its own.
        assert_eq!(rows.iter().filter(|(l, _)| l.contains("laptop")).count(), 1);
        assert!(!rows.iter().any(|(l, _)| l.trim() == "⇄ workstation"));
        assert!(at("imker") < Some(bee) && Some(bee) < at("└ kurz"));
    }

    #[test]
    fn agents_are_grouped_the_same_on_every_machine() {
        let other = |machine: &str, session: &str| SessionRow {
            machine: Some(machine.into()),
            host: machine.starts_with('⌂').then(|| "omarchy".to_owned()),
            panes: vec![leaf(1, 1, "d", "claude", Some(AgentState::Idle))],
            ..row(session)
        };
        let mut data = data();
        // On workstation, in deploy-tui, the user sitting at omarchy.
        data.sessions = vec![
            SessionRow {
                current: true,
                ..other("⇄ workstation", "deploy-tui")
            },
            other("⇄ workstation", "deploy-web"),
            other("⌂ omarchy", "imkr"),
        ];
        let text: Vec<String> = lines(&data, 30)
            .into_iter()
            .map(|(line, _)| line.to_string())
            .collect();
        let at = |needle: &str| text.iter().position(|l| l.contains(needle)).unwrap();
        // The user's machine first, then the others; this session in its
        // place, not on top.
        assert!(at("⌂ omarchy") < at("⇄ workstation"), "{text:#?}");
        assert!(at("imkr") < at("deploy-tui"));
        assert!(at("deploy-tui") < at("deploy-web"));
        // Each session's window under it, its agent under that.
        assert!(text[at("deploy-web") + 1].contains("1 d"), "{text:#?}");
        assert!(
            text[at("deploy-web") + 2].contains("└ ✓ claude"),
            "{text:#?}"
        );
    }

    /// A keeper's session leads its machine as the list comes, marked.
    #[test]
    fn keepers_agents_lead_their_machine() {
        let mut data = data();
        data.sessions = ["zz-keeper", "bee"]
            .into_iter()
            .map(|session| SessionRow {
                machine: Some("⇄ workstation".into()),
                keeper: session == "zz-keeper",
                panes: vec![leaf(1, 1, "d", "claude", Some(AgentState::Idle))],
                ..row(session)
            })
            .collect();
        let text: Vec<String> = lines(&data, 30)
            .into_iter()
            .map(|(line, _)| line.to_string())
            .collect();
        let at = |needle: &str| text.iter().position(|l| l.contains(needle));
        let keeper = at("⚑ zz-keeper").expect("marked");
        assert!(keeper < at("└ bee").unwrap(), "{text:#?}");
    }

    /// Every session's open questions stand at its line as `?N`, keeper
    /// or not; a click on this session's opens them, on another's goes
    /// there. None, no mark and no target.
    #[test]
    fn a_sessions_questions_stand_at_its_agents() {
        let mut data = data();
        data.sessions = vec![SessionRow {
            current: true,
            questions: 3,
            ..row("imker")
        }];
        let rows: Vec<(String, Option<Target>)> = lines(&data, 32)
            .into_iter()
            .map(|(line, target)| (line.to_string(), target))
            .collect();
        let line = rows.iter().find(|(l, _)| l.starts_with(" ?3  imker"));
        assert_eq!(
            line.map(|r| r.1),
            Some(Some(Target::Questions)),
            "{rows:#?}"
        );
        // Beside another session: at its line.
        data.sessions.push(SessionRow {
            questions: 2,
            ..row("bee")
        });
        let rows: Vec<(String, Option<Target>)> = lines(&data, 32)
            .into_iter()
            .map(|(line, target)| (line.to_string(), target))
            .collect();
        let other = rows.iter().find(|(l, _)| l.starts_with(" ?2  bee"));
        assert_eq!(
            other.map(|r| r.1),
            Some(Some(Target::Session(1))),
            "{rows:#?}"
        );
        data.sessions[0].questions = 0;
        data.sessions[1].questions = 0;
        let rows: Vec<(String, Option<Target>)> = lines(&data, 32)
            .into_iter()
            .map(|(line, target)| (line.to_string(), target))
            .collect();
        let head = rows.iter().find(|(l, _)| l.starts_with("imker"));
        assert_eq!(head.map(|r| r.1), Some(None), "{rows:#?}");
        assert!(!rows.iter().any(|(l, _)| l.contains('?')), "{rows:#?}");
    }

    /// A session's open questions are a button: the accent behind them,
    /// with or without a Nerd Font, and a click on it opens them. The bee
    /// for the bees under a session is text, and a click on it goes to the
    /// session. Under this session only, the key that
    /// opens its questions; a click there opens them too.
    #[test]
    fn a_sessions_questions_are_a_button_and_its_key_stands_under_it() {
        let t = theme::current();
        let mut data = data();
        data.tab = Some(Tab::Sessions);
        let bee = |name: &str| SessionRow {
            depth: 1,
            questions: 1,
            ..row(name)
        };
        data.sessions = vec![
            SessionRow {
                current: true,
                keeper: true,
                questions: 2,
                ..row("imkr")
            },
            bee("docs"),
            SessionRow {
                keeper: true,
                questions: 1,
                ..row("site")
            },
            bee("hero"),
        ];
        let area = Rect::new(0, 0, 40, 20);
        for nerd_font in [false, true] {
            data.nerd_font = nerd_font;
            let width = Block::bordered().inner(area).width;
            let rows = lines(&data, width);
            let row_of = |name: &str| {
                rows.iter()
                    .position(|(line, _)| text(line).contains(name))
                    .unwrap_or_else(|| panic!("{name}: {rows:#?}"))
            };
            // The span `matches` picks on row `y`, and the column it starts at.
            let span_at = |y: usize, matches: &dyn Fn(&Span) -> bool| {
                let mut col = 0;
                for span in &rows[y].0.spans {
                    if matches(span) {
                        return (col, span.clone());
                    }
                    col += span.width();
                }
                panic!("not on row {y}: {:#?}", rows[y]);
            };
            let click = |x: usize, y: usize| {
                // Down past the border and the tab bar's rows, one cell in
                // for the border.
                let pos =
                    Position::new(u16::try_from(x + 1).unwrap(), u16::try_from(y + 3).unwrap());
                target_at(&data, area, pos, 0)
            };
            let button = Style::new()
                .fg(t.on_accent)
                .bg(t.accent)
                .add_modifier(Modifier::BOLD);
            for (name, n) in [("imkr", 2), ("docs", 1), ("site", 1), ("hero", 1)] {
                let y = row_of(&format!(" {name}"));
                let (_, chip) = span_at(y, &|s| s.content == questions_chip(n, nerd_font));
                assert_eq!(chip.style, button, "{name}");
            }
            // Another session's button opens its questions, its name goes
            // there.
            let site = row_of("site");
            let (x, chip) = span_at(site, &|s| s.content == questions_chip(1, nerd_font));
            assert_eq!(click(x, site), Some(Target::SessionQuestions(2)));
            assert_eq!(
                click(x + chip.width() - 1, site),
                Some(Target::SessionQuestions(2))
            );
            assert_eq!(click(x + chip.width() + 2, site), Some(Target::Session(2)));
            // Its bee for hero is text, not a button, and does not
            // count hero's question: that is hero's own button.
            let bee = if nerd_font { "\u{F0FA1}1" } else { "∴1" };
            let (x, mark) = span_at(site, &|s| s.content == bee);
            assert_eq!(mark.style.bg, None, "{mark:?}");
            assert_eq!(click(x, site), Some(Target::Session(2)));
            assert_eq!(text(&rows[site].0).matches('1').count(), 2, "{rows:#?}");
            // The key under this session's line, nowhere else.
            let keys: Vec<usize> = rows
                .iter()
                .enumerate()
                .filter(|(_, (line, _))| text(line).contains("Ctrl+B K answers"))
                .map(|(y, _)| y)
                .collect();
            assert_eq!(keys, [row_of(" imkr") + 1], "{rows:#?}");
            let (_, key) = span_at(keys[0], &|s| s.content == "Ctrl+B K");
            assert_eq!(key.style.fg, Some(t.accent));
            assert_eq!(rows[keys[0]].1, Some(Target::Questions));
        }
        // Without questions, neither the button nor the key.
        for session in &mut data.sessions {
            session.questions = 0;
        }
        let rows = lines(&data, 38);
        assert!(
            !rows.iter().any(|(line, _)| {
                let text = text(line);
                text.contains('?') || text.contains("Ctrl+B K")
            }),
            "{rows:#?}"
        );
    }

    /// In the list of sessions a click on another session's `?N` opens
    /// its questions; the rest of its row goes there, as before.
    #[test]
    fn a_click_on_another_sessions_mark_opens_its_questions() {
        let mut data = data();
        data.sessions = vec![
            SessionRow {
                current: true,
                ..row("default")
            },
            SessionRow {
                questions: 1,
                ..row("plain")
            },
        ];
        let area = Rect::new(0, 0, 34, 40);
        let width = Block::bordered().inner(area).width;
        let text: Vec<String> = lines(&data, width)
            .into_iter()
            .map(|(line, _)| line.to_string())
            .collect();
        let y = text
            .iter()
            .position(|l| l.contains(" ?1  plain"))
            .expect("?1 plain");
        let x = text[y].chars().position(|c| c == '?').unwrap();
        let at = |x: usize| {
            let pos = Position::new(u16::try_from(x + 1).unwrap(), u16::try_from(y + 1).unwrap());
            target_at(&data, area, pos, 0)
        };
        assert_eq!(at(x), Some(Target::SessionQuestions(1)), "{text:#?}");
        assert_eq!(at(x + 1), Some(Target::SessionQuestions(1)));
        assert_eq!(at(x + 4), Some(Target::Session(1)), "the name goes there");
        assert_eq!(at(x + 8), Some(Target::Session(1)));
    }

    /// Behind tabs only the open section shows, under a tab bar that
    /// fits the sidebar; the tabs that are not open say what needs the
    /// user in them, so nothing is hidden. A click on a tab opens it, the
    /// rows under the bar keep their targets.
    #[test]
    fn tabs_show_one_section_and_mark_the_others() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut data = data();
        data.files = Some(("imkr".into(), Vec::new()));
        data.sessions[0].questions = 2;
        data.tab = Some(Tab::Git);
        let text =
            |data: &Data| -> Vec<String> { lines(data, 28).iter().map(|(l, _)| text(l)).collect() };
        let bar = |data: &Data| -> String {
            tab_bar(data, 28)
                .unwrap()
                .iter()
                .map(|(_, span)| span.content.to_string())
                .collect()
        };
        // Git open: its rows only; window 2's agent waits (◆), a session
        // asks two questions and its agent waits too.
        assert_eq!(text(&data), ["Git  main", " M src/app.rs"]);
        // The shut Sessions tab as a shut row: the questions button and a
        // red bee for the one session waiting; too wide with them, the bar
        // gives up the room between its tabs.
        assert_eq!(bar(&data), " Win◆ Sess ?2 ∴1 Git Files");
        assert!(bar(&data).chars().count() <= 28);
        let part = |content: &str| {
            tab_bar(&data, 28)
                .unwrap()
                .into_iter()
                .find(|(_, span)| span.content == content)
                .unwrap()
                .1
                .style
        };
        assert_eq!(part(" ?2 ").bg, Some(theme::current().accent));
        assert_eq!(part("∴1"), hive_style(AgentState::Blocked));
        data.tab = Some(Tab::Sessions);
        assert_eq!(bar(&data), " Win◆  Sess  Git1  Files ");
        let rows = text(&data);
        assert_eq!(rows[0], "Sessions               all ▾", "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("◆ claude")), "{rows:#?}");
        assert!(
            !rows
                .iter()
                .any(|r| r.starts_with("Windows") || r.starts_with("Git"))
        );
        // The open tab stands out.
        let open = tab_bar(&data, 28)
            .unwrap()
            .into_iter()
            .find(|(tab, _)| *tab == Tab::Sessions)
            .unwrap()
            .1;
        assert!(open.style.add_modifier.contains(Modifier::REVERSED));
        // A click on a tab opens it; under the bar an empty row that does
        // nothing, the rows below it.
        let area = Rect::new(0, 0, 30, 20);
        let click = |x, y| target_at(&data, area, Position::new(x, y), 0);
        assert_eq!(click(2, 1), Some(Target::Tab(Tab::Windows)));
        assert_eq!(click(9, 1), Some(Target::Tab(Tab::Sessions)));
        assert_eq!(click(15, 1), Some(Target::Tab(Tab::Git)));
        assert_eq!(click(22, 1), Some(Target::Tab(Tab::Files)));
        assert_eq!(click(28, 1), None, "past the last tab");
        assert_eq!(click(2, 2), None, "the row under the bar");
        assert_eq!(click(5, 3), Some(Target::SessionsView), "the heading");
        let agent = rows.iter().position(|r| r.contains("◆ claude")).unwrap();
        let y = u16::try_from(agent).unwrap() + 3;
        assert_eq!(click(5, y), Some(Target::Pane(7)));
        // Drawn: the bar, an empty row, the open section's heading.
        let drawn = |data: &Data| {
            let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
            terminal
                .draw(|frame| draw(frame, area.intersection(frame.area()), data, None, 0))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..8)
                .map(|y| {
                    (1..29)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect::<String>()
                        .trim_end()
                        .to_owned()
                })
                .collect::<Vec<String>>()
        };
        let screen = drawn(&data);
        assert_eq!(screen[1].trim(), "Win◆  Sess  Git1  Files", "{screen:#?}");
        assert_eq!(screen[2], "", "{screen:#?}");
        assert!(screen[3].starts_with("Sessions"), "{screen:#?}");
        // Scrolled, the row stays and the bar keeps its distance.
        assert_eq!(max_scroll(&data, 6), rows.len() - 4, "four rows scroll");
        // A tab with nothing to show is left out, and asked for, the first
        // shows instead.
        data.files = None;
        data.branch = None;
        data.changes.clear();
        data.tab = Some(Tab::Git);
        assert_eq!(tabs(&data), [Tab::Windows, Tab::Sessions]);
        assert_eq!(text(&data)[0], "Windows");
        // One under the other: no bar, every section.
        data.tab = None;
        assert!(tab_bar(&data, 28).is_none());
        let rows = text(&data);
        assert!(
            rows.contains(&"Windows".to_owned()) && rows.iter().any(|r| r.starts_with("Sessions"))
        );
    }

    /// The sessions as the app draws them: machine, sessions, windows
    /// and panes, a keeper's bees under it, a keeper started by a keeper
    /// at the root with who started it underneath; a window of one pane
    /// on one line, a window of more with its panes under it. Each pane
    /// goes there, this session's to its pane here.
    /// The sessions of `the_session_tree_draws_like_the_apps`: a keeper
    /// with a bee, a keeper started by it with one, another machine's
    /// session and a machine that does not answer.
    fn app_like_tree() -> Data {
        let here = |name: &str| SessionRow {
            machine: Some("⌂ codingmachine".into()),
            ..row(name)
        };
        let agent = |pane, window, name: &str, state, title: &str| PaneLeaf {
            title: title.into(),
            since: Duration::from_secs(40),
            ..leaf(pane, window, name, "claude", Some(state))
        };
        let mut data = data();
        data.sessions = vec![
            SessionRow {
                current: true,
                keeper: true,
                questions: 1,
                dots: vec![(AgentState::Working, Some(1))],
                panes: vec![
                    PaneLeaf {
                        focused: true,
                        meta: "opus 5.5 · 300k".into(),
                        ..agent(0, 1, "imkr", AgentState::Working, "Orchestrating")
                    },
                    leaf(1, 2, "imkr", "zsh", None),
                    agent(2, 3, "docs", AgentState::Idle, ""),
                    leaf(3, 3, "docs", "zsh", None),
                ],
                ..here("imkr")
            },
            SessionRow {
                depth: 1,
                dots: vec![(AgentState::Blocked, Some(1))],
                panes: vec![agent(4, 1, "android", AgentState::Blocked, "")],
                ..here("android")
            },
            SessionRow {
                keeper: true,
                by: Some("by laravel-rust/0".into()),
                panes: vec![agent(5, 1, "starter", AgentState::Working, "")],
                ..here("starter")
            },
            SessionRow {
                depth: 1,
                panes: vec![leaf(6, 1, "docs", "zsh", None)],
                ..here("docs")
            },
            SessionRow {
                host: Some("laptop".into()),
                machine: Some("⇄ laptop".into()),
                panes: vec![agent(7, 1, "site", AgentState::Working, "")],
                ..row("site")
            },
            SessionRow {
                host: Some("gpu".into()),
                machine: Some("⇄ gpu".into()),
                problem: Some("not reachable".into()),
                ..row("")
            },
        ];
        data
    }

    /// A keeper with three bees, one with a bee of its own, a window of two
    /// panes, an agent in every state, and a session of its own after it.
    fn big_tree() -> Data {
        let here = |name: &str| SessionRow {
            machine: Some("⌂ codingmachine".into()),
            ..row(name)
        };
        let agent = |pane, window, name: &str, state| PaneLeaf {
            since: Duration::from_secs(40),
            ..leaf(pane, window, name, "claude", Some(state))
        };
        let bee = |name: &str, depth, pane, state| SessionRow {
            depth,
            dots: vec![(state, Some(1))],
            panes: vec![agent(pane, 1, name, state)],
            ..here(name)
        };
        let mut data = data();
        data.tab = Some(Tab::Sessions);
        data.sessions = vec![
            SessionRow {
                keeper: true,
                dots: vec![
                    (AgentState::Blocked, Some(2)),
                    (AgentState::Working, Some(1)),
                    (AgentState::Done, Some(3)),
                ],
                panes: vec![
                    agent(0, 1, "imkr", AgentState::Working),
                    agent(1, 2, "web", AgentState::Blocked),
                    leaf(2, 2, "web", "zsh", None),
                    agent(3, 3, "docs", AgentState::Done),
                ],
                ..here("imkr")
            },
            bee("api", 1, 4, AgentState::Working),
            bee("api-tests", 2, 5, AgentState::Failed),
            bee("review", 1, 6, AgentState::Idle),
            bee("notes", 1, 7, AgentState::Done),
            SessionRow {
                panes: vec![leaf(8, 1, "site", "zsh", None)],
                ..here("site")
            },
        ];
        data
    }

    /// A theme in which the keeper's colour is neither the working state's
    /// nor the accent, so a line in the wrong one of them shows.
    fn apart() -> theme::Theme {
        theme::Theme {
            accent: Color::Rgb(136, 57, 239),
            keeper: Color::Rgb(223, 142, 29),
            ..theme::HONEY
        }
    }

    /// Bastian's rule A (14.12.2026) for the tree's lines: a line has the
    /// colour of what it comes from, all along, through empty rows and in
    /// its joints: a machine's its cyan, a keeper's and a bee's the
    /// keeper's, a window's the window's, a session of its own the text's.
    /// A state colours no line. Each `│`, `├` and `└` is checked against
    /// the row it hangs from: the nearest above whose text starts in its
    /// column.
    #[test]
    fn every_piece_of_a_line_has_the_colour_of_what_it_comes_from() {
        let t = apart();
        theme::set(t);
        for (nerd_font, compact) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut data = big_tree();
            data.nerd_font = nerd_font;
            data.compact = compact;
            let rows = lines(&data, 40);
            let start = rows
                .iter()
                .position(|(line, _)| line.to_string().starts_with("Sessions"))
                .unwrap()
                + 1;
            let tree = &rows[start..start + tree_text(&rows).len()];
            // Each row's rail cells, two wide: (char, colour).
            let rails: Vec<Vec<(char, Option<Color>)>> = tree
                .iter()
                .map(|(line, _)| {
                    let cells: Vec<(char, Option<Color>)> = line
                        .spans
                        .iter()
                        .flat_map(|s| s.content.chars().map(move |c| (c, s.style.fg)))
                        .collect();
                    cells
                        .chunks(2)
                        .take_while(|pair| {
                            matches!(pair[0].0, '│' | '├' | '└' | ' ')
                                && pair.get(1).is_some_and(|c| c.0 == ' ')
                        })
                        .map(|pair| pair[0])
                        .collect()
                })
                .collect();
            // The colour lines from a row take, by what the row is.
            let origin = |y: usize| -> Option<Color> {
                let text = tree[y].0.to_string();
                if text.contains("codingmachine") {
                    Some(t.cyan)
                } else if text.contains(" pane") {
                    // A window's line: its colour, by its number.
                    let number = text
                        .split_whitespace()
                        .find_map(|word| word.parse::<u8>().ok())
                        .unwrap();
                    Some(t.workspace(number))
                } else if ["imkr", "api", "review", "notes"]
                    .iter()
                    .any(|name| text.contains(name))
                {
                    Some(t.keeper)
                } else {
                    assert!(text.contains("site"), "{text}");
                    None
                }
            };
            // A row a line can come from: its text starts in column `x`,
            // after a joint or at the left edge.
            let starts_at = |y: usize, x: usize| {
                rails[y].len() == x
                    && (x == 0 || matches!(rails[y][x - 1].0, '├' | '└'))
                    && !tree[y].0.to_string().trim().is_empty()
            };
            let mut checked = 0;
            let mut colours = Vec::new();
            for (y, row) in rails.iter().enumerate() {
                for (x, &(c, colour)) in row.iter().enumerate() {
                    if c == ' ' {
                        continue;
                    }
                    let from = (0..y)
                        .rev()
                        .find(|&above| starts_at(above, x))
                        .unwrap_or_else(|| panic!("row {y}, column {x}: from nowhere"));
                    assert_eq!(
                        colour,
                        origin(from),
                        "row {y}, column {x} ({c}) comes from row {from}: {:#?}",
                        tree_text(&rows)
                    );
                    if !colours.contains(&colour) {
                        colours.push(colour);
                    }
                    checked += 1;
                }
            }
            assert!(checked > 30, "{checked}");
            // The machine's, the keeper's, the windows' and the session's:
            // every window's in the app's tree, in the compact one only the
            // window of two panes has a line.
            // (Window 3's is the machine's cyan in this theme.)
            let windows: &[u8] = if compact { &[2] } else { &[1, 2, 3] };
            let mut wanted = vec![Some(t.cyan), Some(t.keeper), None];
            for &n in windows {
                if !wanted.contains(&Some(t.workspace(n))) {
                    wanted.push(Some(t.workspace(n)));
                }
            }
            colours.sort_by_key(|c| format!("{c:?}"));
            wanted.sort_by_key(|c| format!("{c:?}"));
            assert_eq!(colours, wanted);
        }
        theme::set(theme::HONEY);
    }

    /// The session tree's lines in `rows`, after its heading, the empty
    /// ones between sessions too, up to the next section.
    fn tree_text(rows: &[Row]) -> Vec<String> {
        let start = rows
            .iter()
            .position(|(line, _)| line.to_string().starts_with("Sessions"))
            .unwrap();
        let text: Vec<String> = rows[start + 1..]
            .iter()
            .map(|(line, _)| line.to_string().trim_end().to_owned())
            .collect();
        // An empty line before a heading ends the tree.
        let end = (0..text.len())
            .find(|&i| {
                text[i].is_empty()
                    && text.get(i + 1).is_none_or(|next| {
                        ["Phones", "Git", "Files"]
                            .iter()
                            .any(|h| next.starts_with(h))
                    })
            })
            .unwrap_or(text.len());
        text[..end].to_vec()
    }

    /// The family is the tree the user's session sits in: a keeper with
    /// its bees, from any of them, a keeper started by a keeper heading a
    /// tree of its own, a session on its own alone, and a bee from another
    /// machine under its keeper here.
    #[test]
    fn the_family_is_the_tree_the_session_sits_in() {
        let mut data = app_like_tree();
        let current = |data: &mut Data, at: usize| {
            for (i, s) in data.sessions.iter_mut().enumerate() {
                s.current = i == at;
            }
        };
        // imkr (keeper), android (its bee) | starter (keeper), docs (its bee).
        assert_eq!(family(&data.sessions), Some(0..2));
        current(&mut data, 1);
        assert_eq!(family(&data.sessions), Some(0..2), "a bee: its keeper too");
        current(&mut data, 3);
        assert_eq!(family(&data.sessions), Some(2..4));
        current(&mut data, 2);
        assert_eq!(family(&data.sessions), Some(2..4), "its own tree");
        // A bee whose keeper is gone stands on its own: alone.
        data.sessions.insert(
            4,
            SessionRow {
                current: true,
                by: Some("by imker/0 (gone)".into()),
                machine: Some("⌂ codingmachine".into()),
                ..row("orphan")
            },
        );
        current(&mut data, 4);
        assert_eq!(family(&data.sessions), Some(4..5));
        // A bee on another machine under the keeper here belongs to it;
        // that machine's own session does not.
        data.sessions.insert(
            2,
            SessionRow {
                host: Some("laptop".into()),
                machine: Some("⌂ codingmachine".into()),
                elsewhere: Some("laptop".into()),
                depth: 1,
                ..row("remote-bee")
            },
        );
        current(&mut data, 0);
        assert_eq!(family(&data.sessions), Some(0..3));
        // A session of another machine named like the user's is not theirs.
        current(&mut data, usize::MAX);
        data.sessions[6].current = true;
        assert_eq!(data.sessions[6].name, "site");
        assert_eq!(family(&data.sessions), None);
    }

    /// In view "here" the tree shows the family, the heading says so, and
    /// a line under it counts what waits elsewhere; a click on it goes
    /// there. Nothing waiting elsewhere, or view "all": no line.
    #[test]
    fn here_shows_the_family_and_what_waits_elsewhere() {
        let mut data = app_like_tree();
        data.sessions[0].current = false;
        data.sessions[3].current = true;
        data.view = SessionsView::Here;
        let rows = lines(&data, 28);
        let heading = rows
            .iter()
            .find(|(line, _)| line.to_string().starts_with("Sessions"))
            .unwrap();
        assert_eq!(heading.0.to_string(), "Sessions              here ▾");
        assert_eq!(heading.1, Some(Target::SessionsView));
        let tree = tree_text(&rows);
        assert_eq!(
            tree,
            [
                "⌂ codingmachine",
                "└ ⚑ starter               ∴1",
                "  │ by laravel-rust/0",
                "  ├ 1 starter         1 pane",
                "  │ └ ✢ claude           40s",
                "  │",
                "  └ docs",
                "    └ 1 docs          1 pane",
                "      └ $ zsh",
                // imkr's question, android waiting; site only works.
                "elsewhere  ?1  ∴1",
            ],
            "{tree:#?}"
        );
        let last = rows
            .iter()
            .find(|(line, _)| line.to_string().starts_with("elsewhere"))
            .unwrap();
        assert_eq!(last.1, Some(Target::NextWaiting));
        assert!(targets(&data).contains(&Target::NextWaiting));
        // A machine that is off does not count; done and failed do not
        // need an answer.
        data.sessions[4].dots = vec![(AgentState::Blocked, Some(1))];
        data.sessions[4].offline = true;
        assert!(tree_text(&lines(&data, 28)).contains(&"elsewhere  ?1  ∴1".to_owned()));
        data.sessions[4].offline = false;
        assert!(
            tree_text(&lines(&data, 28)).contains(&"elsewhere  ?1  ∴2".to_owned()),
            "{:#?}",
            tree_text(&lines(&data, 28))
        );
        data.sessions[4].dots = vec![(AgentState::Done, Some(1)), (AgentState::Failed, Some(2))];
        assert!(tree_text(&lines(&data, 28)).contains(&"elsewhere  ?1  ∴1".to_owned()));
        // Nothing waits elsewhere: no line.
        data.sessions[0].questions = 0;
        data.sessions[1].dots.clear();
        data.sessions[4].dots.clear();
        let tree = tree_text(&lines(&data, 28));
        assert!(
            !tree.iter().any(|l| l.starts_with("elsewhere")),
            "{tree:#?}"
        );
        // View "all": every session, no line, though imkr waits.
        data.sessions[0].questions = 2;
        data.view = SessionsView::All;
        let tree = tree_text(&lines(&data, 28));
        assert!(
            tree.contains(&"├  ?2  ⚑ imkr           1 ∴1".to_owned()),
            "{tree:#?}"
        );
        assert!(
            !tree.iter().any(|l| l.starts_with("elsewhere")),
            "{tree:#?}"
        );
        // The line gives way to a narrow sidebar, the counts last.
        data.view = SessionsView::Here;
        for width in [9, 12, 16, 28] {
            let rows = lines(&data, width);
            let ours = rows.iter().filter(|(_, target)| {
                matches!(target, Some(Target::SessionsView | Target::NextWaiting))
            });
            assert_eq!(ours.clone().count(), 2);
            for (line, _) in ours {
                assert!(line.width() <= usize::from(width), "{line} too wide");
            }
        }
    }

    /// View "machine" shows one machine's sessions: the user's, or the one
    /// chosen while it is listed; its heading names it, a machine's line
    /// chooses it, and what waits on the others is elsewhere.
    /// A machine's name too long for the heading is cut, not dropped: at
    /// the default width a Mac's `Bastians-MacBook-Pro.local` left the
    /// heading saying nothing of the machine shown.
    #[test]
    fn a_long_machine_name_is_cut_in_the_heading() {
        let mut data = app_like_tree();
        for row in &mut data.sessions {
            if row.machine.as_deref() == Some("⌂ codingmachine") {
                row.machine = Some("⌂ Bastians-MacBook-Pro.local".into());
            }
        }
        data.view = SessionsView::Machine;
        let heading = |width| {
            lines(&data, width)
                .into_iter()
                .find(|(_, t)| *t == Some(Target::SessionsView))
                .map(|(line, _)| line.to_string())
                .unwrap()
        };
        let default = DEFAULT_WIDTH - 2;
        assert!(
            heading(default).ends_with(" Bastians-MacBook-Pro.loc… ▾"),
            "{:?}",
            heading(default)
        );
        assert_eq!(heading(default).chars().count(), usize::from(default));
        assert!(heading(60).ends_with(" Bastians-MacBook-Pro.local ▾"));
        // Too narrow for even a cut name: the heading alone.
        assert_eq!(heading(14).trim_end(), "Sessions");
    }

    #[test]
    fn machine_shows_one_machine() {
        let mut data = app_like_tree();
        data.sessions[4].dots = vec![(AgentState::Blocked, Some(1))];
        data.view = SessionsView::Machine;
        let rows = lines(&data, 30);
        let tree = tree_text(&rows);
        assert_eq!(tree[0], "⌂ codingmachine");
        assert!(
            !tree
                .iter()
                .any(|l| l.contains("laptop") || l.contains("site"))
        );
        assert_eq!(tree.last().unwrap(), "elsewhere ∴1", "{tree:#?}");
        let heading = rows
            .iter()
            .find(|(_, t)| *t == Some(Target::SessionsView))
            .unwrap();
        assert!(heading.0.to_string().ends_with("codingmachine ▾"));
        let line = rows
            .iter()
            .find(|(line, _)| line.to_string().starts_with("⌂ codingmachine"))
            .unwrap();
        assert_eq!(line.1, Some(Target::Machine(0)));

        data.machine = Some("⇄ laptop".into());
        let rows = lines(&data, 30);
        let tree = tree_text(&rows);
        assert_eq!(
            tree,
            [
                "⇄ laptop",
                "└ site                      1",
                "  └ 1 site              1 pane",
                "    └ ✢ claude             40s",
                "elsewhere  ?1  ∴1"
            ],
            "{tree:#?}"
        );
        assert!(
            rows.iter()
                .any(|(line, _)| line.to_string().ends_with("laptop ▾"))
        );
        // A machine no longer listed: the user's again.
        data.machine = Some("⇄ gone".into());
        assert_eq!(shown_machine(&data), Some("⌂ codingmachine"));
        // `m` goes round the machines, into the view on the user's.
        data.view = SessionsView::All;
        assert_eq!(next_machine(&data).as_deref(), Some("⌂ codingmachine"));
        data.view = SessionsView::Machine;
        data.machine = None;
        assert_eq!(next_machine(&data).as_deref(), Some("⇄ laptop"));
        data.machine = Some("⇄ laptop".into());
        assert_eq!(next_machine(&data).as_deref(), Some("⇄ gpu"));
        data.machine = Some("⇄ gpu".into());
        assert_eq!(next_machine(&data).as_deref(), Some("⌂ codingmachine"));
        // No machine told apart: all of them, named "machine".
        for s in &mut data.sessions {
            s.machine = None;
        }
        assert_eq!(in_view(&data), None);
        assert_eq!(view_word(&data), "machine");
    }

    /// Plugins and popups have a tab of their own, there only while there
    /// are any; closed, it shows what an agent in one needs and how many
    /// plugin files are broken. One under the other they stay a section
    /// after the windows.
    #[test]
    fn plugins_have_a_tab_of_their_own() {
        let popup = |title: &str, state, broken: bool| PopupRow {
            title: title.into(),
            shown: false,
            running: !broken,
            plugin: true,
            key: None,
            status: Vec::new(),
            state,
            broken,
        };
        let mut data = data();
        data.tab = Some(Tab::Windows);
        assert!(!tabs(&data).contains(&Tab::Plugins));
        data.popups = vec![
            popup("gh-dash", Some(AgentState::Blocked), false),
            popup("todo (broken)", None, true),
        ];
        assert_eq!(
            tabs(&data)[..3],
            [Tab::Windows, Tab::Plugins, Tab::Sessions]
        );
        let bar: String = tab_bar(&data, 36)
            .unwrap()
            .into_iter()
            .map(|(_, span)| span.content.into_owned())
            .collect();
        assert!(bar.contains("Plug◆✗1"), "{bar}");
        let text = |data: &Data| -> Vec<String> {
            lines(data, 36).iter().map(|(l, _)| l.to_string()).collect()
        };
        assert!(
            !text(&data).iter().any(|r| r.contains("gh-dash")),
            "not under Win"
        );
        data.tab = Some(Tab::Plugins);
        let rows = text(&data);
        assert_eq!(rows[0], "Plugins");
        assert!(rows.iter().any(|r| r.contains("gh-dash")));
        assert!(
            !rows
                .iter()
                .any(|r| r.contains("imkr") && r.starts_with('▸'))
        );
        // A quiet agent says nothing.
        data.tab = Some(Tab::Windows);
        data.popups.truncate(1);
        data.popups[0].state = Some(AgentState::Idle);
        let bar: String = tab_bar(&data, 36)
            .unwrap()
            .into_iter()
            .map(|(_, span)| span.content.into_owned())
            .collect();
        assert!(bar.contains(" Plug "), "{bar}");
        // One under the other: windows, then plugins, then sessions.
        data.tab = None;
        let rows = text(&data);
        let at = |name: &str| rows.iter().position(|r| r.starts_with(name)).unwrap();
        assert!(at("Windows") < at("Plugins") && at("Plugins") < at("Sessions"));
    }

    /// The next waiting session is the next in the tree's order (the
    /// user's machine first) after the user's own, round to the top; never
    /// the own, one on a machine that is off, or in view "here" one of the
    /// family.
    #[test]
    fn the_next_waiting_session_follows_the_list() {
        let at = |name: &str, machine: &str| SessionRow {
            host: (!machine.starts_with('⌂')).then(|| machine[4..].to_owned()),
            machine: Some(machine.into()),
            ..row(name)
        };
        let waiting = |state| vec![(state, Some(1))];
        // Done and failed need no answer: d and g never wait.
        let mut data = data();
        data.sessions = vec![
            SessionRow {
                dots: waiting(AgentState::Blocked),
                ..at("a", "⇄ laptop")
            },
            SessionRow {
                current: true,
                dots: waiting(AgentState::Blocked),
                ..at("b", "⌂ codingmachine")
            },
            SessionRow {
                depth: 1,
                questions: 2,
                ..at("c", "⌂ codingmachine")
            },
            SessionRow {
                dots: vec![(AgentState::Done, Some(1)), (AgentState::Failed, Some(2))],
                ..at("d", "⌂ codingmachine")
            },
            SessionRow {
                offline: true,
                dots: waiting(AgentState::Blocked),
                ..at("e", "⇄ laptop")
            },
            SessionRow {
                questions: 1,
                ..at("f", "⇄ laptop")
            },
        ];
        let name = |data: &Data| next_waiting(data).map(|i| data.sessions[i].name.clone());
        assert_eq!(list_order(&data), [1, 2, 3, 0, 4, 5]);
        assert_eq!(name(&data).as_deref(), Some("c"));
        // In view "here" c is b's bee, shown already.
        data.view = SessionsView::Here;
        assert_eq!(name(&data).as_deref(), Some("a"));
        // From d: a, f (a question), then round past e (off) to b.
        data.view = SessionsView::All;
        data.sessions[1].current = false;
        data.sessions[3].current = true;
        assert_eq!(name(&data).as_deref(), Some("a"));
        data.sessions[0].dots.clear();
        assert_eq!(name(&data).as_deref(), Some("f"));
        data.sessions[5].questions = 0;
        assert_eq!(name(&data).as_deref(), Some("b"), "round to the top");
        // Only the own one waits: nowhere to go.
        data.sessions[1].dots.clear();
        data.sessions[2].questions = 0;
        data.sessions[3].dots = waiting(AgentState::Blocked);
        assert_eq!(name(&data), None);
    }

    #[test]
    fn the_session_tree_draws_like_the_apps() {
        let data = app_like_tree();
        let rows = lines(&data, 28);
        let start = rows
            .iter()
            .position(|(line, _)| line.to_string().starts_with("Sessions"))
            .unwrap();
        let tree = tree_text(&rows);
        assert_eq!(
            tree,
            [
                "⌂ codingmachine",
                "├  ?1  ⚑ imkr           1 ∴1",
                "│ │ Ctrl+B K answers",
                "│ ├ 1 imkr            1 pane",
                "│ │ └ ✢ claude           40s",
                "│ │     Orchestrating",
                "│ │     opus 5.5 · 300k",
                "│ ├ 2 imkr            1 pane",
                "│ │ └ $ zsh",
                "│ ├ 3 docs           2 panes",
                "│ │ ├ ✓ claude           40s",
                "│ │ └ $ zsh",
                "│ │",
                "│ └ android               1",
                "│   └ 1 android       1 pane",
                "│     └ ◆ claude         40s",
                "│",
                "└ ⚑ starter               ∴1",
                "  │ by laravel-rust/0",
                "  ├ 1 starter         1 pane",
                "  │ └ ✢ claude           40s",
                "  │",
                "  └ docs",
                "    └ 1 docs          1 pane",
                "      └ $ zsh",
                "⇄ laptop",
                "└ site",
                "  └ 1 site            1 pane",
                "    └ ✢ claude           40s",
                "⇄ gpu",
                "└ not reachable",
            ],
            "{tree:#?}"
        );
        for (line, _) in &rows {
            assert!(line.width() <= 28, "{line} too wide");
        }
        let target = |text: &str| {
            rows[start..]
                .iter()
                .find(|(line, _)| line.to_string().contains(text))
                .and_then(|(_, target)| *target)
        };
        assert_eq!(target("✢ claude"), Some(Target::Pane(0)));
        assert_eq!(target("Orchestrating"), Some(Target::Pane(0)));
        assert_eq!(target("◆ claude"), Some(Target::SessionPane(1, 4)));
        assert_eq!(target("by laravel-rust/0"), Some(Target::Session(2)));
        assert_eq!(target("      └ $ zsh"), Some(Target::SessionPane(3, 6)));
        assert_eq!(target("not reachable"), None);
        // A pane under its window line, and the window's line itself: in
        // this session it shows the window, in another it goes there, to
        // its agent's pane or, without one, its first.
        assert_eq!(target("├ ✓ claude"), Some(Target::Pane(2)));
        assert_eq!(target("1 imkr"), Some(Target::Workspace(1)));
        assert_eq!(target("2 panes"), Some(Target::Workspace(3)));
        assert_eq!(target("1 android"), Some(Target::SessionWindow(1, 4)));
        assert_eq!(target("1 docs"), Some(Target::SessionWindow(3, 6)));
        assert_eq!(target("1 site"), Some(Target::SessionWindow(4, 7)));
        // The keyboard selects a window's line and its pane's one by one;
        // an agent's notes go with its pane.
        let order = targets(&data);
        let at = |target| order.iter().rposition(|t| *t == target).unwrap();
        assert_eq!(at(Target::Pane(0)), at(Target::Workspace(1)) + 1);
        assert_eq!(at(Target::Workspace(2)), at(Target::Pane(0)) + 1);
        assert_eq!(
            at(Target::SessionPane(1, 4)),
            at(Target::SessionWindow(1, 4)) + 1
        );
        // A click on a window's line goes to the window, on the line under
        // it to the pane.
        let area = Rect::new(0, 0, 30, 80);
        let click = |text: &str| {
            let row = rows
                .iter()
                .position(|(line, _)| line.to_string().contains(text));
            let y = u16::try_from(row.unwrap()).unwrap() + 1;
            target_at(&data, area, Position::new(8, y), 0)
        };
        assert_eq!(click("1 android"), Some(Target::SessionWindow(1, 4)));
        assert_eq!(click("◆ claude"), Some(Target::SessionPane(1, 4)));
        assert_eq!(click("2 imkr"), Some(Target::Workspace(2)));
        assert_eq!(click("└ $ zsh"), Some(Target::Pane(1)));
        // A line has the colour of what it comes from, as in the app: a
        // machine's its cyan, a keeper's and a bee's the keeper's, a
        // window's the window's, a session of its own the text's; no
        // state's. In a theme whose keeper is neither its working colour
        // nor its accent, so a line in either shows.
        let t = apart();
        theme::set(t);
        let rows = lines(&data, 28);
        let spans = |text: &str| {
            rows[start..]
                .iter()
                .find(|(line, _)| line.to_string().contains(text))
                .map(|(line, _)| line.spans.iter().map(|s| s.style.fg).collect::<Vec<_>>())
                .unwrap()
        };
        // On past imkr from the machine, on past window 3 from the keeper
        // imkr, the joint from window 3, whose agent is idle.
        assert_eq!(
            spans("├ ✓ claude")[..3],
            [Some(t.cyan), Some(t.keeper), Some(t.workspace(3))]
        );
        // To the keeper imkr from the machine, not red for its bee.
        assert_eq!(spans("├  ?1  ⚑ imkr")[0], Some(t.cyan));
        // The questions chip keeps its honey ground among the coloured
        // lines, and the key under the keeper's line hangs on the lines
        // from the machine and from the keeper.
        let chip = rows[start..]
            .iter()
            .find_map(|(line, _)| line.spans.iter().find(|s| s.content.trim() == "?1"))
            .unwrap();
        assert_eq!(
            (chip.style.fg, chip.style.bg),
            (Some(t.on_accent), Some(t.accent))
        );
        let key = spans("Ctrl+B K answers");
        assert_eq!(key[..2], [Some(t.cyan), Some(t.keeper)]);
        assert_eq!(spans("└ site")[0], Some(t.cyan));
        // From the keeper to its windows, one at work, one idle; the
        // window's number keeps the window's colour.
        assert_eq!(spans("│ ├ 1 imkr")[1], Some(t.keeper));
        assert_eq!(spans("│ │ └ ✢ claude")[2], Some(t.workspace(1)));
        assert_eq!(spans("│ ├ 3 docs")[1], Some(t.keeper));
        assert_eq!(spans("│ ├ 3 docs")[2], Some(t.workspace(3)));
        // To a bee that waits in the keeper's colour, and from it to its
        // agent; the keeper's line past its window 1.
        assert_eq!(spans("│ └ android")[1], Some(t.keeper));
        assert_eq!(spans("│   └ 1 android")[2], Some(t.keeper));
        assert_eq!(spans("│     └ ◆ claude")[3], Some(t.workspace(1)));
        assert_eq!(spans("│ │     Orchestrating")[1], Some(t.keeper));
        // A keeper whose only bee is a shell: its colour to the bee.
        assert_eq!(spans("  └ docs")[1], Some(t.keeper));
        // A session of its own: the text's colour to its window.
        assert_eq!(spans("  └ 1 site")[1], None);
        assert_eq!(spans("    └ ✢ claude")[2], Some(t.workspace(1)));
        theme::set(theme::HONEY);
    }

    /// `[sidebar] compact = true` draws the tree as it was: a window of
    /// one pane on one line, its number before its pane's agent, its name
    /// when it is not the session's; a window of more with its panes under
    /// it.
    #[test]
    fn the_compact_tree_puts_a_window_of_one_pane_on_one_line() {
        let mut data = app_like_tree();
        data.compact = true;
        let rows = lines(&data, 28);
        let tree = tree_text(&rows);
        assert_eq!(
            tree,
            [
                "⌂ codingmachine",
                "├  ?1  ⚑ imkr           1 ∴1",
                "│ │ Ctrl+B K answers",
                "│ ├ 1 ✢ claude           40s",
                "│ │   Orchestrating",
                "│ │   opus 5.5 · 300k",
                "│ ├ 2 $ zsh",
                "│ ├ 3 docs           2 panes",
                "│ │ ├ ✓ claude           40s",
                "│ │ └ $ zsh",
                "│ │",
                "│ └ android               1",
                "│   └ 1 ◆ claude         40s",
                "│",
                "└ ⚑ starter               ∴1",
                "  │ by laravel-rust/0",
                "  ├ 1 ✢ claude           40s",
                "  │",
                "  └ docs",
                "    └ 1 $ zsh",
                "⇄ laptop",
                "└ site",
                "  └ 1 ✢ claude           40s",
                "⇄ gpu",
                "└ not reachable",
            ],
            "{tree:#?}"
        );
        let target = |text: &str| {
            rows.iter()
                .find(|(line, _)| line.to_string().contains(text))
                .and_then(|(_, target)| *target)
        };
        assert_eq!(target("1 ✢ claude"), Some(Target::Pane(0)));
        assert_eq!(target("◆ claude"), Some(Target::SessionPane(1, 4)));
        assert_eq!(target("2 panes"), Some(Target::Workspace(3)));
    }

    /// Each kind of row takes its colour from the theme's roles, as the
    /// app colours it: a keeper's hive and name in the keeper's colour
    /// (`keeper`), a bee's and a session's name in the text's, a machine in bold `cyan`, a
    /// window's number in bold in the window's colour. Another theme gives
    /// them its own colours.
    #[test]
    fn rows_take_the_apps_colours_from_the_theme() {
        let data = app_like_tree();
        let span = |rows: &[Row], line: &str, text: &str| {
            rows.iter()
                .find(|(l, _)| l.to_string().contains(line))
                .and_then(|(l, _)| {
                    let span = l.spans.iter().find(|s| s.content.contains(text))?;
                    Some(l.style.patch(span.style))
                })
                .unwrap()
        };
        let lilac = Color::Rgb(136, 57, 239);
        let teal = Color::Rgb(23, 146, 153);
        let red = Color::Rgb(210, 15, 57);
        for t in [
            theme::HONEY,
            theme::Theme {
                accent: lilac,
                cyan: teal,
                blue: red,
                keeper: lilac,
                ..theme::HONEY
            },
        ] {
            theme::set(t);
            let rows = lines(&data, 28);
            // A keeper in the keeper's colour, not the text's and not the
            // accent's; a bee's and a session's name in the text's.
            let keeper = span(&rows, "⚑ imkr", "imkr");
            assert_eq!(keeper.fg, Some(t.keeper));
            assert_eq!(keeper.fg, span(&rows, "⚑ imkr", "⚑").fg);
            assert_eq!(span(&rows, "⚑ starter", "starter").fg, Some(t.keeper));
            assert_eq!(span(&rows, "└ android", "android").fg, None);
            assert_eq!(span(&rows, "└ site", "site").fg, None);
            let machine = span(&rows, "⌂ codingmachine", "codingmachine");
            assert_eq!(machine.fg, Some(t.cyan));
            assert!(machine.add_modifier.contains(Modifier::BOLD));
            let number = span(&rows, "3 docs", "3");
            assert_eq!(number.fg, Some(t.workspace(3)));
            assert!(number.add_modifier.contains(Modifier::BOLD));
            let name = span(&rows, "3 docs", "docs");
            assert_eq!(name.fg, Some(t.workspace(3)));
            assert!(!name.add_modifier.contains(Modifier::BOLD));
            // A window of one pane has a line too, its number in bold.
            let number = span(&rows, "├ 1 imkr", "1");
            assert_eq!(number.fg, Some(t.workspace(1)));
            assert!(number.add_modifier.contains(Modifier::BOLD));
        }
        // The second theme did change them.
        assert_ne!(theme::HONEY.keeper, lilac);
        assert_ne!(theme::HONEY.accent, lilac);
        assert_ne!(theme::HONEY.cyan, teal);
        assert_ne!(theme::HONEY.workspace(1), red);
        theme::set(theme::HONEY);
    }

    /// With a Nerd Font the tree carries the app's icons: a terminal for a
    /// session of its own, a hive for a keeper's, a bee for one started
    /// for another, a window before a window's number, a prompt for a
    /// shell, a clock for one marked for later. The age column stays
    /// where it is, each icon a cell and the space after it.
    #[test]
    fn the_session_tree_draws_the_apps_icons_with_a_nerd_font() {
        let mut data = app_like_tree();
        data.sessions[3].later = true;
        let plain = tree_text(&lines(&data, 28));
        data.nerd_font = true;
        let rows = lines(&data, 28);
        assert_eq!(
            tree_text(&rows),
            [
                "⌂ codingmachine",
                "├  \u{F0817} 1  \u{F10F2} imkr          \u{F0CA0} \u{F0FA1}1",
                "│ │ Ctrl+B K answers",
                "│ ├ \u{F0614} 1 imkr          1 pane",
                "│ │ └ ✢ claude           40s",
                "│ │     Orchestrating",
                "│ │     opus 5.5 · 300k",
                "│ ├ \u{F0614} 2 imkr          1 pane",
                "│ │ └ \u{F07B7} zsh",
                "│ ├ \u{F0614} 3 docs         2 panes",
                "│ │ ├ ✓ claude           40s",
                "│ │ └ \u{F07B7} zsh",
                "│ │",
                "│ └ \u{F0FA1} android             \u{F0CA0}",
                "│   └ \u{F0614} 1 android     1 pane",
                "│     └ ◆ claude         40s",
                "│",
                "└ \u{F10F2} starter               \u{F0FA1}1",
                "  │ by laravel-rust/0",
                "  ├ \u{F0614} 1 starter       1 pane",
                "  │ └ ✢ claude           40s",
                "  │",
                "  └ \u{F0FA1} \u{F0150} docs",
                "    └ \u{F0614} 1 docs        1 pane",
                "      └ \u{F07B7} zsh",
                "⇄ laptop",
                "└ \u{F018D} site",
                "  └ \u{F0614} 1 site          1 pane",
                "    └ ✢ claude           40s",
                "⇄ gpu",
                "└ not reachable",
            ],
        );
        for (line, _) in &rows {
            assert!(line.width() <= 28, "{line} too wide");
        }
        // The bee before a bee's name in the keeper's colour, its name in
        // the text's; a keeper's hive and name in the keeper's.
        let t = theme::current();
        let part = |line: &str, content: &str| {
            let (row, _) = rows
                .iter()
                .find(|(l, _)| l.to_string().contains(line))
                .unwrap_or_else(|| panic!("{line}"));
            row.spans
                .iter()
                .find(|s| s.content.contains(content))
                .unwrap_or_else(|| panic!("{content} in {row}"))
                .style
                .fg
        };
        assert_eq!(part("\u{F0FA1} android", "\u{F0FA1} "), Some(t.keeper));
        assert_eq!(part("\u{F0FA1} android", "android"), None);
        assert_eq!(part("\u{F10F2} starter", "\u{F10F2}"), Some(t.keeper));
        assert_eq!(part("\u{F10F2} starter", "starter"), Some(t.keeper));
        assert_eq!(part("\u{F018D} site", "\u{F018D}"), None);
        // Without one, the marks are the plain ones.
        assert!(plain.contains(&"  └ ◷ docs".to_owned()), "{plain:#?}");
        assert!(plain.contains(&"│ │ └ $ zsh".to_owned()), "{plain:#?}");
        assert!(plain.iter().all(|l| l.chars().all(|c| c < '\u{F0000}')));
    }

    /// With a Nerd Font the tab bar shows each tab's icon, the open one
    /// with its name; a click still finds each tab.
    #[test]
    fn tabs_show_icons_with_a_nerd_font() {
        let mut data = data();
        data.files = Some(("imkr".into(), Vec::new()));
        data.sessions[0].questions = 2;
        data.nerd_font = true;
        data.tab = Some(Tab::Git);
        let bar = |data: &Data| -> String {
            tab_bar(data, 28)
                .unwrap()
                .iter()
                .map(|(_, span)| span.content.to_string())
                .collect()
        };
        assert_eq!(
            bar(&data),
            " \u{F0614} ◆  \u{F018D}  \u{F0817} 2 \u{F0FA1}1  \u{F062C} Git  \u{F0256}  "
        );
        data.tab = Some(Tab::Windows);
        assert_eq!(
            bar(&data),
            " \u{F0614} Win  \u{F018D}  \u{F0817} 2 \u{F0FA1}1  \u{F062C} 1  \u{F0256}  "
        );
        let area = Rect::new(0, 0, 30, 20);
        let click = |x, y| target_at(&data, area, Position::new(x, y), 0);
        assert_eq!(click(2, 1), Some(Target::Tab(Tab::Windows)));
        assert_eq!(click(10, 1), Some(Target::Tab(Tab::Sessions)));
        // On the Sessions tab's questions and bee: the tab.
        assert_eq!(click(17, 1), Some(Target::Tab(Tab::Sessions)));
        assert_eq!(click(20, 1), Some(Target::Tab(Tab::Git)));
        assert_eq!(click(25, 1), Some(Target::Tab(Tab::Files)));
    }
}
