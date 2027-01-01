use std::thread;
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};

use crate::agent::AgentState;
use crate::bindings;
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::menu;
use crate::protocol::{self, Request};
use crate::sidebar;
use crate::theme;

use super::conversation::last_lines;
use super::{AgentAt, App, Boss, CrewRow, InboxAt, InboxId, Mode, Place, sat_u16, with_title};

/// The least columns a command to allow is shown in: its keys fit as well.
const CARD_WIDTH: usize = 32;

/// The lines of `text` as they fit `width` columns. One that does fit stays
/// as it is: on a screen its spaces have a meaning.
fn fitted(text: &str, width: usize) -> Vec<String> {
    let fit = |line: &str| {
        if crate::question::columns(line) <= width {
            vec![line.to_owned()]
        } else {
            crate::question::wrap(line, width, "")
        }
    };
    text.lines().flat_map(fit).collect()
}

/// A line of the orchestration view, colored by the agent's state.
fn crew_item(
    state: Option<AgentState>,
    label: String,
    hint: String,
    group: Option<String>,
) -> menu::MenuItem {
    let symbol = state.map_or("·", |s| s.symbol());
    menu::MenuItem {
        key: ' ',
        title: format!("{symbol} {label}"),
        hint,
        danger: state == Some(AgentState::Blocked),
        apart: false,
        color: state.and_then(|s| sidebar::state_style(s).fg),
        group,
        marks: Vec::new(),
    }
}

/// Whether a note is a message between two addresses, which is what the
/// orchestration view is about: not what became of one, and not one
/// a person sent from a plain terminal, which cannot be answered.
fn exchanged(note: &protocol::MailNote) -> bool {
    matches!(
        note.what,
        protocol::MailWhat::Message | protocol::MailWhat::Status
    ) && note.peer.contains(':')
}

impl App {
    /// The inbox: the agents everywhere that wait for the user, then those
    /// done, by machine like `agent_choices`, each with the bottom of its
    /// screen.
    pub(super) fn inbox_items(&self) -> (Vec<(InboxAt, String, InboxId)>, Vec<menu::MenuItem>) {
        // Contacts' messages first: nothing reaches its agent until accepted.
        let (mut targets, mut items): (Vec<_>, Vec<_>) = crate::contacts::waiting()
            .into_iter()
            .map(|m| {
                let age = std::time::Duration::from_secs(crate::remote::now().saturating_sub(m.at));
                let item = menu::MenuItem {
                    key: ' ',
                    title: format!("✉ {}", m.from),
                    hint: format!("to {} · {}", m.to, sidebar::age(age)),
                    danger: false,
                    apart: false,
                    color: Some(theme::current().accent),
                    group: Some("Messages from contacts".into()),
                    marks: Vec::new(),
                };
                (
                    (InboxAt::Message(m.id), m.text, InboxId::Message(m.id)),
                    item,
                )
            })
            .unzip();
        let (agents, agent_items) = self.inbox_agents();
        targets.extend(agents);
        items.extend(agent_items);
        (targets, items)
    }

    /// The inbox's agents: those waiting for the user, then those done.
    fn inbox_agents(&self) -> (Vec<(InboxAt, String, InboxId)>, Vec<menu::MenuItem>) {
        let others = self.other_agents();
        let mut entries: Vec<_> = self
            .agent_entries()
            .into_iter()
            .filter(|(state, ..)| {
                matches!(
                    state,
                    AgentState::Blocked | AgentState::Done | AgentState::Failed
                )
            })
            .collect();
        // Machines in the order of `agent_entries`, those waiting first in
        // each.
        let mut groups: Vec<Option<String>> = Vec::new();
        for (_, _, item) in &entries {
            if !groups.contains(&item.group) {
                groups.push(item.group.clone());
            }
        }
        entries.sort_by_key(|(state, _, item)| {
            (
                groups.iter().position(|g| *g == item.group),
                sidebar::urgency(*state),
            )
        });
        entries
            .into_iter()
            .map(|(_, at, mut item)| {
                let (tail, id) = match at {
                    AgentAt::Here(id) => (
                        self.panes
                            .get(&id)
                            .map_or_default(|pane| last_lines(pane, self.shown_state(id))),
                        InboxId::Agent(None, protocol::session_name(), id),
                    ),
                    AgentAt::Other(i) => match others.get(i) {
                        Some((place, agent)) => (
                            agent.tail.clone(),
                            InboxId::Agent(place.host.clone(), place.name.clone(), agent.pane),
                        ),
                        None => (String::new(), InboxId::Agent(None, String::new(), 0)),
                    },
                };
                item.key = ' ';
                ((InboxAt::Agent(at), tail, id), item)
            })
            .unzip()
    }

