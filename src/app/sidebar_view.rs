use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::agent::AgentState;
use crate::config::Side;
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::pane::Pane;
use crate::persist::{SidebarSessions, SidebarWidth};
use crate::protocol::{self, RenameTarget};
use crate::sidebar;

use super::places::KnownHosts;
use super::{Action, App, Boss, Mode, Place, hosted_command, root_hosts, tilde, tree_order};

/// The sidebar's width set by hand as kept at `path`, and when that file
/// last changed.
pub(super) fn read_sidebar_width(path: &Path) -> (Option<SidebarWidth>, Option<SystemTime>) {
    let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    (SidebarWidth::load(path), changed)
}

/// The sessions on the client's machine, with their agents if the client
/// sent them, else just by name, as clients from before do.
fn origin_infos(origin: &protocol::Origin) -> Vec<protocol::SessionInfo> {
    if !origin.infos.is_empty() {
        return origin.infos.clone();
    }
    origin
        .sessions
        .iter()
        .map(|name| protocol::SessionInfo {
            name: name.clone(),
            ..Default::default()
        })
        .collect()
}

/// The pane a window shows from another machine (`imkr hosted H PANE
/// [SESSION]`): host, session and pane there.
fn hosted_target(argv: &[String]) -> Option<(String, String, PaneId)> {
    hosted_command(argv)?;
    let host = argv.get(2)?.clone();
    let pane = argv.get(3)?.parse().ok()?;
    let session = argv
        .get(4)
        .cloned()
        .unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned());
    Some((host, session, pane))
}

/// The panes of a session elsewhere for the sidebar's tree, window by
/// window: every pane, or its agents from a version that lists no others.
fn info_leaves(info: &protocol::SessionInfo) -> Vec<sidebar::PaneLeaf> {
    let panes = if info.all_panes.is_empty() {
        &info.agent_panes
    } else {
        &info.all_panes
    };
    let mut leaves: Vec<sidebar::PaneLeaf> = panes
        .iter()
        .map(|pane| sidebar::PaneLeaf {
            pane: pane.pane,
            window: pane.workspace,
            window_name: pane.dir.clone(),
            program: pane.program.clone(),
            state: pane.agent_state(),
            since: Duration::from_secs(pane.since),
            title: pane.title.clone(),
            meta: String::new(),
            focused: false,
        })
        .collect();
    leaves.sort_by_key(|leaf| leaf.window);
    leaves
}

impl App {
    /// The state to show for pane `id`: done while an idle agent has not
    /// been looked at.
    pub(super) fn shown_state(&self, id: PaneId) -> Option<AgentState> {
        let (state, _) = self.agents.get(&id)?;
        if *state == AgentState::Idle && self.unseen.contains(&id) {
            Some(AgentState::Done)
        } else {
            Some(*state)
        }
    }

    /// The name of the window pane `id` is in, else the name of its
    /// directory, which is what the sidebar calls a window without one.
    pub(super) fn window_name_of(&self, id: PaneId) -> Option<String> {
        let n = self.workspace_of(id)?;
        let ws = self.workspace_ref(n)?;
        ws.name.clone().or_else(|| {
            let cwd = self.panes.get(&ws.focus)?.cwd()?;
            Some(cwd.file_name()?.to_string_lossy().into_owned())
        })
    }

    /// The number of the workspace that contains pane `id`.
    /// This session's agent dots: each agent's state and window.
    pub(super) fn own_dots(&self) -> Vec<(AgentState, Option<u8>)> {
        let mut dots: Vec<(AgentState, Option<u8>)> = self
            .panes
            .keys()
            .filter_map(|&id| Some((self.shown_state(id)?, self.workspace_of(id))))
            .collect();
        protocol::sort_dots(&mut dots);
        dots
    }

    pub(super) fn workspace_of(&self, id: PaneId) -> Option<u8> {
        if self.ws.contains(id) {
            return Some(self.workspace);
        }
        self.hidden
            .iter()
            .find_map(|(n, ws)| ws.contains(id).then_some(*n))
    }

    /// Shows pane `id`, switching to its workspace if needed.
    pub(super) fn reveal(&mut self, id: PaneId) {
        if !self.ws.contains(id) {
            let Some(n) = self.workspace_of(id) else {
                return;
            };
            self.show(n);
        }
        self.ws.focus(id);
    }

    /// This session's panes for the sidebar's tree, window by window.
    fn own_leaves(&self) -> Vec<sidebar::PaneLeaf> {
        let now = Instant::now();
        let mut leaves = Vec::new();
        for n in self.workspaces() {
            let ws = if n == self.workspace {
                &self.ws
            } else {
                &self.hidden[&n]
            };
            for id in ws.panes() {
                let Some(pane) = self.panes.get(&id) else {
                    continue;
                };
                let state = self.shown_state(id);
                let focused = id == self.ws.focus;
                leaves.push(sidebar::PaneLeaf {
                    pane: id,
                    window: n,
                    window_name: self.window_name_of(id).unwrap_or_default(),
                    program: pane
                        .name
                        .clone()
                        .or_else(|| pane.program())
                        .unwrap_or_default(),
                    state,
                    since: self
                        .agents
                        .get(&id)
                        .map_or_default(|&(_, since)| now - since),
                    title: state.map_or_default(|_| pane.title()),
                    meta: if focused && state.is_some() {
                        pane.meta_label()
                    } else {
                        String::new()
                    },
                    focused,
                });
            }
        }
        leaves
    }

