use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::menu;
use crate::persist;
use crate::protocol;

use super::{AgentAt, App, Mark, Mode, Place, digit_char, marks_path};

impl App {
    /// Marks the focused pane for Alt+1 … Alt+9, after the marks there are.
    pub(super) fn mark_focused(&mut self) {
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
    pub(super) fn mark_agent(&mut self, at: Option<AgentAt>) {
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
    pub(super) fn jump_to_mark(&mut self, i: usize) {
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
    pub(super) fn mark_items(&self) -> Vec<menu::MenuItem> {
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
                    key: digit_char(i + 1),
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
    pub(super) fn marks_key(&mut self, key: KeyEvent, selected: usize) {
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
}
