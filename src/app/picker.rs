use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};

use crate::bindings::{self, Command};
use crate::locks::Recover;
use crate::protocol;
use crate::sidebar::state_style;
use crate::theme;

use super::{AgentAt, App, Found, Go, Mode, centered, sat_u16, shorten, tab_label};

impl App {
    /// Typing filters, arrows or Ctrl-N/P move, Enter goes to the pane.
    pub(super) fn picker_key(&mut self, key: KeyEvent) {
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
    pub(super) fn found(&self) -> Vec<Found> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let panes = self.picker_entries(&picker.query).into_iter().map(|entry| {
            let state = entry
                .state
                .map_or_default(|s| format!("  {} {}", s.symbol(), s.name()));
            Found {
                kind: if picker.global { "pane" } else { "" },
                label: format!(
                    "{} {} › {}{state}",
                    entry.workspace,
                    self.window_name_of(entry.pane).unwrap_or_default(),
                    entry.label
                ),
                hint: format!("pane {} · {}", entry.pane, entry.dir),
                style: entry.state.map_or_default(state_style),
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
        // What waits for the user at the computer, a list of its own
        // before the sessions, this one included: `later` finds them all.
        let marked = self.later_places(&self.places.lock_ok());
        for place in marked {
            let later = if place.host.is_none() && place.name == protocol::session_name() {
                self.later.clone()
            } else {
                self.session_info(&place).and_then(|info| info.later)
            };
            let Some(later) = later else {
                continue;
            };
            let ago = crate::sidebar::age(std::time::Duration::from_secs(
                super::unix_now().saturating_sub(later.at),
            ));
            all.push(Found {
                kind: "later",
                label: format!(
                    "{} {}{}",
                    protocol::LATER_MARK,
                    place.name,
                    place.host.as_ref().map_or_default(|h| format!(" · {h}"))
                ),
                hint: format!("marked {ago} ago from {}", later.by),
                style: Style::new().fg(theme::current().accent),
                go: Go::Place(place),
            });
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
                    style: item.color.map_or_default(|c| Style::new().fg(c)),
                    go: Go::Agent(i),
                });
            }
        }
        for plugin in self.plugins.lock_ok().iter() {
            all.push(Found {
                kind: "plugin",
                label: plugin.title().to_owned(),
                hint: plugin.key.map_or_default(|k| format!("^B p {k}")),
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
    pub(super) fn go(&mut self, go: Go) {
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
    pub(super) fn draw_picker(&self, frame: &mut Frame, area: Rect) {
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

        let popup = centered(area, width, sat_u16(lines.len()).saturating_add(2));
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
        let x = (inner.x + 2).saturating_add(sat_u16(picker.query.chars().count()));
        frame.set_cursor_position(Position::new(
            x.min(inner.right().saturating_sub(1)),
            inner.y,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::super::{App, Picker};

    /// What waits for the user at the computer is a list of its own in the
    /// search, this session included, and `later` finds only it.
    #[test]
    fn the_search_lists_what_is_marked_for_later() {
        let (mut app, _rx) = App::for_test();
        let search = |app: &mut App, query: &str| {
            app.picker = Some(Picker {
                query: query.into(),
                selected: 0,
                global: true,
                hives: Vec::new(),
            });
            app.found()
                .into_iter()
                .filter(|f| f.kind == "later")
                .map(|f| (f.label, f.hint))
                .collect::<Vec<_>>()
        };
        assert_eq!(search(&mut app, ""), []);
        app.later = Some(crate::protocol::Later {
            at: super::super::unix_now() - 7200,
            by: "pixel".into(),
        });
        let found = search(&mut app, "later");
        let name = crate::protocol::session_name();
        assert_eq!(
            found,
            [(format!("◷ {name}"), "marked 2h ago from pixel".to_owned())]
        );
    }
}