    /// What the sidebar shows.
    pub(super) fn sidebar_data(&self) -> sidebar::Data {
        let dir_name = |id: PaneId| {
            self.panes
                .get(&id)
                .and_then(Pane::cwd)
                .and_then(|cwd| cwd.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default()
        };
        let workspaces = self
            .workspaces()
            .into_iter()
            .map(|n| {
                let ws = if n == self.workspace {
                    &self.ws
                } else {
                    &self.hidden[&n]
                };
                let states: Vec<AgentState> = ws
                    .panes()
                    .iter()
                    .filter_map(|id| self.shown_state(*id))
                    .collect();
                sidebar::WorkspaceRow {
                    number: n,
                    name: ws.name.clone().unwrap_or_else(|| dir_name(ws.focus)),
                    active: n == self.workspace,
                    state: states.iter().copied().min_by_key(|s| sidebar::urgency(*s)),
                    agents: states.len(),
                }
            })
            .collect();

        let branch = self.focused_cwd().and_then(|cwd| sidebar::git_branch(&cwd));
        // Taken apart from the rest: `machine_label` below takes the lock.
        let phones = self
            .places
            .lock_ok()
            .remote_devices
            .iter()
            .map(|seen| (seen.device.clone(), seen.viewing.clone()))
            .collect();
        sidebar::Data {
            phones,
            workspaces,
            sessions: self.session_rows(),
            popups: self.popup_rows(),
            branch,
            changes: self.git.as_ref().map_or_default(|g| g.changes.clone()),
            files: self.file_rows(),
            tab: (self.config.sidebar.layout == crate::config::SidebarLayout::Tabs)
                .then_some(self.sidebar_tab),
            nerd_font: self.config.nerd_font,
            compact: self.config.sidebar.compact,
            width: self
                .sidebar
                .map_or_else(|| self.sidebar_width(), |area| area.width),
            view: self.sessions_view(),
            machine: self.sidebar_machine.clone(),
        }
    }

    /// Which sessions the sidebar's tree shows: as set by hand, unless the
    /// config's `[sidebar] sessions` changed since.
    pub(super) fn sessions_view(&self) -> crate::config::SessionsView {
        SidebarSessions::over(self.sidebar_view_set, self.config.sidebar.sessions)
    }

    /// Switches the sidebar's tree on round: the session the user is in
    /// with its family, its machine's, every session; and writes it down
    /// for every session. The machine view starts on the user's machine.
    pub(super) fn next_sessions_view(&mut self) {
        self.sidebar_machine = None;
        self.set_sessions_view(self.sessions_view().next());
    }

    /// Shows only the sessions of machine `machine` (its label in the
    /// tree), see `next_sessions_view`.
    pub(super) fn show_machine(&mut self, machine: Option<String>) {
        self.sidebar_machine = machine;
        self.set_sessions_view(crate::config::SessionsView::Machine);
    }

    /// Shows the sessions of `view` in the sidebar's tree, kept for every
    /// session.
    fn set_sessions_view(&mut self, view: crate::config::SessionsView) {
        let set = SidebarSessions {
            sessions: view,
            config_sessions: self.config.sidebar.sessions,
        };
        self.sidebar_view_set = Some(set);
        self.sidebar_scroll = 0;
        let Some(path) = self.sidebar_width_path.clone() else {
            return;
        };
        match set.save(&path) {
            Ok(()) => self.sidebar_set_seen = read_sidebar_width(&path).1,
            Err(e) => self.flash = Some(format!("sidebar view not kept: {e:#}")),
        }
    }

    /// `change` to the session tree's view from the sidebar's keyboard,
    /// which stays on the tree's heading.
    fn change_view_here(&mut self, change: impl FnOnce(&mut Self)) {
        change(self);
        let targets = sidebar::targets(&self.sidebar_data());
        let heading = targets
            .iter()
            .position(|t| *t == sidebar::Target::SessionsView)
            .unwrap_or(0);
        self.mode = Mode::Sidebar(heading);
    }

    /// Shows only the sessions of the machine of row `i` of the sessions,
    /// from a click on its machine's line.
    pub(super) fn show_machine_of_row(&mut self, i: usize) {
        let machine = self
            .sidebar_data()
            .sessions
            .get(i)
            .and_then(|row| row.machine.clone());
        self.show_machine(machine);
    }

    /// Goes to the next session that waits for the user outside the ones
    /// the sidebar's tree shows (`sidebar::next_waiting`).
    pub(super) fn go_to_next_waiting(&mut self) {
        match sidebar::next_waiting(&self.sidebar_data()) {
            Some(i) => self.go_to_row(i),
            None => self.flash = Some("no other session is waiting".into()),
        }
    }

    /// The sidebar's width: as set by hand, unless the config's `[sidebar]
    /// width` changed since; within `sidebar::MIN_WIDTH` and `MAX_WIDTH`.
    pub(super) fn sidebar_width(&self) -> u16 {
        sidebar::clamp_width(SidebarWidth::over(
            self.sidebar_set,
            self.config.sidebar.width,
        ))
    }

    /// Sets the sidebar's width by hand, no wider than the screen leaves
    /// room for (`sidebar_room`), and with `keep` writes it down for every
    /// session; dragging keeps it once the button is let go.
    pub(super) fn set_sidebar_width(&mut self, width: u16, keep: bool) {
        let width = sidebar::clamp_width(width.min(self.sidebar_room()));
        if width != self.sidebar_width() {
            self.sidebar_set = Some(SidebarWidth {
                width,
                config_width: self.config.sidebar.width,
            });
        }
        if keep {
            self.keep_sidebar_width();
        }
    }

    /// Writes the sidebar's width set by hand down for every session.
    pub(super) fn keep_sidebar_width(&mut self) {
        let (Some(set), Some(path)) = (self.sidebar_set, self.sidebar_width_path.clone()) else {
            return;
        };
        if SidebarWidth::load(&path) == Some(set) {
            return;
        }
        match set.save(&path) {
            Ok(()) => self.sidebar_set_seen = read_sidebar_width(&path).1,
            Err(e) => self.flash = Some(format!("sidebar width not kept: {e:#}")),
        }
    }

    /// Takes up the sidebar's width and session view another session set
    /// by hand.
    pub(super) fn follow_sidebar_file(&mut self) {
        if matches!(self.drag, Some(super::Drag::Sidebar)) {
            return;
        }
        let Some(path) = &self.sidebar_width_path else {
            return;
        };
        let (set, changed) = read_sidebar_width(path);
        if changed != self.sidebar_set_seen {
            self.sidebar_set = set;
            self.sidebar_view_set = SidebarSessions::load(path);
            self.sidebar_set_seen = changed;
        }
    }

    /// Ctrl or Alt with ←/→ in the sidebar: moves its edge towards the
    /// panes by 1 or 5 columns, as they resize panes after the prefix.
    fn sidebar_resize_key(&mut self, key: KeyEvent) -> bool {
        let step = if key.modifiers.contains(KeyModifiers::ALT) {
            5
        } else if key.modifiers.contains(KeyModifiers::CONTROL) {
            1
        } else {
            return false;
        };
        let wider = match (key.code, self.config.sidebar.side) {
            (KeyCode::Left, Side::Right) | (KeyCode::Right, Side::Left) => true,
            (KeyCode::Right, Side::Right) | (KeyCode::Left, Side::Left) => false,
            _ => return false,
        };
        let now = self.sidebar_width();
        let width = if wider {
            now.saturating_add(step)
        } else {
            now.saturating_sub(step)
        };
        self.set_sidebar_width(width, true);
        true
    }

    /// The sessions for the sidebar: those here, this one with its own
    /// agents, then every other machine's. Only running ones: those that
    /// stopped or were closed are in `Ctrl+B S`.
    pub(super) fn session_rows(&self) -> Vec<sidebar::SessionRow> {
        let current = protocol::session_name();
        let local = Arc::clone(&self.places.lock_ok().local);
        let states: Vec<AgentState> = self
            .panes
            .keys()
            .filter_map(|id| self.shown_state(*id))
            .collect();
        let mut own = protocol::SessionInfo {
            name: current.clone(),
            keeper: self.keeper,
            later: self.later.clone(),
            questions: self.places.lock_ok().own_questions,
            ..Default::default()
        };
        for state in states {
            *own.agents.entry(state.name().to_owned()).or_default() += 1;
        }
        let mut here: Vec<&protocol::SessionInfo> = local.iter().collect();
        here.push(&own);
        // What runs first, keepers on top, then what can come back.
        here.sort_by(|a, b| {
            (a.dormant.is_some(), !a.keeper, &a.name).cmp(&(
                b.dormant.is_some(),
                !b.keeper,
                &b.name,
            ))
        });
        let row = |host: Option<String>, info: &protocol::SessionInfo| sidebar::SessionRow {
            current: host.is_none() && info.name == current,
            machine: self.machine_label(host.as_deref()),
            dots: if host.is_none() && info.name == current {
                self.own_dots()
            } else {
                info.dots()
            },
            // The address as it stands; the label and the indent come
            // once the whole list is in (`tree_order`).
            by: Some(info.by.clone()).filter(|by| !by.is_empty()),
            depth: 0,
            elsewhere: None,
            panes: if host.is_none() && info.name == current {
                self.own_leaves()
            } else {
                info_leaves(info)
            },
            host,
            name: info.name.clone(),
            problem: None,
            offline: false,
            dormant: info.dormant.is_some(),
            keeper: info.keeper,
            later: info.later.is_some(),
            questions: info.questions,
        };
        let mut rows: Vec<sidebar::SessionRow> = here.iter().map(|info| row(None, info)).collect();
        if let Some(origin) = self.origin.clone() {
            let mut infos = origin_infos(&origin);
            infos.sort_by_key(|info| !info.keeper);
            for info in infos {
                rows.push(row(Some(origin.host.clone()), &info));
            }
        }
        for (host, sessions) in self.known_hosts_shared().iter() {
            match sessions {
                // Nothing runs there: said so, not shown as a session.
                Ok(sessions) if !sessions.iter().any(protocol::SessionInfo::runs) => {
                    rows.push(sidebar::SessionRow {
                        host: Some(host.clone()),
                        machine: self.machine_label(Some(host)),
                        name: String::new(),
                        current: false,
                        dots: Vec::new(),
                        problem: Some("no session yet".into()),
                        offline: false,
                        dormant: false,
                        by: None,
                        depth: 0,
                        elsewhere: None,
                        keeper: false,
                        later: false,
                        questions: 0,
                        panes: Vec::new(),
                    });
                }
                Ok(sessions) => {
                    let mut sessions: Vec<&protocol::SessionInfo> = sessions.iter().collect();
                    sessions.sort_by_key(|info| !info.keeper);
                    rows.extend(
                        sessions
                            .into_iter()
                            .map(|info| row(Some(host.clone()), info)),
                    );
                }
                Err(e) => {
                    rows.push(sidebar::SessionRow {
                        host: Some(host.clone()),
                        machine: self.machine_label(Some(host)),
                        name: String::new(),
                        current: false,
                        dots: Vec::new(),
                        problem: Some(protocol::short_problem(e)),
                        offline: true,
                        dormant: false,
                        by: None,
                        depth: 0,
                        elsewhere: None,
                        keeper: false,
                        later: false,
                        questions: 0,
                        panes: Vec::new(),
                    });
                    // What ran there when it last answered, greyed out.
                    let seen = self
                        .places
                        .lock_ok()
                        .last_seen
                        .get(host)
                        .cloned()
                        .unwrap_or_default();
                    for name in seen {
                        rows.push(sidebar::SessionRow {
                            host: Some(host.clone()),
                            machine: self.machine_label(Some(host)),
                            name,
                            current: false,
                            dots: Vec::new(),
                            problem: None,
                            offline: true,
                            dormant: false,
                            by: None,
                            depth: 0,
                            elsewhere: None,
                            keeper: false,
                            later: false,
                            questions: 0,
                            panes: Vec::new(),
                        });
                    }
                }
            }
        }
        rows.retain(|row| !row.dormant);
        // Every session that was started for another, right under it;
        // the own session's mark comes from this server, not the poll.
        if let Some(mine) = rows
            .iter_mut()
            .find(|row| row.current && row.host.is_none())
        {
            mine.by.clone_from(&self.by);
        }
        let bosses = self.boss_map(rows.iter().filter_map(|row| row.by.as_deref()));
        let running = |by: &str| matches!(bosses.get(by), Some(Boss::Running(_)));
        let ordered = tree_order(
            rows,
            |row| (row.host.clone(), row.name.clone()),
            |row| {
                let by = row.by.as_deref()?;
                // An orchestrator whose pane is gone keeps no worker
                // under it: the session is on its own, and says so.
                running(by).then_some(())?;
                let place = self.by_place(by, row.host.as_deref())?;
                Some((place.host, place.name))
            },
            |row| row.keeper,
        );
        // A worker from another machine sits in its orchestrator's group
        // and names its own machine in the line.
        let roots = root_hosts(&ordered, |row| row.host.clone());
        ordered
            .into_iter()
            .zip(roots)
            .map(|((mut row, depth), root)| {
                row.depth = depth;
                if row.host != root {
                    row.elsewhere = Some(self.machine_word(row.host.as_deref()));
                    row.machine = self.machine_label(root.as_deref());
                }
                // Under its orchestrator the arrow says it; otherwise the
                // line underneath names it, and says when it is gone.
                row.by = match (depth, row.by.take()) {
                    (0, Some(by)) => {
                        let boss = bosses.get(&by).cloned().unwrap_or(Boss::Unknown);
                        Some(Self::by_label(&by, &boss))
                    }
                    _ => None,
                };
                row
            })
            .collect()
    }

    /// This machine's name as the user knows it: the name their client
    /// reached it by, else its hostname.
    pub(super) fn own_name(&self) -> String {
        self.origin
            .as_ref()
            .and_then(|o| o.via.clone())
            .unwrap_or_else(protocol::hostname)
    }

    /// The agents of the other sessions, here and elsewhere: grouped by
    /// session, those that need the user first.
    pub(super) fn other_agents(&self) -> Vec<(Place, protocol::AgentInfo)> {
        let local = Arc::clone(&self.places.lock_ok().local);
        let hosts = self.known_hosts_shared();
        self.other_agents_in(&local, &hosts)
            .into_iter()
            .map(|(place, agent)| (place, agent.clone()))
            .collect()
    }

    /// `other_agents` in `local` and `hosts`, borrowed: only a few fields
    /// of each are read.
    fn other_agents_in<'a>(
        &'a self,
        local: &'a [protocol::SessionInfo],
        hosts: &'a KnownHosts,
    ) -> Vec<(Place, &'a protocol::AgentInfo)> {
        let mut groups: Vec<(Option<String>, &protocol::SessionInfo)> =
            local.iter().map(|s| (None, s)).collect();
        // The machine the user sits at, as their client last told.
        if let Some(origin) = &self.origin {
            for session in &origin.infos {
                groups.push((Some(origin.host.clone()), session));
            }
        }
        for (host, sessions) in hosts.iter() {
            for session in sessions.iter().flatten() {
                groups.push((Some(host.clone()), session));
            }
        }
        // Agents shown here in a window of their own are this session's.
        let hosted: Vec<(String, String, PaneId)> = self
            .panes
            .values()
            .filter_map(|pane| hosted_target(&pane.foreground_argv()))
            .collect();
        let mut out = Vec::new();
        for (host, session) in groups {
            let mut agents: Vec<&protocol::AgentInfo> = session.agent_panes.iter().collect();
            agents.retain(|agent| {
                !host.as_ref().is_some_and(|host| {
                    hosted
                        .iter()
                        .any(|(h, s, p)| h == host && *s == session.name && *p == agent.pane)
                })
            });
            agents.sort_by_key(|a| a.agent_state().map_or(9, sidebar::urgency));
            for agent in agents {
                let place = Place {
                    host: host.clone(),
                    name: session.name.clone(),
                    ..Default::default()
                };
                out.push((place, agent));
            }
        }
        out
    }