    /// Where the agent selected in the inbox is now, `None` once it left
    /// the list; the one at `fallback` before anything was selected.
    fn inbox_selected(
        &self,
        targets: &[(InboxAt, String, InboxId)],
        fallback: usize,
    ) -> Option<usize> {
        match &self.inbox_on {
            Some(on) => targets.iter().position(|(_, _, id)| id == on),
            None => (!targets.is_empty()).then(|| fallback.min(targets.len() - 1)),
        }
    }

    /// Up and down choose an agent, a digit chooses that option of its
    /// question, typed text and Enter answer it, Enter alone goes there.
    /// Answers are always the user's own: the inbox only carries them, and
    /// only to the agent whose question is shown.
    pub(super) fn inbox_key(&mut self, key: KeyEvent, fallback: usize) {
        self.flash = None;
        let (targets, items) = self.inbox_items();
        let count = targets.len().max(1);
        let selected = self.inbox_selected(&targets, fallback);
        let at = selected.map(|i| targets[i].0);
        let message = match at {
            Some(InboxAt::Message(id)) => Some(id),
            _ => None,
        };
        let agent_at = match at {
            Some(InboxAt::Agent(at)) => Some(at),
            _ => None,
        };
        let waiting = selected.is_some_and(|i| items[i].danger);
        let select = |app: &mut Self, i: usize| {
            app.inbox_answer.clear();
            app.inbox_on = targets.get(i).map(|(_, _, id)| id.clone());
            app.mode = Mode::Inbox(i);
        };
        let here = selected.unwrap_or(fallback.min(count - 1));
        match key.code {
            KeyCode::Esc if !self.inbox_answer.is_empty() => self.inbox_answer.clear(),
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::BackTab => select(self, (here + count - 1) % count),
            KeyCode::Down | KeyCode::Tab => select(self, (here + 1) % count),
            // A contact's message: only taken or thrown away, never answered
            // here, the agent it is for answers.
            KeyCode::Enter if let Some(id) = message => self.accept_message(id),
            KeyCode::Char('x') | KeyCode::Delete if let Some(id) = message => {
                self.flash = Some(match crate::contacts::decline(id) {
                    Ok(()) => "message thrown away".into(),
                    Err(e) => format!("{e:#}"),
                });
            }
            KeyCode::Char(_) | KeyCode::Backspace if message.is_some() => {}
            KeyCode::Backspace => {
                self.inbox_answer.pop();
            }
            // Gone from the list: say so, and show the one now in its place.
            KeyCode::Enter | KeyCode::Char('1'..='9') if at.is_none() && !targets.is_empty() => {
                select(self, here);
                self.flash = Some("that agent no longer waits, nothing sent".into());
            }
            KeyCode::Enter if self.inbox_answer.is_empty() => {
                self.mode = Mode::Normal;
                match agent_at {
                    Some(AgentAt::Here(id)) => self.reveal(id),
                    Some(AgentAt::Other(i)) => self.go_to_other_agent(i),
                    None => {}
                }
            }
            KeyCode::Enter => {
                let text = std::mem::take(&mut self.inbox_answer);
                if let Some(at) = agent_at {
                    self.answer(at, &text, true);
                }
            }
            KeyCode::Char(c @ '1'..='9') if waiting && self.inbox_answer.is_empty() => {
                if let Some(at) = agent_at {
                    self.answer(at, &c.to_string(), false);
                }
            }
            KeyCode::Char('y' | 'n')
                if key.modifiers == KeyModifiers::CONTROL && !self.inbox_answer.is_empty() =>
            {
                self.flash = Some("an answer is typed here: Esc drops it, nothing sent".into());
            }
            KeyCode::Char(c @ ('y' | 'n')) if key.modifiers == KeyModifiers::CONTROL => {
                let pane = match agent_at {
                    Some(AgentAt::Here(id)) => Some(id),
                    _ => None,
                };
                self.flash = Some(self.answer_shown(pane, c == 'y'));
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.inbox_answer.push(c);
            }
            _ => {}
        }
    }

