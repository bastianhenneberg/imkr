use std::collections::HashSet;
use std::path::PathBuf;
use std::thread;

use anyhow::Result;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear};

use crate::layout::PaneId;
use crate::locks::Recover;
use crate::pane::{Pane, Spawn};
use crate::protocol::Request;
use crate::render::ScreenView;
use crate::sidebar;
use crate::theme;
use crate::workspace::Workspace;

use super::{App, Mode, Popup, imkr_path, pane_inner};

impl App {
    /// The popup shown now, if any.
    pub(super) fn shown_popup(&self) -> Option<PaneId> {
        let name = self.popup.as_ref().filter(|_| self.popup_shown)?;
        self.popups.get(name).map(|p| p.pane)
    }

    /// The pane that keys and pastes go to: the shown popup, else the
    /// focused pane.
    pub(super) fn input_pane(&self) -> PaneId {
        self.shown_popup().unwrap_or(self.ws.focus)
    }

    /// Where a popup is drawn: most of the panes' area, centred, or with
    /// `popup_full` the panes' area and the sidebar's.
    pub(super) fn popup_rect(&self) -> Rect {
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
    pub(super) fn toggle_popup(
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
        let over = self.popup.clone().filter(|_| self.popup_shown);
        self.popups.insert(
            name.to_owned(),
            Popup {
                pane: id,
                title,
                over,
            },
        );
        self.popup = Some(name.to_owned());
        self.popup_shown = true;
        Ok(())
    }

    /// The questions and answers of keeper session `session` on this
    /// machine in a popup over the window (`imkr question dialog`), as
    /// `Ctrl+B K` and a click on `?N` in the sidebar open them. A second
    /// time hides it again, like every popup.
    pub(super) fn open_questions(&mut self, session: &str) {
        let name = if session == crate::protocol::session_name() {
            "questions".to_owned()
        } else {
            format!("questions of {session}")
        };
        let command = [
            imkr_path(),
            "question".to_owned(),
            "dialog".to_owned(),
            session.to_owned(),
        ];
        let title = format!("{name} · Esc closes");
        if let Err(e) = self.toggle_popup(&name, Some(title), &command, None) {
            self.flash = Some(format!("no questions dialog: {e:#}"));
        }
    }

    /// Turns the shown popup into the only pane of a new window, named
    /// after it and shown. Its program runs on.
    pub(super) fn break_popup(&mut self) {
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
    pub(super) fn toggle_popup_at(&mut self, i: usize) {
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
    pub(super) fn load_plugins(&mut self) {
        let (plugins, broken) = crate::plugin::load();
        self.own_plugins = plugins;
        self.broken_plugins = broken;
        self.merge_plugins();
    }

    /// The plugins shown: this machine's, then those of the user's own
    /// machine that it has not of the same name.
    pub(super) fn merge_plugins(&mut self) {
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
    pub(super) fn run_plugin(&mut self, plugin: &crate::plugin::Plugin) {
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
    pub(super) fn run_plugin_action(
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
    pub(super) fn popup_entries(&self) -> Vec<(String, Option<crate::plugin::Plugin>)> {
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
    pub(super) fn popup_rows(&self) -> Vec<sidebar::PopupRow> {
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
                state: self
                    .popups
                    .get(&name)
                    .and_then(|popup| self.shown_state(popup.pane)),
                broken: false,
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
                state: None,
                broken: true,
            });
        }
        rows
    }

    /// Turns the focused pane into a popup, shown, named after its window if
    /// it is alone there, else after itself. Its program runs on.
    pub(super) fn pane_to_popup(&mut self) {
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
        self.popups.insert(
            name.clone(),
            Popup {
                pane: id,
                title,
                over: None,
            },
        );
        self.popup = Some(name);
        self.popup_shown = true;
        // Back as a popup should look like one, not fill the screen like
        // the window it was.
        self.popup_full = false;
    }

    /// Draws the shown popup over the panes, with the cursor in it.
    pub(super) fn draw_popup(&self, frame: &mut Frame) {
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
}
