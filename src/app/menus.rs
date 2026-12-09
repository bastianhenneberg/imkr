use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

use crate::agent::AgentState;
use crate::bindings;
use crate::locks::Recover;
use crate::menu;
use crate::pane::Pane;
use crate::protocol;
use crate::sidebar;

use super::{
    AgentAt, AgentEntry, App, MENU, MenuEntry, Mode, PaneEntry, Place, Prompt, PromptFor, Spot,
    WindowEntry, digit_char, list_key_char, tilde, with_title,
};

/// How many agents are in each state, in `protocol::SESSION_ORDER`: "◆1 ●2".
fn state_counts(states: &[AgentState]) -> String {
    protocol::SESSION_ORDER
        .into_iter()
        .filter_map(|state| {
            let n = states.iter().filter(|s| **s == state).count();
            (n > 0).then(|| format!("{}{n}", state.symbol()))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a list item matches a search: every word of it somewhere in
/// its title or hint, ignoring case.
fn list_matches(item: &menu::MenuItem, query: &str) -> bool {
    let text = format!("{} {}", item.title, item.hint).to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

impl App {
    /// Every agent, those that need the user first and among them the
    /// longest waiting: this session's, then by where they run. Each with
    /// where it is, for `agents_key`.
    pub(super) fn agent_choices(&self) -> (Vec<AgentAt>, Vec<menu::MenuItem>) {
        self.agent_entries()
            .into_iter()
            .map(|(_, at, item)| (at, item))
            .unzip()
    }

    /// `agent_choices` with each agent's state.
    pub(super) fn agent_entries(&self) -> Vec<(AgentState, AgentAt, menu::MenuItem)> {
        let now = Instant::now();
        let mut all: Vec<AgentEntry> = Vec::new();
        let here = self.machine_label(None);
        for (&id, &(_, since)) in &self.agents {
            let (Some(pane), Some(state), Some(n)) = (
                self.panes.get(&id),
                self.shown_state(id),
                self.workspace_of(id),
            ) else {
                continue;
            };
            let program = pane
                .name
                .clone()
                .or_else(|| pane.program())
                .unwrap_or_default();
            let dir = self.window_name_of(id).unwrap_or_else(|| {
                pane.cwd()
                    .and_then(|c| c.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_default()
            });
            let program = with_title(format!("{n} {dir} › {program}"), &pane.title());
            let mut place = match pane.meta() {
                Some(meta) => format!("this session · {}", meta.label()),
                None => "this session".into(),
            };
            if self.keeper {
                place = format!("{} {place}", crate::keeper::MARK);
            }
            all.push((
                state,
                now - since,
                AgentAt::Here(id),
                program,
                place,
                here.clone(),
            ));
        }
        let keepers = self.keeper_places(&self.places.lock_ok().clone());
        for (i, (place, agent)) in self.other_agents().into_iter().enumerate() {
            let Some(state) = AgentState::from_name(&agent.state) else {
                continue;
            };
            let keeper = keepers.contains(&place);
            let group = self.machine_label(place.host.as_deref());
            let program = with_title(
                format!("{} {} › {}", agent.workspace, agent.dir, agent.program),
                &agent.title,
            );
            let since = Duration::from_secs(agent.since);
            let mut place = if agent.meta.is_empty() {
                place.name
            } else {
                format!("{} · {}", place.name, agent.meta)
            };
            if keeper {
                place = format!("{} {place}", crate::keeper::MARK);
            }
            all.push((state, since, AgentAt::Other(i), program, place, group));
        }
        // By machine, this one first, and within each those waiting first.
        let mut machines: Vec<Option<String>> = Vec::new();
        for entry in &all {
            if !machines.contains(&entry.5) {
                machines.push(entry.5.clone());
            }
        }
        all.sort_by_key(|(state, since, .., group)| {
            (
                machines.iter().position(|m| m == group),
                sidebar::urgency(*state),
                std::cmp::Reverse(*since),
            )
        });
        all.into_iter()
            .enumerate()
            .map(|(i, (state, since, at, program, place, group))| {
                let item = menu::MenuItem {
                    key: if i < 9 { digit_char(i + 1) } else { ' ' },
                    title: format!("{} {program}", state.symbol()),
                    hint: match (state, &at) {
                        (AgentState::Failed, AgentAt::Here(id)) => format!(
                            "{place} · {} · {}",
                            self.panes.get(id).map_or("error", Pane::failure_reason),
                            sidebar::age(since)
                        ),
                        _ => format!("{place} · {}", sidebar::age(since)),
                    },
                    danger: state == AgentState::Blocked,
                    apart: false,
                    color: sidebar::state_style(state).fg,
                    group,
                    marks: Vec::new(),
                };
                (state, at, item)
            })
            .collect()
    }

    /// The panes of every other session, here and on the other machines,
    /// with where they are. Sessions from versions before list only their
    /// agents.
    fn other_panes(&self) -> Vec<(Place, protocol::AgentInfo)> {
        let local = self.places.lock_ok().local.clone();
        let hosts = self.known_hosts();
        let mut groups: Vec<(Option<String>, protocol::SessionInfo)> =
            local.into_iter().map(|s| (None, s)).collect();
        if let Some(origin) = &self.origin {
            for session in &origin.infos {
                groups.push((Some(origin.host.clone()), session.clone()));
            }
        }
        for (host, sessions) in hosts {
            for session in sessions.into_iter().flatten() {
                groups.push((Some(host.clone()), session));
            }
        }
        let mut out = Vec::new();
        for (host, session) in groups {
            let panes = if session.all_panes.is_empty() {
                session.agent_panes.clone()
            } else {
                session.all_panes.clone()
            };
            for pane in panes {
                let place = Place {
                    host: host.clone(),
                    name: session.name.clone(),
                    ..Default::default()
                };
                out.push((place, pane));
            }
        }
        out
    }

    /// Every window everywhere: this session's first, then those of the
    /// other sessions on every machine. Each with what its agents do, in
    /// the sidebar's colours, and its programs.
    pub(super) fn window_items(&self) -> (Vec<Spot>, Vec<menu::MenuItem>) {
        let mut entries: Vec<WindowEntry> = Vec::new();
        for n in self.workspaces() {
            let Some(ws) = self.workspace_ref(n) else {
                continue;
            };
            let panes = ws.panes();
            let name = ws
                .name
                .clone()
                .or_else(|| {
                    let cwd = self.panes.get(&ws.focus)?.cwd()?;
                    Some(cwd.file_name()?.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            let states = panes
                .iter()
                .filter_map(|&id| self.shown_state(id))
                .collect();
            let programs = panes
                .iter()
                .filter_map(|id| {
                    let pane = self.panes.get(id)?;
                    pane.name.clone().or_else(|| pane.program())
                })
                .collect();
            let at = if n == self.workspace {
                "shown".to_owned()
            } else {
                "this session".to_owned()
            };
            entries.push(WindowEntry {
                spot: Spot::Window(n),
                number: n,
                name,
                states,
                programs,
                at,
                group: self.machine_label(None),
            });
        }
        let mut groups: Vec<(Place, u8, Vec<protocol::AgentInfo>)> = Vec::new();
        for (place, pane) in self.other_panes() {
            match groups
                .iter_mut()
                .find(|(p, n, _)| *p == place && *n == pane.workspace)
            {
                Some((_, _, panes)) => panes.push(pane),
                None => groups.push((place, pane.workspace, vec![pane])),
            }
        }
        for (place, n, panes) in groups {
            let states = panes
                .iter()
                .filter_map(|p| AgentState::from_name(&p.state))
                .collect();
            let programs = panes.iter().map(|p| p.program.clone()).collect();
            entries.push(WindowEntry {
                at: place.name.clone(),
                group: self.machine_label(place.host.as_deref()),
                spot: Spot::Elsewhere(place, panes[0].pane),
                number: n,
                name: panes[0].dir.clone(),
                states,
                programs,
            });
        }
        entries
            .into_iter()
            .enumerate()
            .map(|(i, entry)| {
                let WindowEntry {
                    spot,
                    number: n,
                    name,
                    states,
                    programs,
                    at,
                    group,
                } = entry;
                let urgent = states.iter().copied().min_by_key(|s| sidebar::urgency(*s));
                let mut hint = vec![at];
                let counts = state_counts(&states);
                if !counts.is_empty() {
                    hint.push(counts);
                }
                hint.push(programs.join(", "));
                let item = menu::MenuItem {
                    key: list_key_char(i),
                    title: match urgent {
                        Some(state) => format!("{} {n} {name}", state.symbol()),
                        None => format!("  {n} {name}"),
                    },
                    hint: hint.join(" · "),
                    danger: false,
                    apart: false,
                    color: urgent.and_then(|state| sidebar::state_style(state).fg),
                    group,
                    marks: Vec::new(),
                };
                (spot, item)
            })
            .unzip()
    }

    /// Every pane everywhere: this session's, then those of the other
    /// sessions on every machine, each after its window.
    pub(super) fn pane_items(&self) -> (Vec<Spot>, Vec<menu::MenuItem>) {
        let mut entries: Vec<PaneEntry> = Vec::new();
        let here = self.machine_label(None);
        for n in self.workspaces() {
            let Some(ws) = self.workspace_ref(n) else {
                continue;
            };
            for id in ws.panes() {
                let Some(pane) = self.panes.get(&id) else {
                    continue;
                };
                let program = pane
                    .name
                    .clone()
                    .or_else(|| pane.program())
                    .unwrap_or_default();
                let window = self.window_name_of(id).unwrap_or_default();
                let dir = pane.cwd().map_or_default(|c| tilde(&c));
                entries.push((
                    Spot::Pane(id),
                    format!("{n} {window} › {program}"),
                    self.shown_state(id),
                    format!("this session · pane {id} · {dir}"),
                    here.clone(),
                ));
            }
        }
        for (place, pane) in self.other_panes() {
            let group = self.machine_label(place.host.as_deref());
            entries.push((
                Spot::Elsewhere(place.clone(), pane.pane),
                format!("{} {} › {}", pane.workspace, pane.dir, pane.program),
                AgentState::from_name(&pane.state),
                place.name,
                group,
            ));
        }
        entries
            .into_iter()
            .enumerate()
            .map(|(i, (spot, label, state, hint, group))| {
                let item = menu::MenuItem {
                    key: list_key_char(i),
                    title: match state {
                        Some(state) => format!("{} {label}", state.symbol()),
                        None => format!("  {label}"),
                    },
                    hint,
                    danger: false,
                    apart: false,
                    color: state.and_then(|state| sidebar::state_style(state).fg),
                    group,
                    marks: Vec::new(),
                };
                (spot, item)
            })
            .unzip()
    }

    /// Keys of the window and pane lists: Enter or a digit goes there.
    pub(super) fn spot_list_key(&mut self, key: KeyEvent, selected: usize, panes: bool) {
        let spots = if panes {
            self.pane_items().0
        } else {
            self.window_items().0
        };
        let mode = |i| {
            if panes {
                Mode::Panes(i)
            } else {
                Mode::Windows(i)
            }
        };
        let count = spots.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = mode((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = mode((selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c @ '1'..='9') => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        if let Some(spot) = spots.into_iter().nth(pick) {
            self.go_spot(spot);
        }
    }

    fn go_spot(&mut self, spot: Spot) {
        match spot {
            Spot::Window(n) => self.switch_workspace(n),
            Spot::Pane(id) => self.reveal(id),
            Spot::Elsewhere(place, pane) => {
                if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
                    self.flash =
                        Some("this terminal's imkr is too old for other machines, reattach".into());
                } else if self.active_caps().is_some_and(|caps| caps.panes) {
                    self.switch_session(format!("{}#{pane}", place.target()));
                } else {
                    self.switch_session(place.target());
                }
            }
        }
    }

    /// Enter or a digit goes to that agent, here or wherever it runs.
    pub(super) fn agents_key(&mut self, key: KeyEvent, selected: usize) {
        let (targets, _) = self.agent_choices();
        let count = targets.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Agents((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Agents((selected + 1) % count);
                return;
            }
            KeyCode::Char('m') => {
                self.mark_agent(targets.get(selected).copied());
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        match targets.get(pick) {
            Some(AgentAt::Here(id)) => self.reveal(*id),
            Some(AgentAt::Other(i)) => self.go_to_other_agent(*i),
            None => {}
        }
    }

    /// Where a window can move: every other running session, then a new
    /// one.
    pub(super) fn move_to_items(&self) -> (Vec<String>, Vec<menu::MenuItem>) {
        let current = protocol::session_name();
        let names: Vec<String> = protocol::sessions()
            .into_iter()
            .filter(|name| *name != current)
            .collect();
        let mut items: Vec<menu::MenuItem> = names
            .iter()
            .enumerate()
            .map(|(i, name)| menu::MenuItem {
                key: digit_char((i + 1) % 10),
                title: name.clone(),
                hint: String::new(),
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            })
            .collect();
        items.push(menu::MenuItem {
            key: 'n',
            title: "new session…".into(),
            hint: "started for this window".into(),
            danger: false,
            apart: true,
            color: None,
            group: None,
            marks: Vec::new(),
        });
        (names, items)
    }

    /// Enter or a digit moves window `window` to that session, n asks for
    /// the name of a new one.
    pub(super) fn move_to_key(&mut self, key: KeyEvent, window: u8, selected: usize) {
        let (names, items) = self.move_to_items();
        // The arrows stay on the running sessions: a new one takes n.
        let count = items.iter().filter(|item| !item.apart).count().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::MoveTo(window, (selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::MoveTo(window, (selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c) => match items.iter().position(|item| item.key == c) {
                Some(i) => i,
                None => return,
            },
            _ => return,
        };
        self.mode = Mode::Normal;
        if let Some(name) = names.get(pick) {
            if let Err(e) = self.move_window(window, &name.clone()) {
                self.flash = Some(e);
            }
        } else {
            self.prompt = Some(Prompt {
                purpose: PromptFor::MoveWindow(window),
                text: String::new(),
            });
            self.mode = Mode::Prompt;
        }
    }

    /// The list shown now, if one is: its items and the one selected.
    fn list_state(&self) -> Option<(Vec<menu::MenuItem>, usize)> {
        Some(match self.mode {
            Mode::Sessions(s) => (self.session_items().1, s),
            Mode::Agents(s) => (self.agent_choices().1, s),
            Mode::Windows(s) => (self.window_items().1, s),
            Mode::Panes(s) => (self.pane_items().1, s),
            Mode::Hives(s) => (self.hive_items().1, s),
            Mode::MoveTo(_, s) => (self.move_to_items().1, s),
            Mode::Marks(s) => (self.mark_items(), s),
            Mode::NewWindowWhere(s) => {
                let mut items = self.session_items().1;
                items.retain(|item| !item.apart);
                (items, s)
            }
            Mode::NewSessionWhere(s) => (self.machine_choices().1, s),
            Mode::NewSessionTemplate(s) => (self.template_choices().1, s),
            _ => return None,
        })
    }

    fn set_list_selected(&mut self, i: usize) {
        match &mut self.mode {
            Mode::Sessions(s)
            | Mode::Agents(s)
            | Mode::Windows(s)
            | Mode::Panes(s)
            | Mode::Hives(s)
            | Mode::Marks(s)
            | Mode::NewWindowWhere(s)
            | Mode::NewSessionWhere(s)
            | Mode::NewSessionTemplate(s)
            | Mode::MoveTo(_, s) => *s = i,
            _ => {}
        }
    }

    /// The search in every list: `/` starts it, typing narrows the list,
    /// the arrows move through what matches, Enter picks, Esc clears the
    /// search and then closes the list. False when the key is handled.
    pub(super) fn list_key(&mut self, key: KeyEvent) -> bool {
        let Some((items, selected)) = self.list_state() else {
            self.list_query = None;
            return true;
        };
        let Some(mut query) = self.list_query.clone() else {
            if key.code == KeyCode::Char('/') {
                self.list_query = Some(String::new());
                return false;
            }
            return true;
        };
        let visible: Vec<usize> = (0..items.len())
            .filter(|&i| list_matches(&items[i], &query))
            .collect();
        let at = visible.iter().position(|&i| i == selected);
        match key.code {
            KeyCode::Esc if query.is_empty() => {
                self.list_query = None;
                self.mode = Mode::Normal;
            }
            KeyCode::Esc => self.list_query = Some(String::new()),
            KeyCode::Up | KeyCode::Down | KeyCode::Tab if !visible.is_empty() => {
                let n = visible.len();
                let next = match (key.code, at) {
                    (KeyCode::Up, Some(at)) => (at + n - 1) % n,
                    (_, Some(at)) => (at + 1) % n,
                    (_, None) => 0,
                };
                self.set_list_selected(visible[next]);
            }
            KeyCode::Enter => {
                let Some(&pick) = at.map(|at| &visible[at]).or(visible.first()) else {
                    return false;
                };
                self.set_list_selected(pick);
                self.list_query = None;
                // The list itself takes it from here.
                return true;
            }
            KeyCode::Backspace => {
                query.pop();
                self.list_query = Some(query);
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                query.push(c);
                if let Some(&first) = (0..items.len())
                    .filter(|&i| list_matches(&items[i], &query))
                    .collect::<Vec<_>>()
                    .first()
                {
                    self.set_list_selected(first);
                }
                self.list_query = Some(query);
            }
            _ => {}
        }
        false
    }

    pub(super) fn draw_list(
        &self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        items: &[menu::MenuItem],
        selected: usize,
        keys: &[bindings::KeyHint],
    ) {
        let mut keys = keys.to_vec();
        keys.insert(keys.len().saturating_sub(1), ("/", "search"));
        let Some(query) = &self.list_query else {
            let selected = selected.min(items.len().saturating_sub(1));
            menu::draw_choices(frame, area, title, items, selected, &keys);
            return;
        };
        let mut shown = Vec::new();
        let mut at = 0;
        for (i, item) in items.iter().enumerate() {
            if list_matches(item, query) {
                if i == selected {
                    at = shown.len();
                }
                shown.push(item.clone());
            }
        }
        if shown.is_empty() {
            shown.push(menu::MenuItem {
                key: ' ',
                title: "no match".into(),
                hint: "Esc clears the search".into(),
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            });
        }
        let title = format!("{title}· /{query}▏ ");
        menu::draw_choices(frame, area, &title, &shown, at, &keys);
    }

    pub(super) fn menu_items(&self) -> Vec<menu::MenuItem> {
        let shells = self.panes.len();
        MENU.iter()
            .map(|&(key, entry)| match entry {
                MenuEntry::Detach => menu::MenuItem {
                    key,
                    title: "Detach".into(),
                    hint: "shells keep running, `imkr` brings you back".into(),
                    danger: false,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                },
                MenuEntry::ClosePane => menu::MenuItem {
                    key,
                    title: format!("Close pane {}", self.ws.focus),
                    hint: "ends the program running in it".into(),
                    danger: true,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                },
                MenuEntry::EndSession => menu::MenuItem {
                    key,
                    title: "End session".into(),
                    hint: format!(
                        "closes all {shells} {}",
                        if shells == 1 { "shell" } else { "shells" }
                    ),
                    danger: true,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::menu;

    use super::list_matches;

    #[test]
    fn search_matches_every_word_in_title_or_hint() {
        let item = menu::MenuItem {
            key: '1',
            title: "brain".into(),
            hint: "⇄ workstation".into(),
            danger: false,
            apart: false,
            color: None,
            group: None,
            marks: Vec::new(),
        };
        assert!(list_matches(&item, ""));
        assert!(list_matches(&item, "BRA"));
        assert!(list_matches(&item, "work brain"));
        assert!(!list_matches(&item, "brain laptop"));
    }
}