    /// The orchestration view's rows: each pane here that messaged agents
    /// or got messages from them, then those agents, wherever they run,
    /// newest exchange first. The orchestrators (panes that sent) lead.
    fn crew_rows(&self) -> Vec<CrewRow> {
        let others = self.other_agents();
        // The worker sessions, by the pane here they work for.
        let commissioned = self.commissioned();
        let mut mine: Vec<(PaneId, usize)> = Vec::new();
        let mut elsewhere: Vec<usize> = Vec::new();
        for (i, (by, ..)) in commissioned.iter().enumerate() {
            match self.pane_of_address(by) {
                Some(id) => mine.push((id, i)),
                None => elsewhere.push(i),
            }
        }
        // The bees this session keeps (`imkr spawn`): their task and briefing.
        let bees = crate::keeper::dir(&protocol::session_name())
            .map_or_default(|dir| crate::keeper::bees(&dir));
        let mut panes: Vec<(bool, u64, PaneId)> = Vec::new();
        for note in self.mail_log.iter().rev().filter(|n| exchanged(n)) {
            if !self.panes.contains_key(&note.pane) {
                continue;
            }
            match panes.iter_mut().find(|(_, _, p)| *p == note.pane) {
                Some(entry) => entry.0 |= note.sent,
                None => panes.push((note.sent, note.at, note.pane)),
            }
        }
        // A pane that started sessions orchestrates, whether or not it has
        // sent a message yet.
        for (id, _) in &mine {
            match panes.iter_mut().find(|(_, _, p)| p == id) {
                Some(entry) => entry.0 = true,
                None => panes.push((true, 0, *id)),
            }
        }
        panes.sort_by_key(|(sent, at, _)| (!*sent, std::cmp::Reverse(*at)));
        let now = crate::persist::now();
        let ago = |at: u64| sidebar::age(Duration::from_secs(now.saturating_sub(at)));
        let mut rows = Vec::new();
        for (sent, _, id) in panes {
            let (state, label, tail) = self.crew_here(id);
            let notes: Vec<&protocol::MailNote> = self
                .mail_log
                .iter()
                .filter(|n| n.pane == id && exchanged(n))
                .collect();
            let mut peers: Vec<&str> = Vec::new();
            for note in notes.iter().rev() {
                if !peers.contains(&note.peer.as_str()) {
                    peers.push(&note.peer);
                }
            }
            let sessions: Vec<usize> = mine
                .iter()
                .filter(|(pane, _)| *pane == id)
                .map(|(_, i)| *i)
                .collect();
            let mut told = notes
                .iter()
                .filter(|n| n.sent)
                .map(|n| n.peer.clone())
                .collect::<std::collections::BTreeSet<_>>();
            for i in &sessions {
                told.insert(commissioned[*i].1.name.clone());
            }
            let workers = told.len();
            let group = Some(if sent {
                format!("{label} · orchestrates {workers}")
            } else {
                format!("{label} · works for others")
            });
            rows.push(CrewRow {
                at: Some(AgentAt::Here(id)),
                preview: tail,
                item: crew_item(state, label, String::from("itself"), group.clone()),
            });
            for peer in peers {
                let (at, state, label, tail) = self.crew_peer(peer, &others);
                let last = |sent: bool| {
                    notes
                        .iter()
                        .rev()
                        .find(|n| n.peer == peer && n.sent == sent)
                };
                let mut hint = Vec::new();
                let mut talk = Vec::new();
                for (arrow, note) in [("↑", last(true)), ("↓", last(false))] {
                    if let Some(note) = note {
                        let short: String = note.text.chars().take(40).collect();
                        hint.push(format!("{arrow} {} {short}", ago(note.at)));
                    }
                }
                let with_peer: Vec<_> = notes.iter().filter(|n| n.peer == peer).collect();
                for note in &with_peer[with_peer.len().saturating_sub(4)..] {
                    let arrow = if note.sent { "↑ sent" } else { "↓ got" };
                    talk.push(format!("{arrow} {}: {}", ago(note.at), note.text));
                }
                let mut preview = if tail.is_empty() {
                    talk.join("\n")
                } else {
                    format!("{tail}\n\n{}", talk.join("\n"))
                };
                if let Some(bee) = crate::keeper::bee_at(&bees, peer) {
                    let task = bee.task.map_or_default(|t| format!("task #{t} · "));
                    preview = format!("{task}briefing {}\n\n{preview}", bee.brief);
                    if let Some(t) = bee.task {
                        hint.insert(0, format!("#{t}"));
                    }
                }
                rows.push(CrewRow {
                    at,
                    preview,
                    item: crew_item(state, format!("  {label}"), hint.join("  "), group.clone()),
                });
            }
            // The sessions this pane had started, under it.
            for i in sessions {
                let (_, place, info) = &commissioned[i];
                let mut row = self.crew_session(place, info, &others);
                row.item.group.clone_from(&group);
                rows.push(row);
            }
        }
        // Sessions whose orchestrator is not a pane here: a group of its
        // own, headed by whoever it works for, wherever that is.
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for i in elsewhere {
            let by = commissioned[i].0.clone();
            match groups
                .iter_mut()
                .find(|(other, _)| crate::cli::same_address(other, &by))
            {
                Some((_, found)) => found.push(i),
                None => groups.push((by, vec![i])),
            }
        }
        for (by, found) in groups {
            let (at, state, label, tail) = self.crew_peer(&by, &others);
            let gone = self.boss(&by) == Boss::Gone;
            let label = if gone {
                format!("{label} — gone")
            } else {
                label
            };
            let group = Some(format!("{label} · orchestrates {}", found.len()));
            rows.push(CrewRow {
                at,
                preview: tail,
                item: crew_item(state, label, String::from("itself"), group.clone()),
            });
            for i in found {
                let (_, place, info) = &commissioned[i];
                let mut row = self.crew_session(place, info, &others);
                row.item.group.clone_from(&group);
                rows.push(row);
            }
        }
        rows
    }

