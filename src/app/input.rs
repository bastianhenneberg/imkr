use std::time::Instant;

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;

use crate::bindings::{self, Command, Menu};
use crate::config::SETTINGS;
use crate::keys;
use crate::locks::Recover;

use super::{Action, App, Client, MENU, MenuEntry, Mode, tilde};

fn is_prefix(key: KeyEvent) -> bool {
    bindings::PREFIX.matches(key)
}

impl App {
    /// Adopts the active client's new terminal size.
    pub(super) fn resize_screen(&mut self, cols: u16, rows: u16) -> Result<()> {
        let Some(id) = self.active else {
            return Ok(());
        };
        let Some(client) = self.client_mut(id) else {
            return Ok(());
        };
        client.size = Rect::new(0, 0, cols, rows);
        // Redrawn even at the same size: its screen may hold anything.
        client.terminal = Client::terminal_for(&client.stream, Rect::default())?;
        self.fit_screen(false);
        Ok(())
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        if key.kind == KeyEventKind::Release {
            return Ok(());
        }
        if !self.list_key(key) {
            return Ok(());
        }

        match self.mode {
            Mode::Prefix(menu) => {
                // Enter, or ↑/↓ where they mean nothing else, picks from the
                // which-key menu with the arrows.
                let picks = self.config.which_key.enabled
                    && matches!(key.code, KeyCode::Enter | KeyCode::Up | KeyCode::Down)
                    && key.modifiers.is_empty()
                    && bindings::lookup(menu, key).is_none();
                let count = bindings::pick_keys(menu, &self.which_key_commands(menu)).len();
                if picks && count > 0 {
                    let at = if key.code == KeyCode::Up {
                        count - 1
                    } else {
                        0
                    };
                    self.mode = Mode::Pick(menu, at);
                    return Ok(());
                }
                self.mode = Mode::Normal;
                self.command(menu, key)
            }
            Mode::Pick(menu, at) => self.pick_key(menu, at, key),
            Mode::Help(scroll) => {
                self.mode = match key.code {
                    KeyCode::Char('j') | KeyCode::Down => Mode::Help(scroll.saturating_add(1)),
                    KeyCode::Char('k') | KeyCode::Up => Mode::Help(scroll.saturating_sub(1)),
                    KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        Mode::Help(scroll.saturating_add(10))
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        Mode::Help(scroll.saturating_sub(10))
                    }
                    _ => Mode::Normal,
                };
                Ok(())
            }
            Mode::Menu(selected) => {
                self.menu_key(key, selected);
                Ok(())
            }
            Mode::Settings(selected) => {
                self.settings_key(key, selected);
                Ok(())
            }
            Mode::Copy => {
                self.copy_key(key);
                Ok(())
            }
            Mode::Prompt => {
                self.prompt_key(key);
                Ok(())
            }
            Mode::Sidebar(selected) => {
                self.sidebar_key(key, selected);
                Ok(())
            }
            Mode::Picker => {
                self.picker_key(key);
                Ok(())
            }
            Mode::Sessions(selected) => {
                self.sessions_key(key, selected);
                Ok(())
            }
            Mode::Hives(selected) => {
                self.hives_key(key, selected);
                Ok(())
            }
            Mode::Accounts(selected) => {
                self.accounts_key(key, selected);
                Ok(())
            }
            Mode::AgentAccount(selected) => {
                self.agent_account_key(key, selected);
                Ok(())
            }
            Mode::Jump => {
                self.jump_key(key);
                Ok(())
            }
            Mode::MoveTo(window, selected) => {
                self.move_to_key(key, window, selected);
                Ok(())
            }
            Mode::Agents(selected) => {
                self.agents_key(key, selected);
                Ok(())
            }
            Mode::Inbox(selected) => {
                self.inbox_key(key, selected);
                Ok(())
            }
            Mode::Crew(selected) => {
                self.crew_key(key, selected);
                Ok(())
            }
            Mode::Review => {
                self.review_key(key);
                Ok(())
            }
            Mode::Notes => {
                self.notes_key(key);
                Ok(())
            }
            Mode::Layouts(selected) => {
                self.layouts_key(key, selected);
                Ok(())
            }
            Mode::Context(selected) => self.context_key(key, selected),
            Mode::Recap(since, selected) => {
                self.recap_key(key, since, selected);
                Ok(())
            }
            Mode::Windows(selected) => {
                self.spot_list_key(key, selected, false);
                Ok(())
            }
            Mode::Panes(selected) => {
                self.spot_list_key(key, selected, true);
                Ok(())
            }
            Mode::NewSessionWhere(selected) => {
                self.new_session_where_key(key, selected);
                Ok(())
            }
            Mode::NewSessionTemplate(selected) => {
                self.new_session_template_key(key, selected);
                Ok(())
            }
            Mode::NewWindowWhere(selected) => {
                self.new_window_where_key(key, selected)?;
                Ok(())
            }
            Mode::Marks(selected) => {
                self.marks_key(key, selected);
                Ok(())
            }
            Mode::Confirm(Action::ReuseName) => {
                self.mode = Mode::Normal;
                match key.code {
                    KeyCode::Enter | KeyCode::Char('n' | 'N' | 'y' | 'Y') => self.reuse_name(true),
                    KeyCode::Char('r' | 'R') => self.reuse_name(false),
                    _ => self.reuse = None,
                }
                Ok(())
            }
            Mode::Confirm(action) => {
                self.mode = Mode::Normal;
                let yes = matches!(key.code, KeyCode::Char('y' | 'Y'));
                if yes {
                    self.perform(action);
                } else if action == Action::AllowScreen {
                    // A silent cancel would leave the asking command
                    // waiting out its minute and a half for nothing.
                    self.refuse_screen();
                }
                self.confirm_target = None;
                self.confirm_archive = None;
                Ok(())
            }
            Mode::Repeat(until, menu)
                if Instant::now() < until
                    && bindings::lookup(menu, key).is_some_and(Command::repeatable) =>
            {
                self.command(menu, key)
            }
            _ => {
                self.mode = Mode::Normal;
                if is_prefix(key) {
                    self.mode = Mode::Prefix(Menu::Root);
                    return Ok(());
                }
                // Alt+1 … Alt+9: straight to a marked pane, like Harpoon.
                if self.config.marks_on_alt
                    && key.modifiers == KeyModifiers::ALT
                    && let KeyCode::Char(c @ '1'..='9') = key.code
                {
                    self.jump_to_mark(c as usize - '1' as usize);
                    return Ok(());
                }
                self.flash = None;
                self.selection = None;
                let target = self.input_pane();
                let Some(pane) = self.panes.get_mut(&target) else {
                    return Ok(());
                };
                // Typing brings a scrolled back pane to its live screen.
                if pane.scroll_offset() > 0 {
                    pane.scroll_to(0);
                }
                let app_cursor = pane.screen().screen().application_cursor();
                if let Some(bytes) = keys::encode(key, app_cursor) {
                    pane.note_input();
                    pane.note_typed(&bytes);
                    pane.write(&bytes)?;
                }
                Ok(())
            }
        }
    }

    /// What the user's commands or the plugins add to the which-key menu
    /// `menu`, as key and name.
    pub(super) fn which_key_commands(&self, menu: Menu) -> Vec<(char, String)> {
        match menu {
            Menu::Plugins => self
                .plugins
                .lock_ok()
                .iter()
                .flat_map(|p| {
                    let main = p.key.map(|k| (k, p.title().to_owned()));
                    let actions = p
                        .actions
                        .iter()
                        .map(|a| (a.key, format!("{} › {}", p.title(), a.title)));
                    main.into_iter().chain(actions)
                })
                .collect(),
            _ => self
                .config
                .commands
                .iter()
                .map(|c| (c.key, c.name.clone()))
                .collect(),
        }
    }

    /// A key while the which-key menu is picked from with the arrows: ↑/↓
    /// choose in a column, ←/→ the column beside, Enter or Space runs the
    /// entry (a submenu opens picked from too), Backspace goes back to the
    /// main menu, other keys work as ever.
    fn pick_key(&mut self, menu: Menu, at: usize, key: KeyEvent) -> Result<()> {
        let commands = self.which_key_commands(menu);
        let keys = bindings::pick_keys(menu, &commands);
        let count = keys.len().max(1);
        match key.code {
            KeyCode::Down => self.mode = Mode::Pick(menu, (at + 1) % count),
            KeyCode::Up => self.mode = Mode::Pick(menu, (at + count - 1) % count),
            KeyCode::Left | KeyCode::Right => {
                let columns = bindings::pick_columns(menu, &commands);
                let step = if key.code == KeyCode::Left { -1 } else { 1 };
                self.mode = Mode::Pick(menu, bindings::pick_beside(&columns, at, step));
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.mode = Mode::Normal;
                if let Some(&chosen) = keys.get(at) {
                    self.command(menu, chosen)?;
                    if let Mode::Prefix(submenu) = self.mode {
                        self.mode = Mode::Pick(submenu, 0);
                    }
                }
            }
            KeyCode::Backspace if menu != Menu::Root => self.mode = Mode::Pick(Menu::Root, 0),
            KeyCode::Backspace => {}
            KeyCode::Esc => self.mode = Mode::Normal,
            _ => {
                self.mode = Mode::Normal;
                self.command(menu, key)?;
            }
        }
        Ok(())
    }

    /// Moves through the quit menu with arrows or j/k and picks an entry
    /// with Enter or its letter. Choosing an entry there is already a
    /// deliberate decision, so it is not confirmed again.
    fn menu_key(&mut self, key: KeyEvent, selected: usize) {
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Menu((selected + MENU.len() - 1) % MENU.len());
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Menu((selected + 1) % MENU.len());
                return;
            }
            KeyCode::Enter => Some(MENU[selected].1),
            KeyCode::Char(c) => MENU.iter().find(|(k, _)| *k == c).map(|&(_, e)| e),
            _ => None,
        };
        let Some(entry) = pick else { return };
        self.mode = Mode::Normal;
        match entry {
            MenuEntry::Detach => self.detach_active(),
            MenuEntry::ClosePane => self.close(self.ws.focus),
            MenuEntry::EndSession => self.quit = true,
        }
    }

    /// Moves through the settings and changes the selected one. Every
    /// change applies right away and is saved to the config file.
    fn settings_key(&mut self, key: KeyEvent, selected: usize) {
        let count = SETTINGS.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | ',') => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Settings((selected + count - 1) % count);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Settings((selected + 1) % count);
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'h' | 'l') | KeyCode::Left | KeyCode::Right => {
                let forward = !matches!(key.code, KeyCode::Left | KeyCode::Char('h'));
                (SETTINGS[selected].step)(&mut self.config, forward);
                self.apply_theme();
                self.config_note = Some(match self.config.save() {
                    Ok(path) => format!("saved to {}", tilde(&path)),
                    Err(e) => format!("not saved: {e:#}"),
                });
                self.sync_boot();
            }
            _ => {}
        }
    }
}
