use std::collections::{HashMap, HashSet};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use anyhow::Result;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent};
use ratatui::layout::Rect;

use crate::agent::AgentState;
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::menu;
use crate::pane::Pane;
use crate::protocol::{self, Caps, ClientMsg, Request, ServerMsg};
use crate::sidebar;
use crate::upgrade;

use super::image_feed::ImageFeed;
use super::inflow::{Counted, Inflow};
use super::outbox::Outbox;
use super::pace::Pace;
use super::{
    App, AppEvent, Client, ClientId, Connection, HookPanes, Mode, list_key_char, unix_now,
};

/// Reads a moved window and the descriptors of its ptys that follow it on
/// `stream`.
fn receive_window(
    stream: &UnixStream,
    json: &[u8],
) -> std::result::Result<(upgrade::MovedWindow, Vec<OwnedFd>), String> {
    let window: upgrade::MovedWindow =
        serde_json::from_slice(json).map_err(|e| format!("broken window: {e}"))?;
    let fds = crate::fdpass::recv(stream, window.panes.len())
        .map_err(|e| format!("the panes' terminals did not arrive: {e}"))?;
    Ok((window, fds))
}

/// `SSH_CLIENT` of the process at the other end of `stream`, a client.
fn ssh_client_of(stream: &UnixStream) -> Option<String> {
    let environ = crate::platform::environ(crate::platform::peer_pid(stream)?)?;
    crate::platform::parts(&environ).find_map(|part| {
        let value = part.strip_prefix(b"SSH_CLIENT=")?;
        Some(String::from_utf8_lossy(value).into_owned())
    })
}