    /// The pane of this session an address names, by number, name or
    /// program — `None` when it names another session or is not here.
    fn pane_of_address(&self, address: &str) -> Option<PaneId> {
        let (machine, session, who) = crate::cli::parse_address(address).ok()?;
        if machine.is_some() || session.is_some_and(|s| s != protocol::session_name()) {
            return None;
        }
        let wanted = who.to_lowercase();
        who.parse::<PaneId>()
            .ok()
            .filter(|id| self.panes.contains_key(id))
            .or_else(|| {
                self.panes.iter().find_map(|(&id, pane)| {
                    let name = pane.name.clone().or_else(|| pane.program())?;
                    (name.to_lowercase() == wanted).then_some(id)
                })
            })
    }

    /// Every session, here and elsewhere, that was started for a pane
    /// (`imkr new --by`): the address it works for and where it is.
    /// This session with its own mark among them.
    fn commissioned(&self) -> Vec<(String, Place, protocol::SessionInfo)> {
        let places = self.places.lock_ok().clone();
        let mut out: Vec<(String, Place, protocol::SessionInfo)> = Vec::new();
        let mut take = |host: Option<String>, info: &protocol::SessionInfo| {
            if info.by.is_empty() || info.dormant.is_some() {
                return;
            }
            out.push((
                info.by.clone(),
                Place {
                    host,
                    name: info.name.clone(),
                    ..Default::default()
                },
                info.clone(),
            ));
        };
        for info in places.local.iter() {
            take(None, info);
        }
        if let Some(origin) = &self.origin {
            for info in &origin.infos {
                take(Some(origin.host.clone()), info);
            }
        }
        for (host, sessions) in &self.known_hosts() {
            for info in sessions.iter().flatten() {
                take(Some(host.clone()), info);
            }
        }
        // This session's own mark comes from this server; the poll leaves
        // its own session out.
        if let Some(by) = &self.by {
            let mut own = protocol::SessionInfo {
                name: protocol::session_name(),
                panes: self.panes.len(),
                windows: 1 + self.hidden.len(),
                by: by.clone(),
                ..Default::default()
            };
            for id in self.panes.keys() {
                if let Some(state) = self.shown_state(*id) {
                    *own.agents.entry(state.name().to_owned()).or_default() += 1;
                }
            }
            out.push((
                by.clone(),
                Place {
                    host: None,
                    name: own.name.clone(),
                    ..Default::default()
                },
                own,
            ));
        }
        out
    }

