use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use crate::agent::AgentState;
use crate::bindings;
use crate::config::Placement;
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::menu;
use crate::pane::Pane;
use crate::protocol;
use crate::render::{Cursor, ScreenView};
use crate::sidebar::{self, state_style};
use crate::theme;

use super::{
    Action, AgentStart, App, Button, Mode, NEW_TAB, PromptFor, badge_text, pane_buttons,
    pane_inner, sat_u16, shorten, sidebar_buttons, tab_label, tilde,
};

/// How long the session's name shows after a switch, see `draw_banner`.
const BANNER_FOR: Duration = Duration::from_millis(1200);

/// A list mode's list as `draw_list` shows it, see `App::mode_list`.
struct ModeList {
    title: String,
    items: Vec<menu::MenuItem>,
    selected: usize,
    keys: &'static [bindings::KeyHint],
}

/// The one entry of an empty list, saying why it is empty.
fn placeholder(title: &str, hint: &str) -> menu::MenuItem {
    menu::MenuItem {
        key: ' ',
        title: title.into(),
        hint: hint.into(),
        danger: false,
        apart: false,
        color: None,
        group: None,
        marks: Vec::new(),
    }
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

impl App {
    pub(super) fn draw(&self, frame: &mut Frame) {
        let (screen, body, sidebar_area) = self.areas(frame.area());
        self.draw_panes(frame, body);
        if let Some(area) = sidebar_area {
            self.draw_sidebar(frame, area);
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
        self.draw_mode(frame, body, screen.body);
        self.draw_banner(frame);
    }

    /// The panes of this window with their borders, the focused one last
    /// where borders are shared.
    fn draw_panes(&self, frame: &mut Frame, body: Rect) {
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
            self.draw_pane(frame, id, rect);
        }
        if shared {
            crate::render::join_borders(frame.buffer_mut(), body, &keep_out);
        }
        self.draw_image_notes(frame);
    }

    /// Where an image is long in coming: how far it is. Only on this
    /// client's screen, the pane's own content stays as it is.
    fn draw_image_notes(&self, frame: &mut Frame) {
        let dim = Style::new().fg(theme::current().muted);
        for (place, note) in &self.image_notes {
            let middle = Rect {
                y: place.y + place.height / 2,
                height: 1,
                ..*place
            };
            let line = Line::styled(clip(note, usize::from(place.width)), dim).centered();
            frame.render_widget(line, middle.intersection(frame.area()));
        }
    }

    /// One pane: its border and title, its screen, and the cursor if it
    /// has the focus.
    fn draw_pane(&self, frame: &mut Frame, id: PaneId, rect: Rect) {
        let Some(pane) = self.panes.get(&id) else {
            return;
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
        let title = self.pane_title(id, pane, state);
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
            Some(Cursor {
                at: Position::new(inner.x + c.pos.1, inner.y + row),
                hidden: false,
            })
        });
        let parser = pane.screen();
        let view = ScreenView::new(parser.screen()).selection(selection);
        let cursor = copy_cursor.or_else(|| view.cursor(inner));
        frame.render_widget(view, inner);
        if focused
            && !self.mode_hides_cursor()
            && (self.mode != Mode::Copy || copy_cursor.is_some())
            // A popup's own is meant, also while its program hides it.
            && (self.shown_popup().is_none() || copy_cursor.is_some())
            && let Some(cursor) = cursor
        {
            self.put_cursor(frame, cursor);
        }
    }

    /// Input methods show what is being typed at the terminal's cursor, and
    /// agents hide it and draw one of their own there: where it is hidden is
    /// told too, after the frame.
    pub(super) fn put_cursor(&self, frame: &mut Frame, cursor: Cursor) {
        if cursor.hidden {
            self.hidden_cursor.set(Some(cursor.at));
        } else {
            frame.set_cursor_position(cursor.at);
        }
    }

    /// A pane's border title: its number and name, the agent's state with
    /// its account and model, open notes, and whether it floats, is zoomed
    /// or scrolled back.
    fn pane_title(&self, id: PaneId, pane: &Pane, state: Option<AgentState>) -> Vec<Span<'static>> {
        let t = theme::current();
        let focused = id == self.ws.focus;
        let floating = self.ws.is_floating(id);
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
        title
    }

    /// Whether the mode draws over the panes, so the focused pane's cursor
    /// is not shown.
    fn mode_hides_cursor(&self) -> bool {
        matches!(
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
    }

    /// The sidebar, with the row the keyboard is on selected.
    fn draw_sidebar(&self, frame: &mut Frame, area: Rect) {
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

    /// What the mode shows over the panes: which-key, menus, dialogs and
    /// lists.
    ///
    /// `screen`: the panes and the sidebar, for what may not fit the panes.
    fn draw_mode(&self, frame: &mut Frame, body: Rect, screen: Rect) {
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
                screen,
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
                self.draw_prompt(frame, body);
            }
            Mode::Picker => self.draw_picker(frame, body),
            Mode::Inbox(selected) => self.draw_inbox(frame, body, selected),
            Mode::Crew(selected) => self.draw_crew(frame, body, selected),
            Mode::Review => self.draw_review(frame, body),
            Mode::Notes => self.draw_notes(frame, body),
            Mode::Context(selected) => self.draw_context(frame, selected),
            Mode::Jump => self.draw_jump(frame),
            Mode::Sessions(_)
            | Mode::NewWindowWhere(_)
            | Mode::NewSessionWhere(_)
            | Mode::NewSessionTemplate(_)
            | Mode::Marks(_)
            | Mode::Windows(_)
            | Mode::Panes(_)
            | Mode::Agents(_)
            | Mode::Layouts(_)
            | Mode::Recap(..)
            | Mode::MoveTo(..)
            | Mode::Hives(_)
            | Mode::Accounts(_)
            | Mode::AgentAccount(_) => {
                if let Some(list) = self.mode_list() {
                    self.draw_list(
                        frame,
                        body,
                        &list.title,
                        &list.items,
                        list.selected,
                        list.keys,
                    );
                }
            }
            Mode::Prefix(_) | Mode::Normal | Mode::Repeat(..) | Mode::Copy | Mode::Sidebar(_) => {}
        }
    }

    /// The list a list mode shows: its title, entries, the one selected and
    /// the keys it takes. `None` where there is nothing to show.
    fn mode_list(&self) -> Option<ModeList> {
        let list = |title: &str, items, selected, keys| ModeList {
            title: title.to_owned(),
            items,
            selected,
            keys,
        };
        Some(match self.mode {
            Mode::Sessions(selected) => {
                let (_, items) = self.session_items();
                let title = if self.show_archive {
                    " ⬢ Archive "
                } else {
                    " ⬢ Sessions "
                };
                list(title, items, selected, bindings::SESSION_LIST_KEYS)
            }
            Mode::NewWindowWhere(selected) => {
                let (_, mut items) = self.session_items();
                items.retain(|item| !item.apart);
                list(
                    " ⬢ New window in ",
                    items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                )
            }
            Mode::NewSessionWhere(selected) => {
                let (_, items) = self.machine_choices();
                list(
                    if self.hosting {
                        " ⬢ New window running on "
                    } else {
                        " ⬢ New session on "
                    },
                    items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                )
            }
            Mode::NewSessionTemplate(selected) => {
                let (_, items) = self.template_choices();
                let name = self.new_session.as_ref().map_or("", |p| p.name.as_str());
                list(
                    &format!(" ⬢ {name} starts with "),
                    items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                )
            }
            Mode::Marks(selected) => {
                let mut items = self.mark_items();
                if items.is_empty() {
                    items.push(placeholder(
                        "no marks yet",
                        "Ctrl+B m marks the focused pane",
                    ));
                }
                list(
                    " ⬢ Marks · Alt+1 … 9 ",
                    items,
                    selected,
                    bindings::MARK_LIST_KEYS,
                )
            }
            Mode::Windows(selected) => {
                let (_, items) = self.window_items();
                list(
                    " ⬢ Windows everywhere ",
                    items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                )
            }
            Mode::Panes(selected) => {
                let (_, items) = self.pane_items();
                list(
                    " ⬢ Panes everywhere ",
                    items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                )
            }
            Mode::Agents(selected) => {
                let (_, mut items) = self.agent_choices();
                if items.is_empty() {
                    items.push(placeholder(
                        "no agents running",
                        "here or on any machine known",
                    ));
                }
                list(" ⬢ Agents ", items, selected, bindings::AGENT_LIST_KEYS)
            }
            Mode::Layouts(selected) => {
                let (_, items) = self.layout_items();
                let selected = selected.min(items.len() - 1);
                list(
                    &format!(" ⬢ Layout for window {} ", self.workspace),
                    items,
                    selected,
                    bindings::LAYOUT_LIST_KEYS,
                )
            }
            Mode::Recap(since, selected) => {
                let (_, items) = self.recap_items(since);
                let when = protocol::chrono_like(since).unwrap_or_default();
                if items.is_empty() {
                    return None;
                }
                let selected = selected.min(items.len() - 1);
                list(
                    &format!(" ⬢ While you were away, since {when} "),
                    items,
                    selected,
                    bindings::CHOOSE_LIST_KEYS,
                )
            }
            Mode::MoveTo(window, selected) => {
                let (_, items) = self.move_to_items();
                list(
                    &format!(" ⬢ Move window {window} to "),
                    items,
                    selected,
                    bindings::MOVE_LIST_KEYS,
                )
            }
            Mode::Hives(selected) => {
                let (names, mut items) = self.hive_items();
                if names.is_empty() {
                    items.push(placeholder(
                        "no hives yet",
                        "s saves the running sessions as one",
                    ));
                }
                let selected = selected.min(items.len() - 1);
                list(" ⬢ Hives ", items, selected, bindings::HIVE_LIST_KEYS)
            }
            Mode::Accounts(selected) => {
                let (_, items) = self.account_items();
                let selected = selected.min(items.len().saturating_sub(1));
                list(" ⬢ Accounts ", items, selected, bindings::ACCOUNT_LIST_KEYS)
            }
            Mode::AgentAccount(selected) => {
                let title = self.agent_account_title();
                let (_, items) = self.agent_start_items();
                let selected = selected.min(items.len().saturating_sub(1));
                list(&title, items, selected, bindings::AGENT_START_KEYS)
            }
            _ => return None,
        })
    }

    /// The title of the account choice for a new agent: for a keeper, a
    /// template's agent, or a new agent here or in a new window.
    fn agent_account_title(&self) -> String {
        match &self.agent_start {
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
            _ if self.agent_in_pane() => " ⬢ New agent in this pane: which account? ".to_owned(),
            _ => " ⬢ New agent in a new window: which account? ".to_owned(),
        }
    }

    /// The banner while it shows, see `draw_banner`.
    fn shown_banner(&self) -> Option<&(String, crate::config::BannerAt, std::time::Instant)> {
        self.banner
            .as_ref()
            .filter(|(_, _, since)| since.elapsed() < BANNER_FOR)
    }

    /// Whether the inbox is what was just drawn, with nothing over it.
    pub(super) fn inbox_in_view(&self) -> bool {
        matches!(self.mode, Mode::Inbox(_)) && self.shown_banner().is_none()
    }

    /// The session's name in the middle of the screen for a moment after a
    /// client switched here (`Caps::banner`), over everything else.
    pub(super) fn draw_banner(&self, frame: &mut Frame) {
        let Some((text, at, _)) = self.shown_banner() else {
            return;
        };
        let t = theme::current();
        let area = frame.area();
        let label = format!("⬢ {text}");
        let width = sat_u16(label.chars().count())
            .saturating_add(8)
            .min(area.width);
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
            let width = sat_u16(text.chars().count()).min(screen.width);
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
            // says it louder while one is actually doing it. An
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
            let taken = if status.is_empty() {
                0
            } else {
                Line::from(status.clone()).width() + SEPARATOR.chars().count()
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
            let _ = write!(text, " {}", grant.action);
        } else if let Some(left) = left {
            let _ = write!(text, " {}m", (left.as_secs() / 60).max(1));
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
    pub(super) fn mode_spans(&self) -> Vec<Span<'static>> {
        let t = theme::current();
        let mut spans = Vec::new();
        let (label, color, keys) = self.mode_badge();
        if !label.is_empty() {
            spans.push(Span::styled(
                format!(" {label} "),
                Style::new()
                    .fg(t.on_accent)
                    .bg(color)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(match &self.flash {
                // What became of an answer given there, until the next key.
                Some(said) if matches!(self.mode, Mode::Inbox(_)) => {
                    self.flash_span(&format!("  {said}"))
                }
                _ => Span::styled(format!("  {keys}"), Style::new().fg(color)),
            });
            return spans;
        }
        match self.mode {
            Mode::Normal if self.flash.is_some() => {
                let text = self.flash.as_deref().unwrap_or_default();
                spans.push(self.flash_span(text));
            }
            Mode::Normal => spans = self.agent_count_spans(),
            // Every other mode returned its badge above.
            _ => {}
        }
        spans
    }

    /// The badge of the mode in the bar: its name, colour and keys. Empty
    /// in normal mode.
    fn mode_badge(&self) -> (&'static str, Color, &'static str) {
        let t = theme::current();
        let searching = self
            .prompt
            .as_ref()
            .is_some_and(|p| matches!(p.purpose, PromptFor::Search { .. }));
        match self.mode {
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
            Mode::Context(_) => (
                "MENU",
                t.blue,
                "click or ↑↓ Enter · its key · Esc or a click outside closes",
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
            Mode::Picker => ("GO TO", t.cyan, "type to filter · Enter go · Esc cancel"),
            Mode::Sidebar(_)
                if self.config.sidebar.layout == crate::config::SidebarLayout::Tabs =>
            {
                (
                    "SIDEBAR",
                    t.blue,
                    "[ ] tab · j k move · Enter go/open · h fold · f files · o edit · r name · x close · a here/machine/all · m machine · w next waiting · Ctrl/Alt ←→ width · Esc back",
                )
            }
            Mode::Sidebar(_) => (
                "SIDEBAR",
                t.blue,
                "j k move · Enter go/open · h fold · f files · o edit · r name · x close · a here/machine/all · m machine · w next waiting · Ctrl/Alt ←→ width · Esc back",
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
            Mode::NewWindowWhere(_)
            | Mode::NewSessionWhere(_)
            | Mode::NewSessionTemplate(_)
            | Mode::Marks(_)
            | Mode::Recap(..)
            | Mode::Layouts(_)
            | Mode::Crew(_)
            | Mode::Inbox(_)
            | Mode::Agents(_)
            | Mode::Windows(_)
            | Mode::Panes(_)
            | Mode::MoveTo(..)
            | Mode::Sessions(_)
            | Mode::Hives(_)
            | Mode::Accounts(_)
            | Mode::AgentAccount(_) => self.list_badge(),
            Mode::Normal => ("", t.accent, ""),
        }
    }

    /// The badge of a list mode, see `mode_badge`.
    fn list_badge(&self) -> (&'static str, Color, &'static str) {
        let t = theme::current();
        match self.mode {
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
            Mode::Layouts(_) => (
                "LAYOUT",
                t.blue,
                "↑↓ choose · Enter or digit give it this window · s save · x remove · Esc cancel",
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
                "↑↓ choose · Enter switch · n new · x end · r rename · f keeper · l later · o old · s save as hive · h hives · Esc",
            ),
            Mode::Hives(_) => (
                "HIVES",
                t.accent,
                "↑↓ choose · Enter bring back · s save new · u update · r rename · x delete · Esc cancel",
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
            _ => ("", t.accent, ""),
        }
    }

    /// The flash message `text` in the bar: a warning about a waiting
    /// agent, or a confirmation.
    fn flash_span(&self, text: &str) -> Span<'static> {
        // Messages about waiting agents are warnings, the rest are
        // confirmations like "copied".
        if self.agents.values().any(|(s, _)| *s == AgentState::Failed) && text.contains("stopped:")
        {
            Span::styled(
                format!("{} {text}", AgentState::Failed.symbol()),
                state_style(AgentState::Failed),
            )
        } else if self.agents.values().any(|(s, _)| *s == AgentState::Blocked)
            && text.contains("needs you")
        {
            Span::styled(format!("◆ {text}"), state_style(AgentState::Blocked))
        } else {
            Span::styled(
                format!("✓ {text}"),
                Style::new().fg(theme::current().success),
            )
        }
    }

    /// How many agents are in which state, and how many panes there are.
    fn agent_count_spans(&self) -> Vec<Span<'static>> {
        let hint = Style::new().fg(theme::current().muted);
        let mut spans = Vec::new();
        for state in [
            AgentState::Blocked,
            AgentState::Failed,
            AgentState::Done,
            AgentState::Working,
            AgentState::Background,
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
        spans
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ratatui::text::Span;

    use crate::theme;

    use super::{bar_plugin_spans, clip};

    /// The sidebar's hint names the tab keys only when it has tabs.
    #[test]
    fn the_sidebar_hint_names_the_tab_keys_with_tabs() {
        let (mut app, _rx) = super::super::App::for_test();
        app.mode = super::super::Mode::Sidebar(0);
        assert!(!app.mode_badge().2.contains("[ ] tab"));
        app.config.sidebar.layout = crate::config::SidebarLayout::Tabs;
        assert!(app.mode_badge().2.starts_with("[ ] tab · j k move"));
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
        assert_eq!(
            bar_plugin_spans(&plugins, &statuses, 14),
            Vec::<Span>::new()
        );
        assert_eq!(
            bar_plugin_spans(&plugins, &HashMap::new(), 60),
            Vec::<Span>::new()
        );
    }

    #[test]
    fn a_status_line_is_cut_at_its_end() {
        assert_eq!(clip("● up", 8), "● up");
        assert_eq!(clip("● all good", 6), "● all…");
        assert_eq!(clip("● all good", 1), "");
    }
}
