use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::bindings::{self, Command, Menu};
use crate::layout::Axis;
use crate::locks::Recover;
use crate::persist;
use crate::protocol::{self, RenameTarget};

use super::{Action, App, Mode, Picker, Prompt, PromptFor, Spot, imkr_path};

/// How long after a repeatable command (focus, resize) another arrow key
/// repeats it without pressing the prefix again. Same idea as tmux's
/// `repeat-time`.
const REPEAT_TIME: Duration = Duration::from_millis(600);

/// The program of the usage popup (Ctrl+B s u): this very binary, never
/// `imkr` looked up in the PATH. A server started from a login without
/// `~/.cargo/bin` found no `imkr`, the popup ended at once with 127 and
/// was gone before it could be read.
fn usage_popup(imkr: &str) -> Vec<String> {
    [imkr, "account", "usage", "--wait"]
        .map(str::to_owned)
        .to_vec()
}

impl App {
    /// Runs the command bound to `key` after the prefix. Unbound keys just
    /// end the prefix.
    pub(super) fn command(&mut self, menu: Menu, key: KeyEvent) -> Result<()> {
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
    pub(super) fn run_command(&mut self, command: Command) -> Result<()> {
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
                self.popup_full = false;
            }
            Command::BreakPopup if self.shown_popup().is_some() => self.break_popup(),
            Command::BreakPopup => self.pane_to_popup(),
            Command::PaneToWindow(n) => self.pane_to_window(Some(n)),
            Command::PaneToNewWindow => self.pane_to_window(None),
            Command::Review => self.open_review(),
            Command::Notes => self.open_notes(),
            Command::Layouts => self.mode = Mode::Layouts(0),
            Command::Recap => self.open_recap(),
            Command::Later => self.toggle_later(&crate::app::Place {
                host: None,
                name: protocol::session_name(),
                ..Default::default()
            }),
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
            Command::Questions => self.open_questions(&protocol::session_name()),
            Command::Inbox => {
                self.inbox_answer.clear();
                self.show_leave(None);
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
                        Some("no popup open yet: plugins and `imkr popup` open them".into());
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
                #[expect(
                    clippy::cast_possible_wrap,
                    reason = "isize is at least 32 bits wherever imkr builds"
                )]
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
}

#[cfg(test)]
mod tests {
    use super::super::imkr_path;
    use super::usage_popup;

    #[test]
    fn the_usage_popup_runs_this_binary_not_the_one_in_the_path() {
        // `sh -c "imkr …"` in a server without ~/.cargo/bin in its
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
}