    /// One worker session in the orchestration view: where it is, what
    /// its agents do, and the agent to jump to.
    fn crew_session(
        &self,
        place: &Place,
        info: &protocol::SessionInfo,
        others: &[(Place, protocol::AgentInfo)],
    ) -> CrewRow {
        let machine = self
            .machine_label(place.host.as_deref())
            .or_else(|| place.host.clone())
            .unwrap_or_else(protocol::machine_name);
        let own = place.host.is_none() && place.name == protocol::session_name();
        let mut hint = info
            .counts()
            .into_iter()
            .map(|(state, n)| format!("{}{n}", state.symbol()))
            .collect::<Vec<_>>()
            .join(" ");
        if own {
            hint = format!("this session  {hint}");
        }
        if let Some(quiet) = info.quiet_for().filter(|&q| q >= 60) {
            let ago = sidebar::age(Duration::from_secs(quiet));
            hint = format!("{hint}  {ago} ago");
        }
        // Enter goes to the agent that needs the user first.
        let at = others
            .iter()
            .enumerate()
            .filter(|(_, (there, _))| there == place)
            .min_by_key(|(_, (_, agent))| agent.agent_state().map_or(9, sidebar::urgency))
            .map(|(i, _)| AgentAt::Other(i));
        CrewRow {
            at,
            preview: String::new(),
            item: crew_item(
                info.urgent().map(|(state, _)| state),
                format!("  ↳ {machine} › {}", place.name),
                hint.trim().to_owned(),
                None,
            ),
        }
    }

    /// A pane here as the orchestration view shows it: state, where it is
    /// and what is at the bottom of its screen.
    fn crew_here(&self, id: PaneId) -> (Option<AgentState>, String, String) {
        let Some(pane) = self.panes.get(&id) else {
            return (None, format!("pane {id}"), String::new());
        };
        let program = pane
            .name
            .clone()
            .or_else(|| pane.program())
            .unwrap_or_default();
        let window = self.workspace_of(id).map_or_default(|n| n.to_string());
        let label = with_title(
            format!(
                "{} › {} › {window} {program}",
                self.machine_label(None)
                    .unwrap_or_else(protocol::machine_name),
                protocol::session_name()
            ),
            &pane.title(),
        );
        let state = self.shown_state(id);
        (state, label, last_lines(pane, state))
    }