impl App {
    /// Where each attached terminal is, for the Wabe: sorted, each once.
    pub(super) fn client_hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self
            .clients
            .iter()
            .map(|c| {
                crate::wabe::client_host(
                    c.caps.origin.as_ref().map(|o| o.host.as_str()),
                    c.ssh_client.as_deref(),
                )
            })
            .collect();
        hosts.sort_unstable();
        hosts.dedup();
        hosts
    }

    pub(super) fn handle(&mut self, event: AppEvent) {
        if let AppEvent::ClientMsg(id, _) | AppEvent::MoveIn(id, _) = &event
            && let Some(inflow) = self.inflows.get(id)
        {
            inflow.taken();
        }
        let result = match event {
            AppEvent::PtyOutput => {
                self.type_when_ready();
                Ok(())
            }
            AppEvent::PtyExited(id) => {
                self.close(id);
                // At once: the last pane gone ends the server before the
                // next look at the agents.
                self.report_to_wabe();
                Ok(())
            }
            AppEvent::Clipboard(sequence) => {
                self.send_active(&sequence);
                self.flash = Some("copied to the clipboard".into());
                Ok(())
            }
            AppEvent::ClientConnected(stream) => self.connect(stream),
            AppEvent::ClientMsg(_, ClientMsg::KillServer) => {
                self.quit = true;
                Ok(())
            }
            AppEvent::ClientMsg(id, ClientMsg::Attach { alone }) => self.attach(id, alone),
            AppEvent::ClientMsg(id, ClientMsg::Caps(caps)) => {
                if let Some(text) = caps.banner.clone() {
                    self.banner = Some((text, caps.banner_at, Instant::now()));
                }
                self.replace_earlier(id, caps.client.as_deref());
                if let Some(client) = self.client_mut(id) {
                    // Images the client does not know yet go out again.
                    if caps.graphics && !client.caps.graphics {
                        client.images.restart();
                    }
                    client.caps = caps;
                }
                Ok(())
            }
            AppEvent::ClientMsg(id, ClientMsg::Request(Request::Tap { pane, watch, size })) => {
                self.tap(id, pane, watch, size)
            }
            AppEvent::ClientMsg(id, ClientMsg::Request(Request::Conversation { pane, query })) => {
                self.converse(id, pane, query)
            }
            AppEvent::ClientMsg(id, ClientMsg::Marked(mark)) => {
                if let Some(client) = self.client_mut(id) {
                    client.pace.confirmed(mark, Instant::now());
                    client.note_leave_there();
                    if client.send_images().is_err() {
                        client.cut_off();
                    }
                }
                Ok(())
            }
            AppEvent::ClientMsg(
                id,
                ClientMsg::Request(Request::AskLeave {
                    pane,
                    agent,
                    asks,
                    timeout,
                    subagent,
                }),
            ) => {
                self.ask_leave(id, pane, agent.as_deref(), asks, timeout, subagent);
                Ok(())
            }
            AppEvent::ClientMsg(id, ClientMsg::Input(bytes)) => {
                if let Some(pane) = self.taps.get(&id).and_then(|p| self.panes.get_mut(p)) {
                    pane.note_input();
                    pane.note_typed(&bytes);
                    pane.write(&bytes).map_err(anyhow::Error::from)
                } else {
                    Ok(())
                }
            }
            AppEvent::ClientMsg(id, ClientMsg::Event(Event::Resize(cols, rows)))
                if self.taps.contains_key(&id) =>
            {
                let watching = self.watchers.contains(&id);
                match self.taps.get(&id).and_then(|p| self.panes.get_mut(p)) {
                    Some(pane) if !watching => pane.resize(rows, cols),
                    _ => Ok(()),
                }
            }
            AppEvent::ClientMsg(id, ClientMsg::Request(Request::Upgrade { exe })) => {
                let reply = self.ask_upgrade(id, exe);
                self.reply(id, reply)
            }
            AppEvent::ClientMsg(id, ClientMsg::Request(request)) => {
                let reply = self.request(request);
                self.reply(id, reply)
            }
            AppEvent::ClientMsg(id, ClientMsg::Event(event)) if self.client_mut(id).is_some() => {
                self.active = Some(id);
                if matches!(event, Event::Key(_) | Event::Mouse(_) | Event::Paste(_)) {
                    let now = Instant::now();
                    self.user_at = Some(now);
                    if let Some(client) = self.client_mut(id) {
                        client.typed_at = Some(now);
                    }
                }
                if let Some(client) = self.client_mut(id) {
                    let (n, tab) = (client.workspace, client.sidebar_tab);
                    self.sidebar_tab = tab;
                    self.view(n);
                }
                let leave = self.client_mut(id).and_then(|c| c.leave.take());
                self.inbox_leave.replace(leave);
                let handled = self.handle_event(event);
                let leave = self.inbox_leave.take();
                if let Some(client) = self.client_mut(id) {
                    client.leave = leave;
                }
                handled
            }
            // `ClientReady` only asks for the drawing that follows every event.
            AppEvent::ClientMsg(..) | AppEvent::ClientReady => Ok(()),
            AppEvent::MoveIn(id, window) => {
                let reply = window.and_then(|(window, fds)| self.move_in(window, fds));
                self.reply(id, reply)
            }
            AppEvent::ClientGone(id) => {
                self.conns.remove(&id);
                self.approvals.hung_up(id);
                if let Some(inflow) = self.inflows.remove(&id) {
                    inflow.close();
                }
                if let Some(pane) = self.taps.remove(&id).and_then(|p| self.panes.get(&p)) {
                    pane.untap(id);
                }
                self.watchers.remove(&id);
                if self.take_client(id).is_some() {
                    self.fit_screen(false);
                }
                Ok(())
            }
        };
        if let Err(e) = result {
            // A pane that reads no input refuses every key of a flood:
            // said on the screen, not once per key in the log.
            if let Some(refused) = e.downcast_ref::<crate::pane::NotTaken>() {
                self.flash = Some(refused.to_string());
            } else {
                eprintln!("{e:#}");
            }
        }
        self.follow_active();
    }

    /// Tells the terminals showing a pane elsewhere which agent runs in it
    /// and its state, when that changed, so the agent shows there as one.
    pub(super) fn tell_taps(&mut self, seen: &HashMap<PaneId, (AgentState, Instant)>) {
        self.told
            .retain(|id, _| self.panes.get(id).is_some_and(Pane::tapped));
        for (&id, pane) in &self.panes {
            if !pane.tapped() {
                continue;
            }
            let now = seen
                .get(&id)
                .map(|&(state, _)| (pane.program().unwrap_or_else(|| "agent".into()), state));
            if self.told.get(&id) == Some(&now) {
                continue;
            }
            let agent = now
                .as_ref()
                .map(|(name, state)| (name.as_str(), state.name()));
            pane.tell_taps(&crate::links::remote_state(agent));
            self.told.insert(id, now);
        }
    }

    /// Shows pane `pane` on connection `id`, see `Request::Tap`.
    pub(super) fn tap(
        &mut self,
        id: ClientId,
        pane: PaneId,
        watch: bool,
        size: Option<(u16, u16)>,
    ) -> Result<()> {
        let Some(conn) = self.conns.get(&id) else {
            return Ok(());
        };
        let Some(shown) = self.panes.get_mut(&pane) else {
            return self.reply(id, Err(format!("no pane {pane}")));
        };
        if let Some((rows, cols)) = size.filter(|_| !watch) {
            shown.resize(rows, cols)?;
        }
        let (rows, cols) = shown.size();
        let (stream, outbox) = (conn.stream.try_clone()?, conn.outbox.clone());
        let (screen, output) = shown.tap(id, watch);
        self.taps.insert(id, pane);
        let reply = serde_json::json!({
            "pane": pane, "rows": rows, "cols": cols, "screen": screen.len(),
        });
        outbox.push(&ServerMsg::Reply(Ok(reply)))?;
        if watch {
            self.watchers.insert(id);
        }
        // The new terminal learns what runs in it with the next look.
        self.told.remove(&pane);
        thread::Builder::new()
            .name(format!("tap-{id}"))
            .spawn(move || {
                let send = |bytes| outbox.send(&ServerMsg::Output(bytes));
                if send(screen).is_err() {
                    return;
                }
                for bytes in output {
                    if bytes.is_empty() {
                        // The pane ended: so does the window showing it.
                        let _ = outbox.send(&ServerMsg::Exited);
                        break;
                    }
                    if send(bytes).is_err() {
                        return;
                    }
                }
                // Ended, or cut off for falling behind: the other side
                // connects again for a fresh screen.
                let _ = stream.shutdown(std::net::Shutdown::Both);
            })?;
        Ok(())
    }

    /// Starts reading from a new connection. It only shows the session once
    /// it sends `ClientMsg::Attach`, so scripts can make requests without
    /// taking the screen from the attached client.
    pub(super) fn connect(&mut self, stream: UnixStream) -> Result<()> {
        let id = self.next_client_id;
        self.next_client_id += 1;

        let reader = stream.try_clone()?;
        let events = self.events.clone();
        let inflow = Arc::new(Inflow::default());
        self.inflows.insert(id, Arc::clone(&inflow));
        thread::Builder::new()
            .name(format!("client-{id}"))
            .spawn(move || {
                let mut counted = Counted {
                    inner: &reader,
                    read: 0,
                };
                while let Ok(Some(msg)) = ClientMsg::read_from(&mut counted) {
                    // Waits while the main loop has not taken enough of
                    // what came before: see `inflow`.
                    if !inflow.admit(std::mem::take(&mut counted.read)) {
                        return;
                    }
                    let event = match msg {
                        // The descriptors come right after the frame and
                        // must be taken off the socket before reading on.
                        ClientMsg::Move(json) => {
                            AppEvent::MoveIn(id, receive_window(&reader, &json))
                        }
                        msg => AppEvent::ClientMsg(id, msg),
                    };
                    if events.send(event).is_err() {
                        return;
                    }
                }
                let _ = events.send(AppEvent::ClientGone(id));
            })?;
        let events = self.events.clone();
        let outbox = Outbox::new(stream.try_clone()?, move || {
            let _ = events.send(AppEvent::ClientReady);
        })?;
        self.conns.insert(id, Connection { stream, outbox });
        Ok(())
    }

    /// Answers a request of connection `id`.
    pub(super) fn reply(&mut self, id: ClientId, reply: protocol::Reply) -> Result<()> {
        if let Some(conn) = self.conns.get(&id) {
            conn.answer(reply)?;
        }
        Ok(())
    }

    /// Attaches connection `id`, next to the clients attached already, or
    /// in their place with `alone`. Its size comes with its first resize.
    pub(super) fn attach(&mut self, id: ClientId, alone: bool) -> Result<()> {
        if self.client_mut(id).is_some() {
            return Ok(());
        }
        let Some(conn) = self.conns.get(&id) else {
            return Ok(());
        };
        let (stream, outbox) = (conn.stream.try_clone()?, conn.outbox.clone());
        if alone {
            let others: Vec<ClientId> = self.clients.iter().map(|c| c.id).collect();
            for other in others {
                self.detach(other);
            }
        }
        // A template's agents waiting for their account still ask.
        if self.clients.is_empty() && self.agent_start.is_none() {
            self.mode = Mode::Normal;
        }
        let terminal = Client::terminal_for(&outbox, self.screen)?;
        let ssh_client = ssh_client_of(&stream);
        self.clients.push(Client {
            id,
            stream,
            outbox,
            terminal,
            size: self.screen,
            caps: Caps::default(),
            window_title: String::new(),
            cleared: true,
            images: ImageFeed::default(),
            pace: Pace::default(),
            workspace: self.workspace,
            sidebar_tab: self.sidebar_tab,
            typed_at: None,
            ssh_client,
            drawn_at: None,
            held: false,
            leave: None,
        });
        self.run_hooks("attach", Vec::new());
        if self.clients.len() == 1 && (!self.resume_later.is_empty() || self.resume_note.is_some())
        {
            self.resume_left_over();
        }
        // Back after a while: what the agents did meanwhile.
        if self.clients.len() == 1
            && let Some(since) = self.away_since.take()
            && unix_now().saturating_sub(since) >= 60
        {
            self.recap_since = Some(since);
            if !self.recap_items(since).0.is_empty() {
                self.mode = Mode::Recap(since, 0);
            }
        }
        Ok(())
    }

    /// Client `id` says it is `client`. If another connection said so
    /// before, that one broke and the server has not seen it end: `id` takes
    /// its place, with the window and the sidebar tab it showed. Left there,
    /// it would hold the screen at its size.
    fn replace_earlier(&mut self, id: ClientId, client: Option<&str>) {
        let same =
            |c: &Client| c.id != id && client.is_some() && c.caps.client.as_deref() == client;
        let Some(earlier) = self.clients.iter().find(|c| same(c)).map(|c| c.id) else {
            return;
        };
        let Some(earlier) = self.take_client(earlier) else {
            return;
        };
        earlier.cut_off();
        if let Some(client) = self.client_mut(id) {
            client.workspace = earlier.workspace;
            client.sidebar_tab = earlier.sidebar_tab;
        }
        // Its size came first and made it the active client, whose window
        // is the one shown: see `follow_active`.
        if self.active == Some(id) {
            self.sidebar_tab = earlier.sidebar_tab;
            self.view(earlier.workspace);
        }
        self.fit_screen(false);
    }

    /// Detaches client `id`; the others stay.
    pub(super) fn detach(&mut self, id: ClientId) {
        if let Some(mut client) = self.take_client(id) {
            client.say_goodbye(&ServerMsg::Detached);
            self.fit_screen(false);
            self.run_hooks("detach", Vec::new());
        }
    }

    /// Runs the hooks of what changed since the last look: agent states,
    /// panes opened and closed, the window shown.
    pub(super) fn check_hooks(&mut self) {
        let plugin_hooks = self
            .plugins
            .lock_ok()
            .iter()
            .any(|p| p.from.is_none() && !p.hooks.is_empty());
        if self.config.hooks.is_empty() && !plugin_hooks {
            self.hook_seen = None;
            return;
        }
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        let now: HookPanes = self
            .panes
            .iter()
            .filter(|(id, _)| !popups.contains(id))
            .map(|(&id, pane)| {
                let state = self.shown_state(id).map_or("", AgentState::name);
                let program = pane
                    .name
                    .clone()
                    .or_else(|| pane.program())
                    .unwrap_or_default();
                (
                    id,
                    (
                        state.to_owned(),
                        program,
                        self.workspace_of(id).unwrap_or(0),
                    ),
                )
            })
            .collect();
        let Some((seen, window)) = self.hook_seen.replace((now.clone(), self.workspace)) else {
            return;
        };
        let pane_env = |id: PaneId, (state, program, window): &(String, String, u8)| {
            vec![
                ("IMKR_HOOK_PANE", id.to_string()),
                ("IMKR_HOOK_PROGRAM", program.clone()),
                ("IMKR_HOOK_STATE", state.clone()),
                ("IMKR_HOOK_WINDOW", window.to_string()),
            ]
        };
        for (&id, info) in &now {
            match seen.get(&id) {
                None => self.run_hooks("pane-opened", pane_env(id, info)),
                Some(was) if was.0 != info.0 && !info.0.is_empty() => {
                    self.run_hooks(&info.0, pane_env(id, info));
                }
                Some(_) => {}
            }
        }
        for (&id, info) in &seen {
            if !now.contains_key(&id) {
                self.run_hooks("pane-closed", pane_env(id, info));
            }
        }
        if window != self.workspace {
            let env = vec![("IMKR_HOOK_WINDOW", self.workspace.to_string())];
            self.run_hooks("window", env);
        }
    }

    /// Starts the hooks `on` `event` in the background, unseen, with `env`.
    fn run_hooks(&self, event: &str, env: Vec<(&str, String)>) {
        use std::os::unix::process::CommandExt;
        let plugins = self.plugins.lock_ok().clone();
        let from_plugins = plugins
            .iter()
            .filter(|p| p.from.is_none())
            .flat_map(|p| p.hooks.iter());
        for hook in self
            .config
            .hooks
            .iter()
            .chain(from_plugins)
            .filter(|hook| hook.on == event)
        {
            let mut command = std::process::Command::new("sh");
            command
                .arg("-c")
                .arg(&hook.run)
                .env("IMKR_EVENT", event)
                .env("IMKR_SESSION", protocol::session_name())
                .env("IMKR_SOCKET", &self.socket)
                .envs(env.iter().map(|(k, v)| (*k, v)))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .process_group(0);
            match command.spawn() {
                Ok(mut child) => {
                    thread::spawn(move || child.wait());
                }
                Err(e) => eprintln!("hook {:?} on {event}: {e}", hook.run),
            }
        }
    }

    /// Detaches the client whose input is handled now.
    pub(super) fn detach_active(&mut self) {
        if let Some(id) = self.active {
            self.detach(id);
        }
    }

    /// Detaches every client but the one whose input is handled now, like
    /// `imkr attach -d` from inside: the session shows at this terminal's size
    /// again instead of the smallest one's. The others' sessions keep running.
    pub(super) fn detach_others(&mut self) {
        let others: Vec<ClientId> = self
            .clients
            .iter()
            .map(|c| c.id)
            .filter(|&id| Some(id) != self.active)
            .collect();
        for &id in &others {
            self.detach(id);
        }
        self.flash = Some(match others.len() {
            0 => "no other terminal attached".to_string(),
            1 => "detached 1 other terminal, this one sets the size".to_string(),
            n => format!("detached {n} other terminals, this one sets the size"),
        });
    }

    pub(super) fn client_mut(&mut self, id: ClientId) -> Option<&mut Client> {
        self.clients.iter_mut().find(|c| c.id == id)
    }

    pub(super) fn take_client(&mut self, id: ClientId) -> Option<Client> {
        let i = self.clients.iter().position(|c| c.id == id)?;
        let client = self.clients.remove(i);
        if self.clients.is_empty() {
            self.away_since = Some(unix_now());
        }
        Some(client)
    }

    /// The agents that did something since `since`, waiting ones first:
    /// each with its panes and what it did when, as `13:02 ● · 13:20 ✦`.
    pub(super) fn recap_items(&self, since: u64) -> (Vec<PaneId>, Vec<menu::MenuItem>) {
        let mut panes: Vec<PaneId> = Vec::new();
        for &(at, id, _) in &self.activity {
            if at >= since && !panes.contains(&id) && self.panes.contains_key(&id) {
                panes.push(id);
            }
        }
        panes.sort_by_key(|id| self.shown_state(*id).map(sidebar::urgency));
        let items = panes
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let state = self.shown_state(id);
                let program = self.pane_who(id).unwrap_or_default();
                let window = self.window_name_of(id).unwrap_or_default();
                let n = self.workspace_of(id).unwrap_or(0);
                let what: Vec<String> = self
                    .activity
                    .iter()
                    .filter(|&&(at, pane, _)| pane == id && at >= since)
                    .map(|&(at, _, state)| {
                        let time = protocol::chrono_like(at).unwrap_or_default();
                        format!("{time} {}", state.symbol())
                    })
                    .collect();
                // The last few, the line has room for no more.
                let what = what[what.len().saturating_sub(6)..].join(" · ");
                menu::MenuItem {
                    key: list_key_char(i),
                    title: format!(
                        "{} {n} {window} › {program}",
                        state.map_or(" ", AgentState::symbol)
                    ),
                    hint: what,
                    danger: state == Some(AgentState::Blocked),
                    apart: false,
                    color: state.and_then(|s| sidebar::state_style(s).fg),
                    group: None,
                    marks: Vec::new(),
                }
            })
            .collect();
        (panes, items)
    }

    /// Enter or a digit goes to that agent.
    pub(super) fn recap_key(&mut self, key: KeyEvent, since: u64, selected: usize) {
        let (panes, _) = self.recap_items(since);
        let count = panes.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Recap(since, (selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Recap(since, (selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        if let Some(&id) = panes.get(pick) {
            self.reveal(id);
        }
    }

    /// Opens the recap of what happened since the last time away, if
    /// anything did.
    pub(super) fn open_recap(&mut self) {
        let Some(since) = self.recap_since.or(self.away_since) else {
            self.flash = Some("no time away yet to look back on".into());
            return;
        };
        if self.recap_items(since).0.is_empty() {
            self.flash = Some("no agent did anything while you were away".into());
            return;
        }
        self.mode = Mode::Recap(since, 0);
    }

    /// Sends `bytes` to every attached client, e.g. a bell.
    pub(super) fn broadcast(&mut self, bytes: &[u8]) {
        for client in &mut self.clients {
            let _ = client.send(&ServerMsg::Output(bytes.to_vec()));
        }
    }

    /// Sends `bytes` to the client whose input is handled now, or to all if
    /// that one is gone.
    /// Has the user's terminal open `url`, on the machine it runs on.
    pub(super) fn open_link(&mut self, url: String) {
        let active = self.active;
        let Some(client) = self.clients.iter_mut().find(|c| Some(c.id) == active) else {
            return;
        };
        if !client.caps.open {
            self.flash = Some("this terminal's imkr cannot open links yet, reattach".into());
            return;
        }
        let _ = client.send(&ServerMsg::Open(url.clone()));
        self.flash = Some(format!("opening {url}"));
    }

    pub(super) fn send_active(&mut self, bytes: &[u8]) {
        let active = self.active;
        match self.clients.iter_mut().find(|c| Some(c.id) == active) {
            Some(client) => {
                let _ = client.send(&ServerMsg::Output(bytes.to_vec()));
            }
            None => self.broadcast(bytes),
        }
    }

    /// Makes the shared screen as large as the smallest client and redraws
    /// every client whose screen changed, or all with `all`. Clients larger
    /// than the screen get the rest filled with dots, as in tmux.
    pub(super) fn fit_screen(&mut self, all: bool) {
        let Some(width) = self.clients.iter().map(|c| c.size.width).min() else {
            return;
        };
        let height = self
            .clients
            .iter()
            .map(|c| c.size.height)
            .min()
            .unwrap_or(0);
        let screen = Rect::new(0, 0, width, height);
        let changed = screen != self.screen;
        self.screen = screen;
        for client in &mut self.clients {
            if !all && !changed && client.terminal.get_frame().area() == screen {
                continue;
            }
            // Rebuilt rather than resized: resizing makes ratatui ask the tty
            // for its size. A new terminal draws everything again.
            match Client::terminal_for(&client.outbox, screen) {
                Ok(terminal) => {
                    client.terminal = terminal;
                    client.cleared = false;
                    client.images.restart();
                }
                Err(e) => eprintln!("client {}: {e:#}", client.id),
            }
        }
    }

    fn handle_event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Key(key) => self.handle_key(key),
            Event::Paste(text) => self.paste(&text),
            Event::Resize(cols, rows) => self.resize_screen(cols, rows),
            Event::Mouse(event) => self.mouse(event),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::outside;
    use super::*;

    /// An app with a client attached for each of `ids`, and the other ends
    /// of their connections.
    fn attached(ids: &[ClientId]) -> (App, Vec<UnixStream>) {
        let (mut app, rx) = App::for_test();
        // Kept open: the clients' threads tell the app through it.
        std::mem::forget(rx);
        let mut far_ends = Vec::new();
        for &id in ids {
            let (far_end, stream) = UnixStream::pair().unwrap();
            app.next_client_id = id;
            app.connect(stream).unwrap();
            app.attach(id, false).unwrap();
            far_ends.push(far_end);
        }
        (app, far_ends)
    }

    fn says_it_is(app: &mut App, id: ClientId, client: Option<&str>) {
        let caps = Caps {
            client: client.map(str::to_owned),
            ..Caps::default()
        };
        app.handle(AppEvent::ClientMsg(id, ClientMsg::Caps(caps)));
    }

    fn shown_to(app: &App) -> Vec<ClientId> {
        app.clients.iter().map(|c| c.id).collect()
    }

    #[test]
    fn a_client_that_comes_back_takes_the_place_of_its_broken_connection() {
        let (mut app, _far_ends) = attached(&[1, 2]);
        says_it_is(&mut app, 1, Some("a"));
        app.client_mut(1).unwrap().workspace = 7;
        says_it_is(&mut app, 2, Some("a"));
        assert_eq!(shown_to(&app), [2]);
        assert_eq!(app.client_mut(2).unwrap().workspace, 7);
    }

    /// A program that asks and never reads the answers.
    #[test]
    fn answers_nobody_reads_do_not_hold_the_server_up() {
        let (mut app, _rx) = App::for_test();
        let (_far_end, mut stream) = UnixStream::pair().unwrap();
        // As full as answers left unread make it.
        stream.set_nonblocking(true).unwrap();
        while std::io::Write::write(&mut stream, &[0; 4096]).is_ok() {}
        stream.set_nonblocking(false).unwrap();
        // Written to directly, it would hold the server up this long.
        let direct = Some(Duration::from_secs(3));
        stream.set_write_timeout(direct).unwrap();
        let id = app.next_client_id;
        app.connect(stream).unwrap();
        let start = Instant::now();
        app.handle(AppEvent::ClientMsg(id, ClientMsg::Request(Request::List)));
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn different_clients_stay_next_to_each_other() {
        let (mut app, _far_ends) = attached(&[1, 2]);
        says_it_is(&mut app, 1, Some("a"));
        says_it_is(&mut app, 2, Some("b"));
        assert_eq!(shown_to(&app), [1, 2]);
    }

    /// Clients from before `Caps::client` do not say who they are, which
    /// does not make them the same one.
    #[test]
    fn clients_that_do_not_say_who_they_are_stay() {
        let (mut app, _far_ends) = attached(&[1, 2]);
        let old = r#"{"graphics":false,"cell_width":10,"cell_height":20}"#;
        for id in [1, 2] {
            let caps = serde_json::from_str(old).unwrap();
            app.handle(AppEvent::ClientMsg(id, ClientMsg::Caps(caps)));
        }
        assert_eq!(shown_to(&app), [1, 2]);
    }

    /// The first client's frame, drawn just now, and whether the next one
    /// for program output waits.
    fn held_after_a_frame(app: &mut App) -> bool {
        app.render(true);
        app.clients[0].stays_just_drawn();
        app.render(false);
        app.clients[0].held
    }

    #[test]
    fn output_for_a_client_on_another_machine_waits_for_its_next_frame() {
        let (mut app, _far_ends) = attached(&[1]);
        app.clients[0].caps.origin = Some(protocol::Origin::default());
        app.clients[0].ssh_client = None;
        assert!(held_after_a_frame(&mut app));
        app.clients[0].next_frame_is_due();
        app.render(false);
        assert!(!app.clients[0].held);
    }

    #[test]
    fn the_echo_of_a_key_does_not_wait() {
        let (mut app, _far_ends) = attached(&[1]);
        app.clients[0].caps.origin = Some(protocol::Origin::default());
        // To come, so still just now when the machine is slow.
        app.clients[0].typed_at = Some(Instant::now() + Duration::from_secs(3600));
        assert!(!held_after_a_frame(&mut app));
        app.clients[0].typed_at = Instant::now().checked_sub(Duration::from_secs(1));
        assert!(held_after_a_frame(&mut app));
    }

    #[test]
    fn output_for_a_client_on_this_machine_does_not_wait() {
        let (mut app, _far_ends) = attached(&[1]);
        app.clients[0].ssh_client = None;
        assert!(!held_after_a_frame(&mut app));
    }

    /// The order in which a client says it: its size comes before its caps,
    /// and makes it the active one.
    #[test]
    fn a_client_that_comes_back_shows_its_window_again() {
        let (mut app, _far_ends) = attached(&[1, 2]);
        app.config.own_window_per_client = true;
        let other = crate::workspace::Workspace::new(9);
        app.hidden.insert(7, other);
        says_it_is(&mut app, 1, Some("a"));
        app.client_mut(1).unwrap().workspace = 7;
        let size = Event::Resize(80, 24);
        app.handle(AppEvent::ClientMsg(2, ClientMsg::Event(size)));
        says_it_is(&mut app, 2, Some("a"));
        assert_eq!(app.client_mut(2).unwrap().workspace, 7);
    }

    /// The last thing client 1 is told when it leaves as `leave` has it,
    /// with `waiting` bytes it has not read yet.
    fn told_last(waiting: usize, leave: impl Fn(&mut App)) -> Option<ServerMsg> {
        let (mut app, mut far_ends) = attached(&[1, 2]);
        let large = ServerMsg::Output(vec![b'x'; waiting]);
        app.clients[0].send(&large).unwrap();
        app.active = Some(1);
        leave(&mut app);
        assert_eq!(shown_to(&app), [2]);
        let wait = Some(Duration::from_millis(500));
        far_ends[0].set_read_timeout(wait).unwrap();
        std::iter::from_fn(|| ServerMsg::read_from(&mut far_ends[0]).ok().flatten()).last()
    }

    /// Also one that has more to read than an outbox takes anything after:
    /// cut off instead, a client on another machine would come back.
    #[test]
    fn a_client_sent_on_is_told_the_session() {
        for waiting in [1 << 20, 5 << 20] {
            let told = told_last(waiting, |app| app.switch_session("other".into()));
            assert!(matches!(told, Some(ServerMsg::Switch(name)) if name == "other"));
        }
    }

    #[test]
    fn a_client_detached_is_told_so() {
        for waiting in [1 << 20, 5 << 20] {
            let told = told_last(waiting, |app| app.detach(1));
            assert!(matches!(told, Some(ServerMsg::Detached)));
        }
    }

    /// Only forgotten here, it would stand on its last picture for ever.
    #[test]
    fn a_client_that_cannot_be_drawn_for_is_disconnected() {
        let (mut app, mut far_ends) = attached(&[1, 2]);
        let (_, gone) = UnixStream::pair().unwrap();
        let gone = Outbox::new(gone, || {}).unwrap();
        while gone.push_control(&ServerMsg::Detached).is_ok() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let screen = app.screen;
        app.client_mut(1).unwrap().terminal = Client::terminal_for(&gone, screen).unwrap();
        app.render(true);
        assert_eq!(shown_to(&app), [2]);
        let wait = Some(Duration::from_secs(5));
        far_ends[0].set_read_timeout(wait).unwrap();
        while ServerMsg::read_from(&mut far_ends[0]).unwrap().is_some() {}
    }

    /// macOS refuses to set a timeout on a connection whose other end is
    /// closed. Taking one is no error for that, and what was said on it
    /// counts.
    #[test]
    fn what_a_client_said_before_it_left_is_still_done() {
        for _ in 0..20 {
            let (mut app, events) = App::for_test();
            let (mut far_end, stream) = UnixStream::pair().unwrap();
            ClientMsg::KillServer.write_to(&mut far_end).unwrap();
            drop(far_end);
            app.connect(stream).unwrap();
            while !app.conns.is_empty() {
                app.handle(events.recv_timeout(Duration::from_secs(5)).unwrap());
            }
            assert!(app.quit);
        }
    }

    /// What a new size has cleared goes with the next frame: a client that
    /// reads nothing is not sent it for every size another terminal takes.
    #[test]
    fn a_client_behind_is_cleared_once_however_often_the_screen_changes() {
        let (mut app, mut far_ends) = attached(&[1, 2]);
        let size = |app: &mut App, id, cols, rows| {
            let event = ClientMsg::Event(Event::Resize(cols, rows));
            app.handle(AppEvent::ClientMsg(id, event));
            app.render(true);
        };
        size(&mut app, 1, 380, 100);
        for n in 0..200 {
            size(&mut app, 2, 120 + n % 80, 40);
        }
        let wait = Some(Duration::from_millis(300));
        far_ends[0].set_read_timeout(wait).unwrap();
        let mut read = |app: &mut App| {
            let mut all = Vec::new();
            while let Ok(Some(ServerMsg::Output(bytes))) = ServerMsg::read_from(&mut far_ends[0]) {
                all.extend(bytes);
            }
            app.render(true);
            String::from_utf8(all).unwrap()
        };
        assert!(read(&mut app).len() < 1 << 20);
        // The frame it gets now is for the size of today, on a clean screen.
        let frame = read(&mut app);
        assert_eq!(frame.matches("\x1b[H\x1b[2J").count(), 1);
        let dots = String::from_utf8(outside(Rect::new(0, 0, 380, 100), app.screen)).unwrap();
        assert!(frame.contains(&dots));
    }

    /// Its size made it the active client, with the sidebar tab shown now.
    #[test]
    fn a_client_that_comes_back_shows_its_sidebar_tab_again() {
        let (mut app, _far_ends) = attached(&[1, 2]);
        says_it_is(&mut app, 1, Some("a"));
        let (before, other) = (app.sidebar_tab, crate::sidebar::Tab::Git);
        assert_ne!(before, other);
        app.client_mut(1).unwrap().sidebar_tab = other;
        let size = Event::Resize(80, 24);
        app.handle(AppEvent::ClientMsg(2, ClientMsg::Event(size)));
        says_it_is(&mut app, 2, Some("a"));
        assert_eq!(app.client_mut(2).unwrap().sidebar_tab, other);
        assert_eq!(app.sidebar_tab, other);
    }
}
