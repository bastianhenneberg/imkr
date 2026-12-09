use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};

use crate::persist;
use crate::protocol::{self, RenameTarget, Reply};
use crate::theme;
use crate::workspace::Workspace;

use super::{Action, App, DIR_ROWS, Mode, NewStart, Place, Prompt, PromptFor, centered, sat_u16};

/// Names are cut to this many characters.
const MAX_NAME: usize = 32;
const MAX_PATH: usize = 400;

impl App {
    /// Opens the name prompt for `target`, filled with its current name.
    pub(super) fn start_prompt(&mut self, target: RenameTarget) {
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

    pub(super) fn workspace_ref(&self, n: u8) -> Option<&Workspace> {
        if n == self.workspace {
            Some(&self.ws)
        } else {
            self.hidden.get(&n)
        }
    }

    /// Typing a name: Enter saves it, an empty name clears it, Esc cancels.
    pub(super) fn prompt_key(&mut self, key: KeyEvent) {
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
            KeyCode::Backspace | KeyCode::Char('u' | 'w') if ctrl => prompt.text.clear(),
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
    pub(super) fn rename(&mut self, target: RenameTarget, name: Option<String>) -> Reply {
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
                pane.name.clone_from(&name);
            }
            RenameTarget::Workspace(n) => {
                let ws = if n == self.workspace {
                    &mut self.ws
                } else {
                    self.hidden.get_mut(&n).ok_or(format!("no window {n}"))?
                };
                ws.name.clone_from(&name);
            }
        }
        Ok(serde_json::json!({ "name": name }))
    }

    /// The name prompt in the middle of the screen, with the terminal cursor
    /// at the end of the text.
    pub(super) fn draw_prompt(&self, frame: &mut Frame, area: Rect) {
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
        let width = (sat_u16(MAX_NAME) + 8).max(72);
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
                    PromptFor::RenameSession(_) | PromptFor::RenameHive(_) => {
                        "Enter rename · letters, digits, - and _"
                    }
                    PromptFor::SaveHive => "Enter save · letters, digits, - and _ · Esc cancel",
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
        let popup = centered(area, width, sat_u16(lines.len()).saturating_add(2));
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
        let x = (inner.x + 2).saturating_add(sat_u16(shown.chars().count()));
        frame.set_cursor_position(Position::new(
            x.min(inner.right().saturating_sub(1)),
            inner.y,
        ));
    }

    /// A warning box in the middle of the screen, asking to confirm `action`.
    pub(super) fn draw_confirm(&self, frame: &mut Frame, area: Rect, action: Action) {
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
                    .map_or_default(|name| format!(" ({name})"));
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
                // The hive left behind is saved as it is now.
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

        let width = sat_u16(text.iter().map(Line::width).max().unwrap_or(0)).saturating_add(6);
        let height = sat_u16(text.len()).saturating_add(2);
        let popup = centered(area, width, height);

        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(warning)
            .title(Span::styled(format!(" ⚠{title}"), warning))
            .padding(Padding::horizontal(2));
        frame.render_widget(Clear, popup);
        frame.render_widget(Paragraph::new(text).block(block), popup);
    }
}