    /// The agent `address` (as `imkr msg` takes it) means: a pane here, an
    /// agent of `others`, or none known, with its state, label and screen.
    fn crew_peer(
        &self,
        address: &str,
        others: &[(Place, protocol::AgentInfo)],
    ) -> (Option<AgentAt>, Option<AgentState>, String, String) {
        let unknown = (
            None,
            None,
            address.to_owned(),
            "not seen from here".to_owned(),
        );
        let Ok((machine, session, who)) = crate::cli::parse_address(address) else {
            return unknown;
        };
        let here = protocol::session_name();
        if machine.is_none() && session.as_deref().is_none_or(|s| s == here) {
            let wanted = who.to_lowercase();
            let id = who
                .parse::<PaneId>()
                .ok()
                .filter(|id| self.panes.contains_key(id))
                .or_else(|| {
                    self.panes.iter().find_map(|(&id, pane)| {
                        let name = pane.name.clone().or_else(|| pane.program())?;
                        (name.to_lowercase() == wanted).then_some(id)
                    })
                });
            let Some(id) = id else { return unknown };
            let (state, label, tail) = self.crew_here(id);
            return (Some(AgentAt::Here(id)), state, label, tail);
        }
        let session = session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned());
        let found = others.iter().enumerate().find(|(_, (place, agent))| {
            place.name == session
                && place.host == machine
                && (agent.pane.to_string() == who || agent.program.eq_ignore_ascii_case(&who))
        });
        let Some((i, (place, agent))) = found else {
            return unknown;
        };
        let label = with_title(
            format!(
                "{} › {} › {} {}",
                self.machine_label(place.host.as_deref())
                    .or_else(|| place.host.clone())
                    .unwrap_or_else(protocol::machine_name),
                place.name,
                agent.workspace,
                agent.program
            ),
            &agent.title,
        );
        (
            Some(AgentAt::Other(i)),
            agent.agent_state(),
            label,
            agent.tail.clone(),
        )
    }

    /// Up and down choose, Enter goes to the agent, Esc closes.
    pub(super) fn crew_key(&mut self, key: KeyEvent, selected: usize) {
        let rows = self.crew_rows();
        let count = rows.len().max(1);
        let here = selected.min(count - 1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => {
                self.mode = Mode::Crew((here + count - 1) % count);
            }
            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => {
                self.mode = Mode::Crew((here + 1) % count);
            }
            KeyCode::Enter => match rows.get(here).and_then(|row| row.at) {
                Some(AgentAt::Here(id)) => {
                    self.mode = Mode::Normal;
                    self.reveal(id);
                }
                Some(AgentAt::Other(i)) => {
                    self.mode = Mode::Normal;
                    self.go_to_other_agent(i);
                }
                None => self.flash = Some("that agent is not seen from here".into()),
            },
            _ => {}
        }
    }

    /// Accepts a contact's message: typed into its pane in the background,
    /// as the session it is for may be this one.
    fn accept_message(&mut self, id: u64) {
        self.flash = Some("accepted, typing it in".into());
        let socket = self.socket.clone();
        thread::spawn(move || {
            let text = match crate::contacts::accept(id) {
                Ok(done) => format!("message {done}"),
                Err(e) => format!("message kept, not delivered: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Types `text` into the agent at `at`, then Enter if `enter`: here
    /// directly, in another session through its socket, on another machine
    /// through ssh. Waits for neither, failures show in the control bar.
    pub(super) fn answer(&mut self, at: AgentAt, text: &str, enter: bool) {
        let (place, pane) = match at {
            AgentAt::Here(id) => {
                if let Err(e) = self.type_into(id, text, enter) {
                    self.flash = Some(format!("could not answer: {e}"));
                }
                return;
            }
            AgentAt::Other(i) => match self.other_agents().into_iter().nth(i) {
                Some((place, agent)) => (place, agent.pane),
                None => return,
            },
        };
        self.flash = Some(format!("answered {}", place.name));
        let text = text.to_owned();
        let socket = self.socket.clone();
        thread::spawn(move || {
            let result = match &place.host {
                None => protocol::session_socket(&place.name).and_then(|path| {
                    crate::client::request_at(
                        &path,
                        Request::Send {
                            pane,
                            text,
                            enter,
                            guard: false,
                            clear: false,
                            // The user answers: theirs to give.
                            no_rights: false,
                            no_dialog: false,
                            from: Some(format!("the user at {}", protocol::machine_name())),
                        },
                    )
                }),
                Some(host) => {
                    let pane = pane.to_string();
                    // `--append` as above, for an answer the user wrote in
                    // the inbox.
                    let from = format!("the user at {}", protocol::machine_name());
                    let mut args = vec![
                        "-s",
                        &place.name,
                        "send",
                        "--stdin",
                        "--append",
                        "--for-the-user",
                        "--from",
                        &from,
                        "--pane",
                        &pane,
                    ];
                    if !enter {
                        args.push("--no-enter");
                    }
                    crate::client::remote_output(host, &args, &text)
                        .map(|_| serde_json::Value::Null)
                }
            };
            if let Err(e) = result {
                let text = format!("could not answer {}: {e:#}", place.name);
                let _ = crate::client::request_at(&socket, Request::Flash { text });
            }
        });
    }

    /// Draws a list, narrowed to what matches the search if there is one,
    /// with `/` among its keys.
    /// The inbox: the list above, the selected agent's question below
    /// with the answer typed so far.
    pub(super) fn draw_inbox(&self, frame: &mut Frame, body: Rect, selected: usize) {
        let (targets, mut items) = self.inbox_items();
        if items.is_empty() {
            items.push(menu::MenuItem {
                key: ' ',
                title: "nothing waits for you".into(),
                hint: "no agent asks or is done, here or elsewhere".into(),
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            });
        }
        let on = self.inbox_selected(&targets, selected);
        let here = on.and_then(|i| match targets[i].0 {
            InboxAt::Agent(AgentAt::Here(id)) => Some(id),
            _ => None,
        });
        // Once the agent selected left the list, the one in its place, but
        // `inbox_key` sends nothing until it is chosen.
        let selected = on.unwrap_or(selected).min(items.len() - 1);
        let tail = targets
            .get(selected)
            .map_or_default(|(_, tail, _)| tail.as_str());
        let width = body.width.saturating_sub(4).min(110);
        let room = usize::from(width.saturating_sub(4));
        let mut tail = fitted(tail, room);
        // A command that can be allowed here stands here whole, then what
        // else its dialog says in the terminal.
        let leave = here
            .and_then(|id| Some((self.leave_asked(id)?, self.beside(id)?)))
            .filter(|_| room >= CARD_WIDTH);
        let card = leave.as_ref().map_or(0, |(asked, beside)| {
            let mut rows = crate::conversation::card(&asked.asks, asked.timeout, room);
            let card = rows.len();
            rows.extend(fitted(&beside.join("\n"), room));
            tail = rows;
            card
        });
        let lines = sat_u16(tail.len());
        let ask = if targets.is_empty() { 0 } else { lines + 3 };
        // A question is read whole before it is answered.
        let asked = items[selected].danger;
        let most = if asked {
            body.height * 2 / 3
        } else {
            body.height / 2
        };
        let ask = ask.min(most);
        let list = Rect {
            height: body.height - ask,
            ..body
        };
        let body = Rect {
            height: body.height.saturating_sub(1),
            ..body
        };
        menu::draw_choices(
            frame,
            list,
            " ⬢ Inbox ",
            &items,
            selected,
            bindings::INBOX_KEYS,
        );
        if ask == 0 {
            self.show_leave(None);
            return;
        }
        // What is asked stands at the top, what it is answered with at the
        // end; so the middle goes, and that it does is said. Of a command
        // to allow nothing may go, nor of what its dialog says, which may be
        // a warning: then it cannot be allowed here.
        let rows = usize::from(ask.saturating_sub(2));
        let cut = tail.len() + 1 > rows;
        let kept = rows.saturating_sub(2);
        let first = kept.div_ceil(2).max(card.min(kept));
        // Beside a typed answer the keys are not offered.
        let offered = self.inbox_keys && self.inbox_answer.is_empty();
        let leave = leave.filter(|_| offered && !cut);
        let keys = leave.is_some();
        self.show_leave(leave);
        let t = theme::current();
        let area = Rect {
            x: body.x + (body.width - width) / 2,
            y: body.y + body.height - ask,
            width,
            height: ask,
        };
        let title = items[selected].title.clone();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(if items[selected].danger {
                t.danger
            } else {
                t.accent
            }))
            .title(format!(" {title} "))
            .padding(Padding::horizontal(1));
        let mut text: Vec<Line> = tail.into_iter().map(Line::from).collect();
        let message = matches!(targets.get(selected), Some((InboxAt::Message(_), ..)));
        let answer = if message {
            Span::styled(
                "Enter accept: typed in like your own message · x decline",
                Style::new().fg(t.subtle),
            )
        } else if self.inbox_answer.is_empty() {
            Span::styled(
                if keys {
                    "Ctrl+Y allow once · Ctrl+N deny · Enter go there"
                } else if card > 0 && !self.inbox_keys {
                    "not from this terminal: Enter goes there, answer it there"
                } else if card > 0 {
                    "too long for here: Enter goes there, answer it there"
                } else if here.is_some_and(|id| self.answer_sent(id)) {
                    "your answer is sent, the agent has not said that it took it"
                } else if items[selected].danger {
                    "type the answer, or a digit for that option"
                } else {
                    "type the next prompt"
                },
                Style::new().fg(t.subtle),
            )
        } else {
            Span::raw(self.inbox_answer.clone())
        };
        text.push(Line::from(vec![
            Span::styled("› ", Style::new().fg(t.accent)),
            answer,
        ]));
        if cut && rows > 2 {
            let left = text.len() - rows + 1;
            let more = Line::styled(format!("… {left} more rows …"), Style::new().fg(t.subtle));
            text.splice(first..first + left, [more]);
        }
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new(text).block(block), area);
    }

    pub(super) fn draw_crew(&self, frame: &mut Frame, body: Rect, selected: usize) {
        let rows = self.crew_rows();
        let mut items: Vec<menu::MenuItem> = rows.iter().map(|row| row.item.clone()).collect();
        if items.is_empty() {
            items.push(menu::MenuItem {
                key: ' ',
                title: "no agent has messaged another yet".into(),
                hint: "imkr msg ADDRESS TEXT from an agent starts it".into(),
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            });
        }
        let selected = selected.min(items.len() - 1);
        let preview = rows
            .get(selected)
            .map_or_default(|row| row.preview.as_str());
        let lines = sat_u16(preview.lines().count());
        let shown = if preview.is_empty() {
            0
        } else {
            (lines + 2).min(body.height / 2)
        };
        let list = Rect {
            height: body.height - shown,
            ..body
        };
        menu::draw_choices(
            frame,
            list,
            " ⬢ Orchestration ",
            &items,
            selected,
            bindings::CREW_KEYS,
        );
        if shown == 0 {
            return;
        }
        let t = theme::current();
        let body = Rect {
            height: body.height.saturating_sub(1),
            ..body
        };
        let width = body.width.saturating_sub(4).min(120);
        let area = Rect {
            x: body.x + (body.width - width) / 2,
            y: body.y + body.height - shown,
            width,
            height: shown,
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(if items[selected].danger {
                t.danger
            } else {
                t.accent
            }))
            .title(format!(" {} ", items[selected].title.trim()))
            .padding(Padding::horizontal(1));
        let text: Vec<Line> = preview
            .lines()
            .map(|line| Line::from(line.to_owned()))
            .collect();
        let skip = sat_u16(text.len()).saturating_sub(shown.saturating_sub(2));
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new(text).block(block).scroll((skip, 0)), area);
    }
}

#[cfg(test)]
mod tests {
    use super::exchanged;

    /// The orchestration view is about messages between addresses: not
    /// about what became of one, and not about what a person sent from a
    /// plain terminal, which cannot be answered.
    #[test]
    fn the_orchestration_view_only_counts_exchanges() {
        use crate::protocol::{MailNote, MailWhat};
        let note = |peer: &str, what: MailWhat| MailNote {
            at: 1,
            seq: 1,
            pane: 0,
            peer: peer.to_owned(),
            sent: false,
            text: "hi".into(),
            what,
            about: None,
            why: None,
            turns: None,
        };
        assert!(exchanged(&note("laptop:imker/0", MailWhat::Message)));
        assert!(!exchanged(&note("alice", MailWhat::Message)));
        assert!(!exchanged(&note("", MailWhat::Message)));
        assert!(!exchanged(&note("laptop:imker/0", MailWhat::Held)));
        assert!(!exchanged(&note("laptop:imker/0", MailWhat::Typed)));
        assert!(!exchanged(&note("laptop:imker/0", MailWhat::Taken)));
    }
}
