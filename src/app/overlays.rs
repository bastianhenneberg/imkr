use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use crate::bindings::{Command, Menu};
use crate::clipboard;
use crate::config::{self};
use crate::layout::Axis;
use crate::menu;
use crate::theme;

use super::{App, Context, Mode, Notepad, Prompt, PromptFor, Review, list_key_char, sat_u16};

impl App {
    /// Starts `command` in a new pane: floating or split off the focused one,
    /// in workspace `n` or the active one. Hidden workspaces stay hidden.
    /// A right click: a window tab's menu, or a pane's, unless the program
    /// in it uses the mouse itself (Shift+right click opens it anyway).
    pub(super) fn open_context(&mut self, event: MouseEvent) -> Result<()> {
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
        let width = sat_u16(
            items
                .iter()
                .map(|(_, label, _)| label.chars().count())
                .max()
                .unwrap_or(0),
        )
        .saturating_add(8);
        let height = sat_u16(items.len()).saturating_add(2);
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

    pub(super) fn context_key(&mut self, key: KeyEvent, selected: usize) -> Result<()> {
        let count = self.context.as_ref().map_or(1, |c| c.items.len().max(1));
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.context = None;
                self.mode = Mode::Normal;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Context((selected + count - 1) % count);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Context((selected + 1) % count);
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
    pub(super) fn context_mouse(&mut self, event: MouseEvent) -> Result<()> {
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

    pub(super) fn draw_context(&self, frame: &mut Frame, selected: usize) {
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
    pub(super) fn layout_items(&self) -> (Vec<String>, Vec<menu::MenuItem>) {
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

    pub(super) fn layouts_key(&mut self, key: KeyEvent, selected: usize) {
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
    pub(super) fn layout(&mut self, name: &str, save: bool) -> Result<(), String> {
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
    pub(super) fn open_review(&mut self) {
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
    pub(super) fn review_key(&mut self, key: KeyEvent) {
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
                review.cursor = (review.cursor + page).min(last);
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
                    .map_or_default(|n| n.text.clone());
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
    pub(super) fn open_notes(&mut self) {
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
    pub(super) fn notes_key(&mut self, key: KeyEvent) {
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
                let id = pad.pane;
                self.hand_note(id, i);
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

    /// Hands note `index` of pane `id`'s notepad to its agent through the
    /// mailbox, which types it in once the agent is idle and never into a
    /// question; the note stays, struck through.
    pub(super) fn hand_note(&mut self, id: crate::layout::PaneId, index: usize) {
        let Some(note) = self.panes.get_mut(&id).and_then(|p| p.notes.get_mut(index)) else {
            return;
        };
        note.sent = true;
        let text = note.text.clone();
        self.post_mail(id, "notes", &text.clone(), text);
        self.flash = Some(format!(
            "note for pane {id}, typed in once its agent is idle"
        ));
    }

    /// The notepad at the bottom of its pane: the notes, sent ones struck
    /// through, the picked one marked, and the line being typed.
    pub(super) fn draw_notes(&self, frame: &mut Frame, body: Rect) {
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
            sat_u16(rows.saturating_add(3))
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
    pub(super) fn draw_review(&self, frame: &mut Frame, body: Rect) {
        use crate::review::Kind;
        let Some(review) = &self.review else {
            return;
        };
        let t = theme::current();
        let name = review
            .root
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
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
}