    /// Switches to the agent in row `i` of the other sessions' agents and
    /// shows its pane.
    pub(super) fn go_to_other_agent(&mut self, i: usize) {
        let Some((place, agent)) = self.other_agents().into_iter().nth(i) else {
            return;
        };
        if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
            self.flash =
                Some("this terminal's imkr is too old for other machines, reattach".into());
            return;
        }
        // Clients from before only know sessions, not panes in them.
        if self.active_caps().is_some_and(|caps| caps.panes) {
            self.switch_session(format!("{}#{}", place.target(), agent.pane));
        } else {
            self.switch_session(place.target());
        }
    }

    /// Machine `host` (`None`: this one) as the user sees it: `⌂` for the
    /// one their client runs on, `⇄` for the others. `None` for this one
    /// when they sit at it and no other machine is known: nothing to tell
    /// apart then.
    pub(super) fn machine_label(&self, host: Option<&str>) -> Option<String> {
        let home = self.origin.as_ref().map(|o| o.host.as_str());
        match (host, home) {
            (None, None) if self.places.lock_ok().hosts.is_empty() => None,
            (None, None) => Some(format!("⌂ {}", protocol::machine_name())),
            (None, Some(_)) => Some(format!("⇄ {}", self.own_name())),
            (Some(h), Some(home)) if h == home => Some(format!("⌂ {h}")),
            (Some(h), _) => Some(format!("⇄ {h}")),
        }
    }

    /// Switches to the session in row `i` of the sidebar.
    /// The questions of the session in row `i` of the sessions, from a
    /// click on its `?N`: see `questions_of`.
    pub(super) fn questions_of_row(&mut self, i: usize) {
        if let Some(row) = self.session_rows().get(i) {
            let place = Place {
                host: row.host.clone(),
                name: row.name.clone(),
                ..Default::default()
            };
            self.questions_of(&place);
        }
    }

    /// Opens the questions of session `place` in a dialog here, its board
    /// being on this machine; one on another machine is gone to instead,
    /// where Ctrl+B K opens them.
    fn questions_of(&mut self, place: &Place) {
        if place.host.is_none() {
            self.open_questions(&place.name);
        } else {
            self.go_to(place);
        }
    }

    pub(super) fn go_to_row(&mut self, i: usize) {
        let rows = self.session_rows();
        if let Some(row) = rows.get(i) {
            let place = Place {
                host: row.host.clone(),
                name: row.name.clone(),
                ..Default::default()
            };
            self.go_to(&place);
        }
    }

    /// Switches to the session in row `i` of the sidebar and shows its
    /// pane `pane`; a client from before, which only knows sessions, just
    /// goes there.
    pub(super) fn go_to_row_pane(&mut self, i: usize, pane: PaneId) {
        let Some(row) = self.session_rows().into_iter().nth(i) else {
            return;
        };
        let place = Place {
            host: row.host,
            name: row.name,
            ..Default::default()
        };
        if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
            self.flash =
                Some("this terminal's imkr is too old for other machines, reattach".into());
            return;
        }
        if self.active_caps().is_some_and(|caps| caps.panes) {
            self.switch_session(format!("{}#{pane}", place.target()));
        } else {
            self.go_to(&place);
        }
    }

    /// The file tree for the sidebar, with changed files marked.
    fn file_rows(&self) -> Option<(String, Vec<crate::filetree::Entry>)> {
        if !self.config.sidebar.files || self.files.root.as_os_str().is_empty() {
            return None;
        }
        let changed: HashSet<PathBuf> = self
            .git
            .as_ref()
            .map_or_default(|g| g.changes.iter().map(|c| g.root.join(&c.path)).collect());
        let mut entries = self.files.entries.clone();
        for entry in &mut entries {
            entry.changed = !entry.dir && changed.contains(&entry.path);
        }
        let root = self.files.root.file_name().map_or_else(
            || tilde(&self.files.root),
            |n| n.to_string_lossy().into_owned(),
        );
        Some((root, entries))
    }

    /// Keeps the file tree on the focused pane's project: its repository,
    /// or else its directory.
    pub(super) fn refresh_files(&mut self) {
        if self.sidebar.is_none() || !self.config.sidebar.files {
            return;
        }
        let root = match (&self.git, self.focused_cwd()) {
            (Some(git), Some(cwd)) if cwd.starts_with(&git.root) => git.root.clone(),
            (_, Some(cwd)) => cwd,
            (_, None) => return,
        };
        self.files.refresh(&root);
    }

    /// Opens or closes a folder of the file tree, or opens a file in
    /// `$EDITOR`. True for a folder, where the sidebar keeps the keyboard.
    pub(super) fn open_file(&mut self, i: usize) -> bool {
        if self.files.toggle(i) {
            return true;
        }
        let Some(entry) = self.files.entries.get(i) else {
            return false;
        };
        let path = entry.path.to_string_lossy().into_owned();
        let dir = entry.path.parent().map(PathBuf::from);
        let name = format!("edit {}", entry.name);
        self.float_script(&name, "\"${EDITOR:-nvim}\" \"$1\"", &[&path], dir);
        false
    }

    /// Opens tab `tab` of the sidebar, at its top.
    pub(super) fn open_sidebar_tab(&mut self, tab: sidebar::Tab) {
        self.sidebar_tab = tab;
        self.sidebar_scroll = 0;
    }

    /// Keeps the row the sidebar's keyboard is on in view.
    pub(super) fn scroll_sidebar_to_selection(&mut self) {
        let (Mode::Sidebar(selected), Some(area)) = (self.mode, self.sidebar) else {
            return;
        };
        let height = area.height.saturating_sub(2);
        let data = self.sidebar_data();
        self.sidebar_scroll = sidebar::scroll_to_show(&data, height, selected, self.sidebar_scroll)
            .min(sidebar::max_scroll(&data, height));
    }

    /// Focuses the agent that has been waiting longest, in any workspace.
    /// Pressed again, it goes on to the next one.
    pub(super) fn jump_to_waiting(&mut self) {
        // Agents waiting for the user first, then those that finished
        // unseen, each oldest first.
        let mut waiting: Vec<(PaneId, Instant)> = self
            .agents
            .iter()
            .filter(|(id, (state, _))| {
                matches!(state, AgentState::Blocked | AgentState::Failed)
                    || self.shown_state(**id) == Some(AgentState::Done)
            })
            .map(|(&id, &(_, since))| (id, since))
            .collect();
        waiting.sort_by_key(|&(id, since)| {
            let urgency = self.shown_state(id).map_or(9, sidebar::urgency);
            (urgency, since, id)
        });
        let Some(&(target, _)) = waiting
            .iter()
            .find(|(id, _)| *id != self.ws.focus)
            .or(waiting.first())
        else {
            self.flash = Some("no agent is waiting or done".into());
            return;
        };
        self.reveal(target);
    }

    pub(super) fn sidebar_focused(&self) -> bool {
        matches!(self.mode, Mode::Sidebar(_))
    }

    /// Gives the sidebar the keyboard, with the row of the focused pane's
    /// agent, or else the active workspace, selected.
    pub(super) fn focus_sidebar(&mut self) {
        let targets = sidebar::targets(&self.sidebar_data());
        let selected = targets
            .iter()
            .position(|t| *t == sidebar::Target::Pane(self.ws.focus))
            .or_else(|| {
                targets
                    .iter()
                    .position(|t| *t == sidebar::Target::Workspace(self.workspace))
            })
            .unwrap_or(0);
        self.mode = Mode::Sidebar(selected);
    }

    /// The sidebar with the keyboard: j/k move, Enter goes there, r names
    /// the row's workspace or pane, x closes the row's pane, Ctrl/Alt ←→
    /// make it wider or narrower, a switches the session tree round
    /// between this one's family, its machine's sessions and all, m shows
    /// the next machine's, w goes to the next session waiting outside what
    /// it shows, Esc leaves. In
    /// the file tree Enter opens a folder or a file, h closes the folder, f
    /// jumps there. Behind tabs, `[` and `]` open the tab before and after.
    pub(super) fn sidebar_key(&mut self, key: KeyEvent, selected: usize) {
        if self.sidebar_resize_key(key) {
            return;
        }
        // With the sections behind tabs, `[` and `]` open the tab before
        // and after: first, as a tab may have no row to select.
        if let KeyCode::Char(c @ ('[' | ']')) = key.code {
            let data = self.sidebar_data();
            let tabs = sidebar::tabs(&data);
            if data.tab.is_some() && !tabs.is_empty() {
                let at = tabs
                    .iter()
                    .position(|t| *t == self.sidebar_tab)
                    .unwrap_or(0);
                let step = if c == ']' { 1 } else { tabs.len() - 1 };
                self.open_sidebar_tab(tabs[(at + step) % tabs.len()]);
                self.mode = Mode::Sidebar(0);
                return;
            }
        }
        // `a` shows all sessions or this one's family, `w` goes to the next
        // that waits outside them.
        match key.code {
            KeyCode::Char('a') => return self.change_view_here(Self::next_sessions_view),
            KeyCode::Char('m') => {
                let next = sidebar::next_machine(&self.sidebar_data());
                return self.change_view_here(|app| app.show_machine(next));
            }
            KeyCode::Char('w') => {
                self.mode = Mode::Normal;
                return self.go_to_next_waiting();
            }
            _ => {}
        }
        let targets = sidebar::targets(&self.sidebar_data());
        if targets.is_empty() {
            self.mode = Mode::Normal;
            return;
        }
        let selected = selected.min(targets.len() - 1);
        let target = targets[selected];
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'e') => self.mode = Mode::Normal,
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Sidebar((selected + 1) % targets.len());
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                self.mode = Mode::Sidebar((selected + targets.len() - 1) % targets.len());
            }
            KeyCode::Char('g') | KeyCode::Home => self.mode = Mode::Sidebar(0),
            KeyCode::Char('G') | KeyCode::End => self.mode = Mode::Sidebar(targets.len() - 1),
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                self.mode = Mode::Normal;
                match target {
                    sidebar::Target::Workspace(n) => self.switch_workspace(n),
                    sidebar::Target::Session(i) => self.go_to_row(i),
                    sidebar::Target::Popup(i) => self.toggle_popup_at(i),
                    sidebar::Target::SessionPane(i, pane)
                    | sidebar::Target::SessionWindow(i, pane) => self.go_to_row_pane(i, pane),
                    sidebar::Target::Pane(id) => self.reveal(id),
                    sidebar::Target::Change(i) => self.open_change(i, false),
                    sidebar::Target::Questions => self.open_questions(&protocol::session_name()),
                    sidebar::Target::SessionQuestions(i) => self.questions_of_row(i),
                    sidebar::Target::Tab(tab) => self.open_sidebar_tab(tab),
                    sidebar::Target::SessionsView => {
                        self.change_view_here(Self::next_sessions_view);
                    }
                    sidebar::Target::Machine(i) => self.show_machine_of_row(i),
                    sidebar::Target::NextWaiting => self.go_to_next_waiting(),
                    sidebar::Target::File(i) => {
                        if self.open_file(i) {
                            self.mode = Mode::Sidebar(selected);
                        }
                    }
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if let sidebar::Target::File(i) = target
                    && let Some(to) = self.files.collapse(i)
                {
                    let row = targets
                        .iter()
                        .position(|t| *t == sidebar::Target::File(to))
                        .unwrap_or(selected);
                    self.mode = Mode::Sidebar(row);
                }
            }
            KeyCode::Char('f') => {
                if let Some(row) = targets
                    .iter()
                    .position(|t| matches!(t, sidebar::Target::File(_)))
                {
                    self.mode = Mode::Sidebar(row);
                }
            }
            KeyCode::Char('o') => {
                if let sidebar::Target::Change(i) = target {
                    self.mode = Mode::Normal;
                    self.open_change(i, true);
                }
            }
            KeyCode::Char('r') => match target {
                sidebar::Target::Workspace(n) => self.start_prompt(RenameTarget::Workspace(n)),
                sidebar::Target::Pane(id) => self.start_prompt(RenameTarget::Pane(id)),
                sidebar::Target::Change(_)
                | sidebar::Target::File(_)
                | sidebar::Target::Session(_)
                | sidebar::Target::Popup(_)
                | sidebar::Target::SessionPane(..)
                | sidebar::Target::SessionWindow(..)
                | sidebar::Target::Questions
                | sidebar::Target::SessionQuestions(_)
                | sidebar::Target::SessionsView
                | sidebar::Target::Machine(_)
                | sidebar::Target::NextWaiting
                | sidebar::Target::Tab(_) => {}
            },
            KeyCode::Char('x') => match target {
                sidebar::Target::Pane(id) => self.mode = Mode::Confirm(Action::ClosePane(id)),
                sidebar::Target::Popup(i) => {
                    let name = self
                        .popup_entries()
                        .into_iter()
                        .nth(i)
                        .map(|(name, _)| name);
                    if let Some(popup) = name.and_then(|name| self.popups.get(&name)) {
                        self.mode = Mode::Confirm(Action::ClosePane(popup.pane));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::layout::PaneId;
    use crate::locks::Recover;
    use crate::protocol::{AgentInfo, SessionInfo};

    use super::super::{App, Places};

    /// Five machines with thirty sessions each, and thirty here, every
    /// agent with a screenful of `tail` the sidebar never shows.
    fn places(tail: usize) -> Places {
        let sessions = |host: &str| -> Vec<SessionInfo> {
            (0..30)
                .map(|s| {
                    let agent = |pane: PaneId| AgentInfo {
                        pane,
                        program: "claude".into(),
                        workspace: 1,
                        dir: format!("{host}-dir-{s}"),
                        state: "working".into(),
                        background: false,
                        since: 5,
                        meta: "opus 5.5 · 300k".into(),
                        tail: "x".repeat(tail),
                        title: format!("works on {s}"),
                        rect: None,
                        notes: 0,
                    };
                    SessionInfo {
                        name: format!("{host}-{s}"),
                        panes: 6,
                        windows: 2,
                        agent_panes: (0..3).map(agent).collect(),
                        all_panes: (0..6).map(agent).collect(),
                        by: if s % 3 == 0 {
                            String::new()
                        } else {
                            format!("{host}:{host}-0/0")
                        },
                        ..Default::default()
                    }
                })
                .collect()
        };
        Places {
            local: sessions("here").into(),
            hosts: (0..5)
                .map(|m| {
                    let host = format!("m{m}");
                    let list = sessions(&host);
                    (host, Ok(list))
                })
                .collect::<Vec<_>>()
                .into(),
            polled: true,
            ..Default::default()
        }
    }

    fn app(places: Places) -> (App, std::sync::mpsc::Receiver<super::super::AppEvent>) {
        let (app, rx) = App::for_test();
        *app.places.lock_ok() = places;
        (app, rx)
    }

    /// Measured on codingmachine: laravel-rust-starter, a keeper, was
    /// started by the keeper laravel-rust and hung under it. A keeper heads
    /// its own tree, in the sidebar and in the session list (Ctrl+B s),
    /// with its bees under it; who started it is still said beside it.
    #[test]
    fn a_keeper_started_by_a_keeper_heads_its_own_tree() {
        let info = |name: &str, by: &str, keeper: bool| SessionInfo {
            name: name.into(),
            panes: 1,
            windows: 1,
            all_panes: vec![AgentInfo {
                pane: 0,
                program: "claude".into(),
                workspace: 1,
                dir: name.into(),
                state: "idle".into(),
                background: false,
                since: 5,
                meta: String::new(),
                tail: String::new(),
                title: String::new(),
                rect: None,
                notes: 0,
            }],
            by: by.into(),
            keeper,
            ..Default::default()
        };
        let (app, _rx) = app(Places {
            local: vec![
                info("laravel-rust", "", true),
                info("laravel-rust-starter", "laravel-rust/0", true),
                info("starter-docs", "laravel-rust-starter/0", false),
                info("site", "laravel-rust/0", false),
            ]
            .into(),
            polled: true,
            ..Default::default()
        });
        let rows: Vec<(String, usize, Option<String>)> = app
            .session_rows()
            .into_iter()
            .filter(|row| row.name != crate::protocol::session_name())
            .map(|row| (row.name, row.depth, row.by))
            .collect();
        let row = |name: &str, depth: usize, by: Option<&str>| {
            (name.to_owned(), depth, by.map(str::to_owned))
        };
        assert_eq!(
            rows,
            vec![
                row("laravel-rust", 0, None),
                row("site", 1, None),
                row("laravel-rust-starter", 0, Some("by laravel-rust/0")),
                row("starter-docs", 1, None),
            ]
        );
        let (places, items) = app.session_items();
        let titles: Vec<String> = places
            .iter()
            .zip(&items)
            .filter(|(place, _)| {
                place.name.starts_with("laravel")
                    || place.name == "site"
                    || place.name == "starter-docs"
            })
            .map(|(_, item)| item.title.trim().to_owned())
            .collect();
        assert_eq!(
            titles,
            vec![
                "⚑ laravel-rust",
                "↳ site",
                "⚑ laravel-rust-starter",
                "↳ starter-docs",
            ],
        );
        let starter = places
            .iter()
            .position(|p| p.name == "laravel-rust-starter")
            .unwrap();
        assert!(
            items[starter].hint.contains("by laravel-rust/0"),
            "{}",
            items[starter].hint
        );
    }

    /// In view "here" this session, a keeper's bee, shows with its keeper
    /// and the keeper's other bees; a session of its own that waits is
    /// elsewhere, and the one `w` goes to.
    #[test]
    fn here_is_this_bees_keeper_and_its_bees() {
        use crate::config::SessionsView;
        use crate::sidebar;
        let info = |name: &str, by: &str, keeper: bool, state: &str| {
            let pane = AgentInfo {
                pane: 0,
                program: "claude".into(),
                workspace: 1,
                dir: name.into(),
                state: state.into(),
                background: false,
                since: 5,
                meta: String::new(),
                tail: String::new(),
                title: String::new(),
                rect: None,
                notes: 0,
            };
            SessionInfo {
                name: name.into(),
                panes: 1,
                windows: 1,
                all_panes: vec![pane.clone()],
                agent_panes: vec![pane],
                by: by.into(),
                keeper,
                ..Default::default()
            }
        };
        let (mut app, _rx) = app(Places {
            local: vec![
                info("hive", "", true, "idle"),
                info("sister", "hive/0", false, "blocked"),
                info("loner", "", false, "blocked"),
            ]
            .into(),
            polled: true,
            ..Default::default()
        });
        app.by = Some("hive/0".into());
        app.sidebar_view_set = Some(crate::persist::SidebarSessions {
            sessions: SessionsView::Here,
            config_sessions: SessionsView::All,
        });
        let data = app.sidebar_data();
        assert_eq!(data.view, SessionsView::Here);
        let family = sidebar::family(&data.sessions).unwrap();
        let mut names: Vec<&str> = data.sessions[family]
            .iter()
            .map(|row| row.name.as_str())
            .collect();
        names.sort_unstable();
        let own = crate::protocol::session_name();
        let mut want = vec!["hive", "sister", own.as_str()];
        want.sort_unstable();
        assert_eq!(names, want);
        let next = sidebar::next_waiting(&data).map(|i| data.sessions[i].name.clone());
        assert_eq!(next.as_deref(), Some("loner"), "sister waits, but shows");
        let elsewhere = sidebar::lines(&data, 36)
            .into_iter()
            .find(|(_, t)| *t == Some(sidebar::Target::NextWaiting))
            .map(|(line, _)| line.to_string());
        assert_eq!(elsewhere.as_deref(), Some("elsewhere ∴1"));
    }

    /// The tree draws a session's window on a line of its own with its
    /// pane under it, each a row to select, unless `[sidebar] compact`
    /// asks for the pane's line alone.
    #[test]
    fn the_session_tree_follows_sidebar_compact() {
        use crate::sidebar::{self, Target};
        let (mut app, _rx) = app(Places {
            local: vec![SessionInfo {
                name: "other".into(),
                panes: 1,
                windows: 1,
                all_panes: vec![AgentInfo {
                    pane: 4,
                    program: "claude".into(),
                    workspace: 2,
                    dir: "other".into(),
                    state: "idle".into(),
                    background: false,
                    since: 5,
                    meta: String::new(),
                    tail: String::new(),
                    title: String::new(),
                    rect: None,
                    notes: 0,
                }],
                ..Default::default()
            }]
            .into(),
            polled: true,
            ..Default::default()
        });
        let tree = |app: &App| sidebar::targets(&app.sidebar_data());
        let row = app
            .session_rows()
            .iter()
            .position(|row| row.name == "other")
            .unwrap();
        let window = Target::SessionWindow(row, 4);
        let pane = Target::SessionPane(row, 4);
        assert!(!app.config.sidebar.compact);
        let rows = tree(&app);
        let at = rows.iter().position(|t| *t == window);
        assert_eq!(at.map(|at| rows[at + 1]), Some(pane), "{rows:?}");
        app.config.sidebar.compact = true;
        let rows = tree(&app);
        assert!(!rows.contains(&window), "{rows:?}");
        assert!(rows.contains(&pane), "{rows:?}");
    }

    /// `m` in the sidebar shows this machine's sessions, then the next
    /// machine's, round; Enter on a machine's line shows that one's, and
    /// `a` goes on to all.
    #[test]
    fn m_and_a_machines_line_show_one_machine() {
        use crate::config::SessionsView;
        use crate::sidebar;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, _rx) = app(places(0));
        let key = |app: &mut App, c| {
            let selected = match app.mode {
                super::super::Mode::Sidebar(i) => i,
                _ => 0,
            };
            app.sidebar_key(
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
                selected,
            );
        };
        let shown = |app: &App| {
            let data = app.sidebar_data();
            sidebar::shown_machine(&data).map(str::to_owned)
        };
        let heading = |app: &App| {
            let data = app.sidebar_data();
            sidebar::lines(&data, 36)
                .into_iter()
                .find(|(_, t)| *t == Some(sidebar::Target::SessionsView))
                .map(|(line, _)| line.to_string())
                .unwrap()
        };
        app.mode = super::super::Mode::Sidebar(0);
        key(&mut app, 'm');
        assert_eq!(app.sessions_view(), SessionsView::Machine);
        let home = shown(&app).unwrap();
        assert!(home.starts_with('⌂'), "{home}");
        // This machine's name, cut when it is long like a Mac's: what
        // stands there depends on the machine the test runs on.
        let name = crate::protocol::machine_name();
        let head = heading(&app);
        let word = head
            .strip_prefix("Sessions")
            .and_then(|rest| rest.trim_start().strip_suffix(" ▾"))
            .unwrap_or_default();
        assert!(
            word == name
                || word
                    .strip_suffix('…')
                    .is_some_and(|cut| name.starts_with(cut)),
            "{head:?} for {name:?}"
        );
        key(&mut app, 'm');
        assert_eq!(shown(&app).as_deref(), Some("⇄ m0"));
        assert!(heading(&app).ends_with(" m0 ▾"), "{}", heading(&app));
        // Only m0's sessions are drawn.
        let data = app.sidebar_data();
        let drawn: Vec<String> = sidebar::lines(&data, 36)
            .into_iter()
            .filter_map(|(_, t)| match t {
                Some(sidebar::Target::Session(i)) => Some(data.sessions[i].name.clone()),
                _ => None,
            })
            .collect();
        assert!(
            !drawn.is_empty() && drawn.iter().all(|n| n.starts_with("m0-")),
            "{drawn:?}"
        );
        for _ in 0..5 {
            key(&mut app, 'm');
        }
        assert_eq!(shown(&app), Some(home.clone()), "round to this machine");
        // Enter on m3's line.
        let targets = sidebar::targets(&app.sidebar_data());
        app.sidebar_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), 0);
        assert_eq!(app.sessions_view(), SessionsView::All);
        let targets_all = sidebar::targets(&app.sidebar_data());
        let data = app.sidebar_data();
        let m3 = targets_all
            .iter()
            .position(|t| {
                matches!(t, sidebar::Target::Machine(i)
                    if data.sessions[*i].machine.as_deref() == Some("⇄ m3"))
            })
            .unwrap();
        assert_ne!(targets, targets_all);
        app.sidebar_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), m3);
        assert_eq!(app.sessions_view(), SessionsView::Machine);
        assert_eq!(shown(&app).as_deref(), Some("⇄ m3"));
        // `a` from there: all; then here starts afresh, and machine is
        // this one's again.
        app.next_sessions_view();
        assert_eq!(app.sessions_view(), SessionsView::All);
        app.next_sessions_view();
        app.next_sessions_view();
        assert_eq!(app.sessions_view(), SessionsView::Machine);
        assert_eq!(shown(&app), Some(home));
    }

    /// With the sidebar's sections behind tabs, `]` and `[` (the sidebar
    /// having the keyboard) open the next and the one before; each
    /// terminal keeps its own, and a new one starts on the one chosen
    /// last. One under the other, the keys do nothing.
    #[test]
    fn each_client_keeps_its_own_sidebar_tab() {
        use crate::protocol::ClientMsg;
        use crate::sidebar::Tab;
        use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let (mut app, _rx) = App::for_test();
        app.config.sidebar.layout = crate::config::SidebarLayout::Tabs;
        let mut ends = Vec::new();
        let mut join = |app: &mut App| {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            ends.push(theirs);
            let id = app.next_client_id;
            app.connect(ours).unwrap();
            app.attach(id, false).unwrap();
            id
        };
        let first = join(&mut app);
        let second = join(&mut app);
        let press = |app: &mut App, id, key: char| {
            app.mode = super::super::Mode::Sidebar(0);
            let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE);
            app.handle(super::super::AppEvent::ClientMsg(
                id,
                ClientMsg::Event(Event::Key(key)),
            ));
        };
        let tab_of = |app: &App, id| app.clients.iter().find(|c| c.id == id).unwrap().sidebar_tab;
        assert_eq!(app.sidebar_data().tab, Some(Tab::Windows));
        press(&mut app, first, ']');
        assert_eq!(
            (tab_of(&app, first), tab_of(&app, second)),
            (Tab::Sessions, Tab::Windows)
        );
        // The other terminal goes back from its own tab: round to the last.
        press(&mut app, second, '[');
        let last = *crate::sidebar::tabs(&app.sidebar_data()).last().unwrap();
        assert_eq!(
            (tab_of(&app, first), tab_of(&app, second)),
            (Tab::Sessions, last)
        );
        press(&mut app, first, ']');
        let after = crate::sidebar::tabs(&app.sidebar_data())
            .into_iter()
            .cycle()
            .skip_while(|t| *t != Tab::Sessions)
            .nth(1)
            .unwrap();
        assert_eq!(tab_of(&app, first), after);
        assert_eq!(tab_of(&app, second), last, "untouched by the other's keys");
        // A terminal attached now starts on the tab chosen last.
        let third = join(&mut app);
        assert_eq!(tab_of(&app, third), after);
        // One under the other: no tabs, and the keys change nothing.
        app.config.sidebar.layout = crate::config::SidebarLayout::Stacked;
        press(&mut app, third, ']');
        assert_eq!(tab_of(&app, third), after);
        assert_eq!(app.sidebar_data().tab, None);
    }

    /// The sidebar is built for every frame and every mouse move: what
    /// the sessions elsewhere carry and it does not show (an agent's
    /// screen tail) must not be copied for it. Before, the
    /// lists were copied again and again per frame: 6.5 MB allocated here,
    /// 11 MB more with the tails.
    #[test]
    fn building_the_sidebar_copies_nothing_it_does_not_show() {
        let (short, _rx) = app(places(0));
        let (long, _rx2) = app(places(500));
        let rows = |app: &App| {
            let data = app.sidebar_data();
            let panes: usize = data.sessions.iter().map(|s| s.panes.len()).sum();
            (data.sessions.len(), panes)
        };
        assert_eq!(rows(&short), rows(&long));
        assert_eq!(rows(&long).0, 5 * 30 + 31);
        let base = crate::counting::allocated(|| short.sidebar_data());
        let more = crate::counting::allocated(|| long.sidebar_data());
        let t = std::time::Instant::now();
        for _ in 0..10 {
            drop(long.sidebar_data());
        }
        eprintln!(
            "sidebar_data: {base} bytes without tails, {more} with, {:?} each",
            t.elapsed() / 10
        );
        assert!(
            more - base < 4096,
            "tails the sidebar does not show cost {} bytes per frame",
            more - base
        );
    }
}
