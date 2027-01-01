use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::layout::Rect;

use crate::agent::{self, AgentState};
use crate::config::{self, Config, Notifications};
use crate::filetree::FileTree;
use crate::graphics::handed;
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::pane::{Pane, Spawn};
use crate::persist::{self, Saved, SavedPane};
use crate::protocol::{self, ClientMsg, Request, ServerMsg};
use crate::sidebar;
use crate::theme;
use crate::upgrade::{self, Handover};
use crate::workspace::Workspace;

use super::images::ImagesNow;
use super::{
    AgentStart, App, AppEvent, Client, ClientId, Mark, Mode, Popup, hosted_command, imkr_path,
    marks_path, outside, pane_inner, screen_layout, unix_now, view_command,
};

/// How often the server looks at agent states without other events.
const TICK: Duration = Duration::from_millis(500);

/// The shortest time between two frames drawn for program output alone.
const FRAME: Duration = Duration::from_millis(8);

/// How often agents, hooks, git and files are looked at while busy.
const UPKEEP: Duration = Duration::from_millis(100);

/// How long the clients have to take what they were sent before the server
/// ends or becomes another binary.
const LAST_WRITE: Duration = Duration::from_secs(1);

/// Whether `event` comes from the user or a client, to be drawn at once
/// and looked at (the upkeep) right after. Not program output, and not a
/// connection that only asks for the pane list: the machine's watcher
/// (`feed`) does that every second, and as input it ran the whole upkeep
/// for each of its three events. Whoever follows a conversation asks as
/// often, and a client confirms every part of an image.
fn is_input(event: &AppEvent, attached: &[Client]) -> bool {
    match event {
        AppEvent::PtyOutput
        | AppEvent::ClientConnected(_)
        | AppEvent::ClientReady
        | AppEvent::ClientMsg(
            _,
            ClientMsg::Request(Request::List | Request::Conversation { .. }) | ClientMsg::Marked(_),
        ) => false,
        // An attached client going away changes the screen.
        AppEvent::ClientGone(id) => attached.iter().any(|c| c.id == *id),
        _ => true,
    }
}

/// Whether `event` is only a client saying how far its images have come.
/// The next part goes out with that, the screen stays as it is.
fn confirms_images(event: &AppEvent) -> bool {
    matches!(event, AppEvent::ClientMsg(_, ClientMsg::Marked(_)))
}

/// The next event to handle before drawing again, `None` to draw: right
/// away after input, after the rest of `FRAME` since the last draw
/// (`rendered`) for output alone. Never more than `FRAME` after the first
/// event was taken (`taking`), so input that never ends (a flooded client)
/// cannot keep the screen from being drawn.
fn next_in_frame(
    rx: &Receiver<AppEvent>,
    input: bool,
    rendered: Instant,
    taking: Instant,
) -> Option<AppEvent> {
    FRAME.checked_sub(taking.elapsed())?;
    if input {
        rx.try_recv().ok()
    } else {
        rx.recv_timeout(FRAME.saturating_sub(rendered.elapsed()))
            .ok()
    }
}

/// Whether the upkeep is due, last run at `last` (`None`: right away, after
/// input): every `UPKEEP` while programs write (`busy`), else every `TICK`,
/// as when nothing at all happens.
fn upkeep_due(last: Option<Instant>, busy: bool) -> bool {
    let every = if busy { UPKEEP } else { TICK };
    last.is_none_or(|at| at.elapsed() >= every)
}

/// The screen size assumed until a client tells us its real one.
const DEFAULT_SCREEN: Rect = Rect::new(0, 0, 80, 24);

fn load_marks() -> Vec<Mark> {
    marks_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// How often the panes' history is kept for after a restart, and how many
/// lines of it.
const SCROLLBACK_EVERY: Duration = Duration::from_secs(20);
const SCROLLBACK_KEPT: usize = 3000;

/// What a pane restored after a restart starts with: its history as text,
/// then a line that says where the new shell begins.
fn restored_history(text: &str) -> Vec<u8> {
    let mut bytes = text.trim_end().replace('\n', "\r\n").into_bytes();
    bytes.extend_from_slice(b"\r\n\x1b[2m\xe2\x94\x80\xe2\x94\x80 restored after a restart \xe2\x94\x80\xe2\x94\x80\x1b[0m\r\n");
    bytes
}

/// What to say about the agents a restart could not pick up again,
/// each as "codex in pane 3", or nothing when there were none. Says how to
/// do it by hand, because the shell they ran in is all that came back.
fn not_resumed(lost: &[String]) -> Option<String> {
    if lost.is_empty() {
        return None;
    }
    Some(format!(
        "not picked up again, no session id known: {} (`codex resume` or `claude --resume` \
         there lets you choose)",
        lost.join(", ")
    ))
}

/// How often a server makes sure `imkr remote` runs, if switched on: a
/// phone waits at most this long for one that ended. Asking is one local
/// connection.
const REMOTE_EVERY: Duration = Duration::from_secs(10);

/// Makes sure `imkr remote` runs, now and every `REMOTE_EVERY`, in a thread
/// of its own: nothing slow elsewhere (a host that does not answer) holds
/// it up.
fn keep_remote_running() {
    let _ = thread::Builder::new().name("remote".into()).spawn(|| {
        loop {
            crate::remote::keep_running();
            thread::sleep(REMOTE_EVERY);
        }
    });
}

/// The sessions machine `host` had in the newest hive that has it.
pub(super) fn sessions_in_hives(host: &str) -> Option<Vec<String>> {
    persist::shared_hives()
        .into_values()
        .filter_map(|hive| {
            let time = persist::hive_time(&hive);
            let sessions = if hive.machine == host {
                hive.sessions
            } else {
                hive.machines.into_iter().find(|m| m.name == host)?.sessions
            };
            Some((time, sessions.into_keys().collect()))
        })
        .max_by_key(|(time, _)| *time)
        .map(|(_, names)| names)
}

/// What an agent elsewhere did since it was last seen `before`: came to
/// need the user, or finished. Nothing for one seen the first time, so a
/// newly known host does not ring for everything already waiting there.
pub(super) fn remote_change(before: Option<&String>, now: &str) -> Option<&'static str> {
    let before = before?;
    match (before.as_str(), now) {
        (old, "blocked") if old != "blocked" => Some("needs you"),
        (old, "failed") if old != "failed" => Some("stopped with an error"),
        ("working" | "blocked" | "background", "idle" | "done") => Some("is done"),
        _ => None,
    }
}

/// How long agents may take after an update or restart to be idle again
/// and keep how long they were before, see `App::carried`.
pub(super) const CARRIED_FOR: Duration = Duration::from_secs(120);

/// The sessions to bring back after a restart, sorted: those running here
/// (`own` and the running ones of `local`), and those of `before` that
/// stopped without being ended. When the machine shuts down, the servers
/// go one by one, and one still running would otherwise drop the others
/// that went first. One ended on purpose has no state left (or is closed,
/// in the hive `last`) and drops out.
pub(super) fn to_bring_back(
    own: &str,
    local: &[protocol::SessionInfo],
    before: &[String],
) -> Vec<String> {
    let mut names: Vec<String> = local
        .iter()
        .filter(|s| match s.dormant.as_deref() {
            None => true,
            Some("stopped") => before.contains(&s.name),
            Some(_) => false,
        })
        .map(|s| s.name.clone())
        .chain([own.to_owned()])
        .collect();
    names.sort();
    names.dedup();
    names
}

fn shell_name() -> String {
    std::env::var("SHELL")
        .ok()
        .and_then(|shell| shell.rsplit('/').next().map(str::to_owned))
        .unwrap_or_else(|| "shell".into())
}

impl App {
    /// The app before anything runs: no pane, no client, nothing
    /// watched yet.
    pub(super) fn new(
        events: Sender<AppEvent>,
        socket: PathBuf,
        listener: RawFd,
        config: Config,
        config_note: Option<String>,
    ) -> App {
        let body = screen_layout(DEFAULT_SCREEN, &config.bars, &config.spacing).body;
        let sidebar_width_path = persist::sidebar_width_path().ok();
        let mut sidebar_set_seen = crate::seen::Contents::default();
        let sidebar_held = sidebar_width_path
            .as_deref()
            .and_then(|path| sidebar_set_seen.changed(path))
            .unwrap_or_default();
        let sidebar_set = persist::SidebarWidth::parse(&sidebar_held);
        let sidebar_view_set = persist::SidebarSessions::parse(&sidebar_held);

        App {
            desktop: crate::desktop::Queue::default(),
            panes: HashMap::new(),
            looked_at: std::collections::BTreeSet::new(),
            ws: Workspace::empty(),
            workspace: 1,
            hidden: BTreeMap::new(),
            next_id: 0,
            screen: DEFAULT_SCREEN,
            body,
            clients: Vec::new(),
            attached: 0,
            origin: None,
            active: None,
            approvals: super::approvals::Approvals::default(),
            taps: HashMap::new(),
            watchers: HashSet::new(),
            hosting: false,
            carried: HashMap::new(),
            carried_until: None,
            accounts_named: None,
            place_logins: None,
            account_dialogs: HashMap::new(),
            renewer: None,
            logins_checked: None,
            dead_logins: HashSet::new(),
            ending_logins: HashSet::new(),
            told: HashMap::new(),
            hide_old: true,
            show_archive: false,
            conns: HashMap::new(),
            inflows: HashMap::new(),
            next_client_id: 0,
            socket,
            moved: HashMap::new(),
            places: Arc::default(),
            marks: load_marks(),
            list_query: None,
            inbox_answer: String::new(),
            inbox_keys: true,
            inbox_leave: std::cell::RefCell::default(),
            hidden_cursor: std::cell::Cell::default(),
            review: None,
            notepad: None,
            context: None,
            activity: std::collections::VecDeque::default(),
            away_since: None,
            recap_since: None,
            inbox_on: None,
            popups: BTreeMap::new(),
            popup: None,
            popup_shown: false,
            popup_full: false,
            plugins: Arc::default(),
            own_plugins: Vec::new(),
            broken_plugins: Vec::new(),
            plugin_status: Arc::default(),
            screen_ask: None,
            screen_use: crate::screen::Grant::default(),
            by: None,
            keeper: false,
            unmarked: false,
            later: None,
            session_id: persist::new_session_id(),
            noted: HashMap::new(),
            wabe: crate::wabe::Reporter::start(crate::wabe::socket()),
            wabe_seen: crate::wabe::Tracker::default(),
            wabe_clients: Vec::new(),
            confirm_archive: None,
            reuse: None,
            watched_hosts: Arc::default(),
            first_shell: None,
            at_prompt: HashMap::new(),
            agents: HashMap::new(),
            unseen: HashSet::new(),
            resume_later: BTreeMap::new(),
            resume_note: None,
            sidebar: None,
            focus_mode: false,
            image_notes: Vec::new(),
            listener,
            upgrade_to: None,
            old_sockets: Vec::new(),
            git: None,
            git_job: super::GitJob::default(),
            files: FileTree::default(),
            sidebar_scroll: 0,
            sidebar_tab: sidebar::Tab::default(),
            current_focus: None,
            last_focus: None,
            state_path: persist::path().ok(),
            sidebar_width_path,
            sidebar_set,
            sidebar_view_set,
            sidebar_machine: None,
            sidebar_set_seen,
            followed: theme::Followed::default(),
            last_saved: String::new(),
            last_save_at: Instant::now(),
            scrollback_at: HashMap::new(),
            hook_seen: None,
            last_scrollback_at: Instant::now(),
            events,
            title: shell_name(),
            config,
            config_note,
            mode: Mode::Normal,
            drag: None,
            divider: Vec::new(),
            selection: None,
            copy: None,
            jump: None,
            flash: None,
            banner: None,
            confirm_target: None,
            confirm_list: Vec::new(),
            new_session: None,
            offer_keeper: false,
            mailbox: Vec::new(),
            mail_sent: HashMap::new(),
            entered: Vec::new(),
            keeper_told: HashMap::new(),
            mail_seq: 0,
            mail_held: HashSet::new(),
            mail_told: HashSet::new(),
            mail_kept: None,
            mail_final: false,
            mail_unkept: None,
            coming_back: HashMap::new(),
            mail_log: Vec::new(),
            pings: Vec::new(),
            mirror_running: std::sync::Arc::default(),
            mirror_checked: None,
            mirror_sent: None,
            mirror_print: None,
            prompt: None,
            dir_lists: Arc::default(),
            accounts: BTreeMap::new(),
            switching: HashMap::new(),
            resumed: HashMap::new(),
            agent_start: None,
            waiting_agents: None,
            used_up_seen: HashMap::new(),
            account_choices: Vec::new(),
            measuring_usage: None,
            near_limit_at: None,
            near_limit_said: HashMap::new(),
            dir_pick: None,
            picker: None,
            search: None,
            last_click: None,
            quit: false,
            final_layout: None,
            user_at: None,
            pushed: HashMap::new(),
        }
    }

    /// An app for a test: no pane, no client, nothing watched, nothing
    /// saved, no notifications.
    #[cfg(test)]
    pub(super) fn for_test() -> (App, Receiver<AppEvent>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let config = Config {
            notifications: Notifications::Off,
            ..Config::default()
        };
        let mut app = App::new(
            tx,
            PathBuf::from("/nonexistent/imkr-test.sock"),
            -1,
            config,
            None,
        );
        app.state_path = None;
        app.sidebar_width_path = None;
        app.sidebar_set = None;
        app.sidebar_view_set = None;
        app.sidebar_set_seen = crate::seen::Contents::default();
        (app, rx)
    }

    /// What `Config::load` left out, where it is seen: in the control bar,
    /// as the settings view is not where anybody looks after starting
    /// imkr, and above the settings, where hook problems go otherwise.
    pub(super) fn show_config_problems(&mut self, problems: Option<&str>) {
        let note = problems.map(crate::config::note);
        self.flash.clone_from(&note);
        self.config_note = note.or_else(|| self.config.hook_problems());
    }

    /// Starts with one pane and runs until the last pane is closed or the
    /// server is told to shut down.
    pub fn run(
        events: Sender<AppEvent>,
        rx: &Receiver<AppEvent>,
        socket: PathBuf,
        listener: RawFd,
        handover: Option<Handover>,
    ) -> Result<()> {
        let (config, config_error) = Config::load();
        if let Some(e) = &config_error {
            eprintln!("config: {e}");
        }
        let mut app = App::new(events, socket, listener, config, None);
        app.show_config_problems(config_error.as_deref());
        // One that ran before its name was refused goes on, without a file
        // of its own to come back from.
        if let Some(why) = persist::unsaved() {
            eprintln!("{why}");
            app.flash = Some(why);
        }
        app.apply_theme();
        app.sync_boot();
        app.load_plugins();
        crate::plugin::watch_statuses(Arc::clone(&app.plugins), Arc::clone(&app.plugin_status));
        // The state folder was 0755 before, open to every account.
        if let Ok(dir) = persist::state_dir()
            && let Err(e) = crate::platform::private_dir(&dir)
        {
            eprintln!("state folder {}: {e}", dir.display());
        }
        app.watched_hosts.lock_ok().clone_from(&app.config.hosts);
        super::feed::watch_places(Arc::clone(&app.places), Arc::clone(&app.watched_hosts));
        keep_remote_running();
        if let Some(handover) = handover {
            app.adopt(handover);
            // Moved here from an older imkr, which kept the history under
            // the name: it is this session's own.
            if let Some(path) = &app.state_path
                && let Err(e) = persist::adopt_legacy_scrollback(path, &app.session_id)
            {
                eprintln!("could not move the history to the session id: {e:#}");
            }
        } else {
            // Started under the name of a session closed on purpose, by
            // whatever started it: that session comes back, as it does
            // when chosen in the list, not an empty one beside it.
            let name = protocol::session_name();
            // History an older imkr kept under the name, to whose id it is.
            if let Some(path) = &app.state_path {
                persist::migrate_scrollback(path, &name);
            }
            let revived = app
                .state_path
                .as_deref()
                .map_or(Ok(false), |path| persist::revive_closed(&name, path));
            match revived {
                Ok(true) => eprintln!("{name} was closed: brought back from the hive last"),
                Ok(false) => {}
                Err(e) => eprintln!("could not bring back the closed {name}: {e:#}"),
            }
            app.restore();
        }
        if app.panes.is_empty() {
            app.start_fresh()?;
        }
        app.event_loop(rx);
        // An agent that ended with the last pane, and what is still queued.
        app.report_to_wabe();
        app.wabe.flush(crate::wabe::LAST_FLUSH);
        if app.config.notifications == Notifications::System {
            crate::desktop::send_before_exit(app.desktop.finish(Instant::now()));
        }
        for client in &mut app.clients {
            client.say_goodbye(&ServerMsg::Exited);
        }
        app.write_clients_out();
        for link in &app.old_sockets {
            let _ = std::fs::remove_file(link);
        }
        // Ended on purpose: kept in the save file `last` instead, from where
        // `imkr restore` brings it back. A session whose last shell exited
        // keeps the layout it had just before.
        // Stopped with the machine: the saved layout stays as it was before
        // the shells died, and the next server brings it back.
        if crate::server::stopped() {
            return Ok(());
        }
        app.save_scrollback(true);
        let layout = if app.panes.is_empty() {
            app.final_layout.take()
        } else {
            Some(app.saved())
        };
        if let Some(layout) = layout
            && let Err(e) = persist::keep_in_last(&protocol::session_name(), layout)
        {
            eprintln!("could not keep the session in the last save: {e:#}");
        }
        // The session was ended on purpose, there is nothing to bring back.
        if let Some(path) = &app.state_path {
            persist::remove(path);
        }
        app.tell_session_closed();
        Ok(())
    }

    /// One shell in workspace 1.
    fn start_fresh(&mut self) -> Result<()> {
        let inner = pane_inner(self.body);
        let first = Pane::spawn(
            Spawn {
                id: 0,
                rows: inner.height,
                cols: inner.width,
                cwd: None,
                command: &[],
                socket: &self.socket,
                accounts: &self.accounts,
            },
            self.events.clone(),
        )?;
        self.panes.insert(0, first);
        self.ws = Workspace::new(0);
        self.workspace = 1;
        self.hidden.clear();
        self.next_id = 1;
        self.first_shell = Some(0);
        Ok(())
    }

    /// Brings back the layout saved before the server last died: every
    /// workspace, split and floating pane, each shell in its old directory,
    /// agents with their resume command typed in.
    pub(super) fn restore(&mut self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        let saved = match persist::load(&path) {
            Ok(Some(saved)) => saved,
            Ok(None) => return,
            Err(e) => {
                eprintln!("not restoring the session: {e:#}");
                return;
            }
        };
        self.carry_idle(&saved);
        self.accounts = saved.accounts.clone();
        self.by.clone_from(&saved.by);
        self.keeper = saved.keeper;
        self.unmarked = saved.unmarked;
        self.later.clone_from(&saved.later);
        if let Some(id) = &saved.id {
            self.session_id.clone_from(id);
        } else if let Err(e) = persist::adopt_legacy_scrollback(&path, &self.session_id) {
            // From before ids: its history under the name goes with the id
            // it has now.
            eprintln!("could not move the history to the session id: {e:#}");
        }

        let template = saved.template.clone();
        let resume_commands = self.config.resume_commands();
        // A template's agents ask for their account first, by agent, when
        // more than one is logged in (`ask_agent_account`).
        let ask_for = |command: &str| -> Option<String> {
            template.as_ref()?;
            let tool = command.split_whitespace().next()?;
            if !crate::account::TOOLS.contains(&tool) {
                return None;
            }
            let store = crate::account::Store::here().ok()?;
            let logged_in = store
                .of_tool(tool)
                .iter()
                .filter(|a| store.logged_in(a))
                .count();
            (logged_in > 1).then(|| tool.to_owned())
        };
        let mut asking: BTreeMap<String, Vec<(PaneId, String)>> = BTreeMap::new();
        let mut lost: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut workspaces = saved.workspaces;
        for ws in workspaces.values_mut() {
            for (id, rect) in ws.rects(self.body) {
                let mut spec = saved.panes.get(&id).cloned().unwrap_or_default();
                spec.command = spec
                    .command
                    .map(|c| self.config.expand_agents(&c, &imkr_path()));
                let cwd = spec.cwd.as_deref().map(crate::template::home_dir);
                let inner = pane_inner(rect);
                let before = persist::read_scrollback(&path, &self.session_id, id)
                    .filter(|text| !text.trim().is_empty())
                    .map_or_default(|text| restored_history(&text));
                let spawned = Pane::spawn_after(
                    Spawn {
                        id,
                        rows: inner.height,
                        cols: inner.width,
                        cwd: cwd.as_deref(),
                        command: &[],
                        socket: &self.socket,
                        accounts: &spec.accounts,
                    },
                    &before,
                    self.events.clone(),
                );
                match spawned {
                    Ok(mut pane) => {
                        pane.notes.clone_from(&spec.notes);
                        let resume = match self.config.resume {
                            config::Resume::Off => None,
                            _ => spec.resume_command(&resume_commands),
                        };
                        // An agent that cannot be picked up again is said,
                        // not dropped without a word: Codex had no
                        // session id before its hooks, and came back as a
                        // bare shell every time.
                        if resume.is_none()
                            && self.config.resume != config::Resume::Off
                            && let Some(agent) = &spec.agent
                        {
                            lost.push(format!("{agent} in pane {id}"));
                        }
                        // Brought back at boot, nobody is there to watch an
                        // agent start: shells only, and the agents
                        // when the first client comes. Dropped here,
                        // the next save knew only the shell and they were
                        // gone for good.
                        let resume = match (resume, &spec.agent) {
                            (Some(line), Some(agent)) if crate::boot::at_boot() => {
                                self.resume_later.insert(id, (agent.clone(), line));
                                None
                            }
                            (resume, _) => resume,
                        };
                        // A template's command always starts; a resume only
                        // with the user's Enter when they asked for that.
                        if resume.is_none()
                            && let Some(command) = &spec.command
                            && let Some(tool) = ask_for(command)
                        {
                            asking.entry(tool).or_default().push((id, command.clone()));
                        } else if let Some(command) = resume.clone().or(spec.command.clone()) {
                            let enter =
                                resume.is_none() || self.config.resume == config::Resume::Auto;
                            let line = if enter {
                                format!("{command}\r")
                            } else {
                                command
                            };
                            // Not into the new shell's rc file asking
                            // something first: at its prompt.
                            self.at_prompt.insert(id, super::ShellLine::written(line));
                        }
                        pane.session.clone_from(&spec.session);
                        pane.name.clone_from(&spec.name);
                        self.panes.insert(id, pane);
                    }
                    Err(e) => {
                        eprintln!("could not restore pane {id}: {e:#}");
                        failed.push(format!("pane {id} did not start: {e:#}"));
                        ws.remove(id);
                    }
                }
            }
        }
        let kept: Vec<PaneId> = self.panes.keys().copied().collect();
        persist::prune_scrollback(&path, &self.session_id, &kept);
        // Said where it is seen, not only in the log: a session whose panes
        // could not start came up as a bare shell, or as nothing at all.
        let failed = (!failed.is_empty()).then(|| failed.join(" — "));
        let mail = self.bring_back_mail();
        if !self.install(workspaces, saved.active) {
            self.flash = failed;
            return;
        }
        let mut asking = asking.into_iter().map(|(tool, panes)| AgentStart {
            tools: vec![tool],
            panes,
            keeper: None,
        });
        if let Some(first) = asking.next() {
            self.waiting_agents = asking.next();
            self.ask_agent_account(first);
        }
        let count = self.panes.len();
        let panes = if count == 1 { "pane" } else { "panes" };
        let mut flash = match template {
            Some(template) => format!("started {count} {panes} from template {template}"),
            None => format!("restored {count} {panes} from before the restart"),
        };
        if let Some(failed) = failed {
            flash = format!("{flash} — {failed}");
        }
        if let Some(mail) = mail {
            flash = format!("{flash} — {mail}");
        }
        if let Some(note) = not_resumed(&lost) {
            eprintln!("{note}");
            flash = format!("{flash} — {note}");
            if crate::boot::at_boot() {
                self.resume_note = Some(note);
            }
        }
        self.flash = Some(flash);
    }

    /// Starts the agents that came back at boot without them, now
    /// that someone is there to see them: only into panes whose shell
    /// still stands in front, and with the user's Enter where `resume` is
    /// `ask`.
    pub(super) fn resume_left_over(&mut self) {
        let waiting = std::mem::take(&mut self.resume_later);
        let mut started = 0;
        for (id, (_, line)) in waiting {
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            if !pane.shell_in_front() {
                continue;
            }
            let line = if self.config.resume == config::Resume::Auto {
                format!("{line}\r")
            } else {
                line
            };
            // A question its rc file asked at boot may still stand there.
            self.at_prompt.insert(id, super::ShellLine::written(line));
            started += 1;
        }
        let note = self.resume_note.take();
        let started = (started > 0).then(|| {
            let agents = if started == 1 { "agent" } else { "agents" };
            format!("{started} {agents} from before the restart picked up again")
        });
        let said: Vec<String> = started.into_iter().chain(note).collect();
        if !said.is_empty() {
            self.flash = Some(said.join(" — "));
        }
    }

    /// Shows `active` of `workspaces`, or the first if it is gone, and
    /// keeps the others hidden. False when no workspace has panes.
    pub(super) fn install(&mut self, mut workspaces: BTreeMap<u8, Workspace>, active: u8) -> bool {
        workspaces.retain(|_, ws| !ws.is_empty());
        self.next_id = self.panes.keys().max().map_or(0, |id| id + 1);
        let active = if workspaces.contains_key(&active) {
            Some(active)
        } else {
            workspaces.keys().next().copied()
        };
        let Some(active) = active else {
            return false;
        };
        self.ws = workspaces.remove(&active).expect("checked above");
        self.workspace = active;
        self.hidden = workspaces;
        true
    }

    /// How long this session's agents have been quiet, in seconds: 0 while
    /// one works, waits for the user or for a job in the background, `None`
    /// without agents.
    pub(super) fn quiet_for(&self) -> Option<u64> {
        let mut quiet: Option<u64> = None;
        for (state, since) in self.agents.values() {
            let secs = match state {
                AgentState::Working | AgentState::Blocked | AgentState::Background => 0,
                _ => since.elapsed().as_secs(),
            };
            quiet = Some(quiet.map_or(secs, |q| q.min(secs)));
        }
        quiet
    }

    /// Keeps since when the agents of `saved` were idle, see `carried`.
    fn carry_idle(&mut self, saved: &Saved) {
        self.carried = saved
            .panes
            .iter()
            .filter_map(|(&id, pane)| Some((id, pane.idle_since?)))
            .collect();
        self.carried_until = Some(Instant::now() + CARRIED_FOR);
    }

    /// Takes over from the server before `imkr update`: its panes with
    /// their processes and screens, its layout and its attached client.
    fn adopt(&mut self, handover: Handover) {
        self.screen = Rect::new(0, 0, handover.screen.0, handover.screen.1);
        self.focus_mode = handover.focus_mode;
        self.unseen.extend(handover.unseen.iter().copied());
        self.resume_later.extend(handover.resume_later.clone());
        self.resume_note.clone_from(&handover.resume_note);
        self.mail_log.extend(handover.mail_log.iter().cloned());
        self.pings.extend(handover.pings.iter().cloned());
        self.mailbox.extend(handover.mail.iter().cloned());
        self.mail_seq = self
            .mail_log
            .iter()
            .map(|n| n.seq)
            .chain(self.mailbox.iter().map(|m| m.seq))
            .max()
            .unwrap_or(0)
            .max(self.mail_seq);
        // A server from before knew only pane and text; those get a note
        // and a number here, so the message pane can follow them.
        if handover.mail.is_empty() {
            for (pane, text) in &handover.mailbox {
                self.post_mail(*pane, "", text, text);
            }
        }
        let saved = handover.saved;
        self.carry_idle(&saved);
        self.accounts = saved.accounts.clone();
        self.by.clone_from(&saved.by);
        self.keeper = saved.keeper;
        self.unmarked = saved.unmarked;
        self.later.clone_from(&saved.later);
        if let Some(id) = &saved.id {
            self.session_id.clone_from(id);
        }
        let mut handed = handover.panes;
        handed::keep_ids_free(handed.values().filter_map(|pane| pane.images.as_ref()));
        let mut workspaces = saved.workspaces;
        for ws in workspaces.values_mut() {
            for id in ws.panes() {
                let spec = saved.panes.get(&id).cloned().unwrap_or_default();
                match handed
                    .remove(&id)
                    .map(|p| (Pane::adopt(id, &p, self.events.clone()), p))
                {
                    Some((Ok(mut pane), from)) => {
                        pane.keep_session(spec.session, &from);
                        pane.name = spec.name;
                        pane.accounts = spec.accounts;
                        pane.notes = spec.notes;
                        self.panes.insert(id, pane);
                    }
                    Some((Err(e), _)) => {
                        eprintln!("update: could not take over pane {id}: {e:#}");
                        ws.remove(id);
                    }
                    None => ws.remove(id),
                }
            }
        }
        for (name, id, title) in handover.popups {
            let Some(rest) = handed.remove(&id) else {
                continue;
            };
            match Pane::adopt(id, &rest, self.events.clone()) {
                Ok(pane) => {
                    self.panes.insert(id, pane);
                    self.popups.insert(
                        name,
                        Popup {
                            pane: id,
                            title,
                            over: None,
                        },
                    );
                }
                Err(e) => eprintln!("update: could not take over popup {name}: {e:#}"),
            }
        }
        for typed in handover.typed {
            if let Some(pane) = self.panes.get(&typed.mail.pane) {
                let entered = super::Entered::handed_over(typed.mail, typed.speaks, pane.prompts);
                self.entered.push(entered);
            }
        }
        for id in handover.coming_back {
            self.coming_back.entry(id).or_default();
        }
        self.popup_full = handover.popup_full;
        if let Some((name, shown)) = handover.popup
            && self.popups.contains_key(&name)
        {
            self.popup = Some(name);
            self.popup_shown = shown;
        }
        // A pane without a place in the layout ends like a closed one.
        for (id, rest) in handed {
            if let Ok(pane) = Pane::adopt(id, &rest, self.events.clone()) {
                drop(pane);
            }
        }
        if !self.install(workspaces, saved.active) {
            return;
        }
        (_, self.body, self.sidebar) = self.areas(self.screen);
        let mut clients = handover.clients;
        // A server from before several clients hands over just one.
        if clients.is_empty()
            && let Some(fd) = handover.client
        {
            clients.push(upgrade::HandoverClient {
                fd,
                size: handover.screen,
                caps: handover.caps,
                workspace: 0,
            });
        }
        for handed in clients {
            let _ = upgrade::set_cloexec(handed.fd, true);
            // SAFETY: the server before handed this connection over.
            let stream = unsafe { UnixStream::from_raw_fd(handed.fd) };
            let id = self.next_client_id;
            if let Err(e) = self.connect(stream).and_then(|()| self.attach(id, false)) {
                eprintln!("update: could not keep a client: {e:#}");
                continue;
            }
            if let Some(client) = self.clients.iter_mut().find(|c| c.id == id) {
                client.caps = handed.caps;
                client.size = Rect::new(0, 0, handed.size.0, handed.size.1);
                if handed.workspace != 0 {
                    client.workspace = handed.workspace;
                }
            }
        }
        // Drawn afresh: the new terminal state knows nothing of what the
        // clients show.
        self.fit_screen(true);
        self.flash = Some(format!(
            "updated to imkr {}, {} panes kept",
            env!("CARGO_PKG_VERSION"),
            self.panes.len()
        ));
    }

    /// Waits until every connection has what it was sent, `LAST_WRITE` at
    /// most for all: the clients, then those that only asked something. One
    /// that shows a pane connects again. A client still behind is let go:
    /// the next binary, or the end, would cut a message in two.
    fn write_clients_out(&mut self) {
        let start = Instant::now();
        self.clients.retain(|client| {
            let left = LAST_WRITE.saturating_sub(start.elapsed());
            let written = client.outbox.drain(left);
            if !written {
                client.cut_off();
            }
            written
        });
        for (id, conn) in &self.conns {
            if !self.taps.contains_key(id) {
                conn.outbox
                    .drain(LAST_WRITE.saturating_sub(start.elapsed()));
            }
        }
    }

    /// Becomes the binary at `exe` with the session kept, see `upgrade`.
    /// Returns only if that fails, and tells connection `asked` why.
    fn upgrade(&mut self, exe: &std::path::Path, asked: ClientId) {
        let why = format!("update failed: {:#}", self.become_binary(exe));
        self.write_on();
        eprintln!("{why}");
        // Gone by now if it did not wait to hear of it.
        let _ = self.reply(asked, Err(why.clone()));
        self.flash = Some(why);
    }

    /// Hands everything over and becomes `exe`; returns why not.
    fn become_binary(&mut self, exe: &std::path::Path) -> anyhow::Error {
        // The next binary starts with nothing queued: the agents still
        // running are reported again, what ended is not.
        self.wabe.flush(crate::wabe::FLUSH);
        let mut panes = BTreeMap::new();
        for (&id, pane) in &mut self.panes {
            let Some(handed) = pane.handover() else {
                return anyhow::anyhow!("pane {id} cannot be handed over");
            };
            panes.insert(id, handed);
        }
        // Input a program has not read in `input::DRAIN` does not go along:
        // the next binary starts with empty queues.
        for (id, pane) in &self.panes {
            let left = pane.input_waiting();
            if left > 0 {
                eprintln!("update: pane {id} drops {left} bytes of input its program did not read");
            }
        }
        self.write_clients_out();
        let clients: Vec<_> = self
            .clients
            .iter()
            .map(|c| upgrade::HandoverClient {
                fd: c.stream.as_raw_fd(),
                size: (c.size.width, c.size.height),
                caps: c.caps.clone(),
                workspace: c.workspace,
            })
            .collect();
        self.hand_images(&mut panes);
        let mut handover = Handover {
            listener: self.listener,
            client: clients.first().map(|c| c.fd),
            screen: (self.screen.width, self.screen.height),
            caps: clients.first().map_or_default(|c| c.caps.clone()),
            clients,
            popups: self
                .popups
                .iter()
                .map(|(name, p)| (name.clone(), p.pane, p.title.clone()))
                .collect(),
            popup: self.popup.clone().map(|name| (name, self.popup_shown)),
            popup_full: self.popup_full,
            focus_mode: self.focus_mode,
            unseen: self.unseen.iter().copied().collect(),
            resume_later: self.resume_later.clone(),
            resume_note: self.resume_note.clone(),
            mailbox: self
                .mailbox
                .iter()
                .map(|m| (m.pane, m.text.clone()))
                .collect(),
            mail: self.mailbox.clone(),
            typed: self
                .typed_mail()
                .map(|entered| upgrade::TypedMail {
                    mail: entered.as_mail(),
                    speaks: entered.speaks
                        || self
                            .panes
                            .get(&entered.pane)
                            .is_some_and(super::mail::says_what_it_takes),
                })
                .collect(),
            coming_back: self.coming_back.keys().copied().collect(),
            mail_log: self.mail_log.clone(),
            pings: self.pings.clone(),
            saved: self.saved(),
            panes,
        };
        upgrade::exec(exe, &self.socket, &mut handover)
    }

    /// Adds the images to `panes`, which were all handed over: nothing
    /// reads them anymore.
    fn hand_images(&self, panes: &mut BTreeMap<PaneId, upgrade::HandoverPane>) {
        // Commands read in part are as large as the images they bring.
        let (room, dropped) = upgrade::shorten_begun(panes, handed::MOST);
        let mut handed: Vec<_> = panes
            .iter_mut()
            .filter_map(|(id, pane)| Some((id, self.panes.get(id)?.graphics.lock_ok(), pane)))
            .collect();
        let sources: Vec<_> = handed
            .iter()
            .map(|(id, graphics, pane)| handed::Source {
                graphics,
                history: pane.history_rows,
                broken_off: dropped.contains(*id),
            })
            .collect();
        let (images, left_out) = handed::hand_over(&sources, room);
        for ((.., pane), images) in handed.iter_mut().zip(images) {
            pane.images = Some(images);
        }
        if left_out > 0 {
            eprintln!("update: {left_out} images are too much to go along");
        }
    }

    /// Writes the panes' input again after an update that did not happen
    /// (`Pane::handover` stopped it).
    fn write_on(&mut self) {
        for (id, pane) in &mut self.panes {
            if let Err(e) = pane.read_on() {
                eprintln!("pane {id} cannot be written anymore: {e:#}");
            }
        }
    }

    /// The layout as `persist` saves it.
    pub(super) fn saved(&self) -> Saved {
        let mut workspaces = self.hidden.clone();
        workspaces.insert(self.workspace, self.ws.clone());
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        let panes = self
            .panes
            .iter()
            .filter(|(id, _)| !popups.contains(id))
            .map(|(&id, pane)| {
                let argv = pane.foreground_argv();
                let saved = SavedPane {
                    cwd: pane.cwd(),
                    // One waiting to be picked up again is still there.
                    agent: agent::agent_name(&argv)
                        .or_else(|| self.resume_later.get(&id).map(|(a, _)| a.clone())),
                    session: pane.session.clone(),
                    name: pane.name.clone(),
                    command: hosted_command(&argv).or_else(|| view_command(&argv)),
                    idle_since: self
                        .agents
                        .get(&id)
                        .filter(|(state, _)| *state == AgentState::Idle)
                        .map(|(_, since)| unix_now().saturating_sub(since.elapsed().as_secs())),
                    accounts: pane.accounts.clone(),
                    notes: pane.notes.clone(),
                };
                (id, saved)
            })
            .collect();
        let mut saved = Saved::new(self.workspace, workspaces, panes);
        saved.accounts = self.accounts.clone();
        saved.by.clone_from(&self.by);
        saved.keeper = self.keeper;
        saved.unmarked = self.unmarked;
        saved.later.clone_from(&self.later);
        saved.id = Some(self.session_id.clone());
        saved
    }

    /// Saves the layout when it changed, at most once a second.
    fn save_state(&mut self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        // Its panes are dying with it, a layout without them is not worth keeping.
        if crate::server::stopped() {
            return;
        }
        if self.last_save_at.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_save_at = Instant::now();

        let Ok(json) = persist::to_json(&self.saved()) else {
            return;
        };
        if json == self.last_saved {
            return;
        }
        match persist::write(&path, &json) {
            Ok(()) => self.last_saved = json,
            Err(e) => eprintln!("could not save the session: {e:#}"),
        }
    }

    /// Asks git and reads the file tree for the sidebar, only while a client
    /// is attached: nobody sees them otherwise, and `git status` in a big
    /// repository costs a few milliseconds of CPU every two seconds, in
    /// every detached session. The last state stays until then.
    fn refresh_shown(&mut self) {
        if self.clients.is_empty() {
            return;
        }
        self.refresh_git();
        self.refresh_files();
    }

    /// Keeps the history of every pane that wrote something since the last
    /// time, every `SCROLLBACK_EVERY` or `now`, for `restore`. Files of
    /// panes gone are left: at a shutdown the shells may die before the
    /// server, `restore` drops what it does not need.
    fn save_scrollback(&mut self, now: bool) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        if !now && self.last_scrollback_at.elapsed() < SCROLLBACK_EVERY {
            return;
        }
        self.last_scrollback_at = Instant::now();
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        for (&id, pane) in &self.panes {
            let written = self.scrollback_at.get(&id);
            if popups.contains(&id) || written.is_some_and(|&at| at >= pane.last_output()) {
                continue;
            }
            let text = pane.read(Some(SCROLLBACK_KEPT));
            match persist::write_scrollback(&path, &self.session_id, id, &text) {
                Ok(()) => {
                    self.scrollback_at.insert(id, Instant::now());
                }
                Err(e) => eprintln!("could not keep the history of pane {id}: {e:#}"),
            }
        }
    }

    fn event_loop(&mut self, rx: &Receiver<AppEvent>) {
        let mut last_upkeep: Option<Instant> = None;
        // Program output since the last upkeep.
        let mut busy = false;
        // Drawn at once for every client, not only for output.
        let mut at_once = true;
        let mut nothing_new = false;
        let (mut rendered, mut draw_by) = (Instant::now(), Instant::now());
        while !self.quit && !crate::server::stopped() {
            (_, self.body, self.sidebar) = self.areas(self.screen);
            self.sync_sizes();
            // What looks at agents, git and files, at most every UPKEEP:
            // a burst of output would run it a thousand times a second.
            if upkeep_due(last_upkeep, busy) {
                last_upkeep = Some(Instant::now());
                busy = false;
                self.type_when_ready();
                self.update_agents();
                self.check_hooks();
                self.refresh_shown();
                self.follow_omarchy();
                self.follow_sidebar_file();
                self.pass_on_alerts();
                if self.config.notifications == Notifications::System {
                    crate::desktop::send(self.desktop.drain(Instant::now()));
                } else {
                    self.desktop.discard_pending();
                }
                self.screen_use = crate::screen::grant();
                if *self.watched_hosts.lock_ok() != self.config.hosts {
                    self.watched_hosts.lock_ok().clone_from(&self.config.hosts);
                }
                self.save_state();
                self.save_scrollback(false);
            }
            self.track_focus();
            self.sync_graphics();
            self.receive_git();
            self.scroll_sidebar_to_selection();
            if self.config.renumber_windows {
                self.renumber_windows();
            }
            // A client that only confirmed image data changed nothing.
            if !std::mem::take(&mut nothing_new) || draw_by <= Instant::now() {
                self.render(std::mem::take(&mut at_once));
                rendered = Instant::now();
                // Until the next look around, or a frame held back is due.
                draw_by = rendered + self.held_frame_due_in().map_or(TICK, |due| due.min(TICK));
            }
            let wait = draw_by.saturating_duration_since(Instant::now());

            // Block for the next event, then take everything else that is
            // already queued, so a burst of output costs one redraw.
            let event = match self.mode {
                Mode::Repeat(until, _) => {
                    let left = until.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(left.min(wait)) {
                        Ok(event) => event,
                        Err(RecvTimeoutError::Timeout) => {
                            if left <= wait {
                                self.mode = Mode::Normal;
                                at_once = true;
                            }
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                // Wake up now and then to notice agents going quiet.
                _ => match rx.recv_timeout(wait) {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => {
                        if draw_by >= rendered + TICK {
                            last_upkeep = None;
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            };
            let taking = Instant::now();
            let mut input = is_input(&event, &self.clients);
            busy |= matches!(event, AppEvent::PtyOutput);
            nothing_new = confirms_images(&event);
            self.handle(event);
            // Output alone waits for the rest of the frame, so programs that
            // print fast are drawn at FRAME, not at every read; what the
            // user does is drawn right away.
            while let Some(event) = next_in_frame(rx, input, rendered, taking) {
                input |= is_input(&event, &self.clients);
                busy |= matches!(event, AppEvent::PtyOutput);
                nothing_new &= confirms_images(&event);
                self.handle(event);
            }
            if input {
                last_upkeep = None;
                at_once = true;
            }
            self.keep_mail_or_log();
            if let Some((exe, asked)) = self.upgrade_to.take() {
                self.upgrade(&exe, asked);
            }
        }
    }

    /// Gives every pty the size of the area inside its pane's border, but
    /// to those shown elsewhere: a tapped pane keeps the size of the
    /// terminal showing it, a held one that of the phones holding it until
    /// their lease runs out (and then gets the size the layout has then).
    fn sync_sizes(&mut self) {
        let now = Instant::now();
        for (id, pane) in &mut self.panes {
            if let Err(e) = pane.expire_holds(now) {
                eprintln!("failed to resize pane {id}: {e:#}");
            }
        }
        if let Some(id) = self.shown_popup() {
            let inner = pane_inner(self.popup_rect());
            if let Some(pane) = self.panes.get_mut(&id) {
                let _ = pane.lay_out(inner.height, inner.width);
            }
        }
        for (id, rect) in self.rects_of(&self.ws) {
            let inner = self.inner(rect);
            if let Some(pane) = self.panes.get_mut(&id).filter(|p| !p.tapped())
                && let Err(e) = pane.lay_out(inner.height, inner.width)
            {
                eprintln!("failed to resize pane {id}: {e:#}");
            }
        }
    }

    /// How long until a frame held back by `render` is due, if one is.
    fn held_frame_due_in(&self) -> Option<Duration> {
        let held = self.clients.iter().filter(|c| c.held);
        held.map(Client::frame_due_in).min()
    }

    /// Draws the screen for every attached client. A client that cannot be
    /// written to anymore is dropped. One on another machine is held back
    /// after program output until its next frame is due, but not `at_once`.
    pub(super) fn render(&mut self, at_once: bool) {
        if self.clients.is_empty() {
            return;
        }
        // Asked before taking the clients out, which makes them look detached.
        let graphics = self.graphics_enabled();
        self.attached = self.clients.len();
        self.origin = self.newest_origin();
        self.merge_plugins();
        let mut clients = std::mem::take(&mut self.clients);
        let due: HashSet<ClientId> = clients
            .iter_mut()
            .filter_map(|client| client.takes_frame(at_once).then_some(client.id))
            .collect();
        let images = self.images_now();
        // Also for those that get no frame now.
        for client in &mut clients {
            client.images.turn(graphics && client.caps.graphics);
            client.images.take_in(&images);
        }
        let before = clients.len();
        // The active client last, so its window is the one shown after.
        let back = self.workspace;
        clients.sort_by_key(|c| Some(c.id) == self.active);
        clients.retain_mut(|client| {
            if !due.contains(&client.id) {
                return true;
            }
            let drawn = self.draw_for(client, graphics.then_some(&images));
            if drawn.is_err() {
                client.cut_off();
            }
            drawn.is_ok()
        });
        self.view(back);
        let lost = clients.len() < before;
        self.clients = clients;
        if lost {
            self.fit_screen(false);
        }
    }

    /// Draws `client` its window. With `images`, images are shown: after the
    /// text, as much of them as may be on the way, see `send_images`.
    fn draw_for(&mut self, client: &mut Client, images: Option<&ImagesNow>) -> std::io::Result<()> {
        client.drawn_at = Some(Instant::now());
        client.workspace = self.view(client.workspace);
        self.sidebar_tab = client.sidebar_tab;
        if !std::mem::replace(&mut client.cleared, true) {
            let mut clear = b"\x1b[H\x1b[2J".to_vec();
            clear.extend(outside(client.size, self.screen));
            client.send(&ServerMsg::Output(clear))?;
        }
        self.image_notes.clear();
        if let Some(now) = images.filter(|_| client.caps.graphics) {
            let at = Instant::now();
            client.images.want(self.image_places(now), at);
            self.image_notes = client.images.notes(at);
        }
        self.take_leave_of(client);
        self.hidden_cursor.take();
        let mut drawn = client.terminal.draw(|frame| self.draw(frame)).map(drop);
        // Hidden before it moves, or it would be seen on the way.
        if let Some(at) = self.hidden_cursor.take() {
            drawn = drawn.and_then(|()| client.terminal.set_cursor_position(at));
        }
        client.leave = self.inbox_leave.take().filter(|_| self.inbox_in_view());
        drawn?;
        client.mark_leave()?;
        // The terminal window's title names the workspace and the pane.
        let title = self.window_title_text();
        if title != client.window_title {
            let clean: String = title.chars().filter(|c| !c.is_control()).collect();
            let osc = format!("\x1b]2;{clean}\x07").into_bytes();
            client.outbox.push_control(&ServerMsg::Output(osc))?;
            client.window_title = title;
        }
        client.send_images()
    }

    /// Shows window `n` for drawing or handling a client's input, when
    /// each client has its own; the window shown then. A window gone
    /// since leaves the current one.
    pub(super) fn view(&mut self, n: u8) -> u8 {
        if self.config.own_window_per_client && n != self.workspace && self.hidden.contains_key(&n)
        {
            self.show(n);
        }
        self.workspace
    }

    /// After handling anything: the client typing now sees what it made
    /// the current window, others keep theirs.
    pub(super) fn follow_active(&mut self) {
        let n = self.workspace;
        let all = !self.config.own_window_per_client;
        let active = self.active;
        for client in &mut self.clients {
            if all || Some(client.id) == active {
                client.workspace = n;
            }
            // The sidebar's tab is each terminal's own, always.
            if Some(client.id) == active {
                client.sidebar_tab = self.sidebar_tab;
            }
        }
    }

    /// Draws with the configured theme from now on. When it follows
    /// Omarchy, remembers which Omarchy theme that was.
    pub(super) fn apply_theme(&mut self) {
        agent::configure(&self.config.extra_agents, &self.config.question_phrases);
        sidebar::set_nerd_font(self.config.nerd_font);
        crate::pane::set_tmux_shim(if self.config.tmux_shim {
            crate::tmux::shim_dir().ok()
        } else {
            None
        });
        // Looked at before it is read: a switch in between shows later.
        self.followed.changed();
        theme::set(theme::load(&self.config.theme));
    }

    /// Writes or removes the unit that brings the sessions back at boot,
    /// as `revive_at_boot` says (`boot::sync`), and flashes what changed
    /// or what this machine lacks for it. Never in a test world: its unit
    /// would land in the real `~/.config/systemd`.
    pub(super) fn sync_boot(&mut self) {
        if cfg!(test) || crate::protocol::test_socket().is_some() {
            return;
        }
        let on = self.config.revive_at_boot;
        if let Some(told) = crate::boot::told(on, &crate::boot::sync(on)) {
            self.flash = Some(told);
        }
    }

    /// Picks up a theme switch on the desktop when following Omarchy.
    fn follow_omarchy(&mut self) {
        if self.config.theme == theme::FOLLOW && self.followed.changed() {
            self.apply_theme();
        }
    }

    /// Reads the config and the plugins again; the control bar says how
    /// that went.
    pub(super) fn reload_config(&mut self) {
        let (config, error) = Config::load();
        self.take_config(config, error);
    }

    /// Goes on with `config`, unless nothing in the file could be used: then
    /// the settings that apply stay.
    fn take_config(&mut self, config: Config, error: Option<String>) {
        if let (Some(why), None) = (&config.unread, &self.config.unread) {
            self.load_plugins();
            self.flash = Some(format!("config not reloaded, the settings stay: {why}"));
            return;
        }
        self.config = config;
        self.apply_theme();
        self.sync_boot();
        self.load_plugins();
        self.flash = Some(match (error, self.config.hook_problems()) {
            (Some(e), _) => crate::config::note(&e),
            (None, Some(problem)) => problem,
            (None, None) => "config reloaded".into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::protocol;

    /// #2077: reloading a file that cannot be read put every setting back
    /// to its default.
    #[test]
    fn a_config_that_cannot_be_used_does_not_replace_the_settings() {
        use crate::config::Config;
        let (mut app, _rx) = super::App::for_test();
        let before = app.config.clone();
        let unread = Config {
            unread: Some("could not read c.toml".into()),
            ..Config::default()
        };
        app.take_config(unread, Some("could not read c.toml".into()));
        assert_eq!(app.config, before);
        let flash = app.flash.clone().unwrap();
        assert!(flash.contains("could not read c.toml"), "{flash}");
    }

    /// An update, or the end, waits a moment for what the clients were
    /// sent. One that takes nothing is let go, the others stay.
    #[test]
    fn a_client_that_takes_nothing_is_let_go_before_an_update() {
        use std::os::unix::net::UnixStream;

        use crate::protocol::ServerMsg;
        let (mut app, _rx) = super::App::for_test();
        let (_stuck, first) = UnixStream::pair().unwrap();
        let (_reads, second) = UnixStream::pair().unwrap();
        for (id, stream) in [(1, first), (2, second)] {
            app.next_client_id = id;
            app.connect(stream).unwrap();
            app.attach(id, false).unwrap();
        }
        // More than a socket holds.
        let large = ServerMsg::Output(vec![b'x'; 2 << 20]);
        app.client_mut(1).unwrap().send(&large).unwrap();
        app.write_clients_out();
        let left: Vec<_> = app.clients.iter().map(|c| c.id).collect();
        assert_eq!(left, [2]);
    }

    /// A command too long to go along takes no room from the images of the
    /// other panes: it is dropped.
    #[test]
    fn a_command_that_is_dropped_leaves_the_room_to_the_images() {
        use crate::locks::Recover;

        let (mut app, _rx) = super::App::for_test();
        let mut handed = std::collections::BTreeMap::new();
        for id in [1, 2] {
            let mut pane = super::Pane::spawn(
                super::Spawn {
                    id,
                    rows: 12,
                    cols: 60,
                    cwd: None,
                    command: &["sleep".to_owned(), "60".to_owned()],
                    socket: std::path::Path::new("/nonexistent/imkr-test.sock"),
                    accounts: &std::collections::BTreeMap::default(),
                },
                app.events.clone(),
            )
            .unwrap();
            pane.graphics.lock_ok().enabled = true;
            pane.graphics.lock_ok().cell = (10, 20);
            handed.insert(id, pane.handover().unwrap());
            app.panes.insert(id, pane);
        }
        let image = b"a=T,f=24,s=10,v=20,i=1;AAAA";
        app.panes[&1].graphics.lock_ok().handle(image, (0, 0));
        let begun = b"a=t,f=24,s=10,v=20,i=2,m=1;AAAA";
        app.panes[&2].graphics.lock_ok().handle(begun, (0, 0));
        // 12 MiB of control characters, six times that in the file.
        let cut = handed.get_mut(&2).unwrap().cut.as_mut().unwrap();
        cut.graphics.feed(b"\x1b_G");
        cut.graphics.feed(&vec![1; 12 << 20]);
        app.hand_images(&mut handed);
        assert_eq!(handed[&2].cut.as_ref().unwrap().room(), 0);
        let known = |id| {
            let images = handed[&id].images.as_ref().unwrap();
            images.graphics(0, 0).known().len()
        };
        assert_eq!(known(1), 1, "the image of the other pane is gone");
        assert_eq!(known(2), 0, "an image that cannot be finished goes along");
    }

    /// A queue that never runs dry, as from a client whose input never
    /// ends, still lets the screen be drawn once `FRAME` is over.
    #[test]
    fn endless_input_still_lets_the_screen_be_drawn() {
        use super::{FRAME, next_in_frame};
        use crate::app::AppEvent;
        use std::time::Instant;
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..100 {
            tx.send(AppEvent::PtyOutput).unwrap();
        }
        let now = Instant::now();
        // Long after the last draw, as after a quiet spell: a burst is
        // still taken whole up to FRAME.
        let drawn = now.checked_sub(10 * FRAME).unwrap();
        assert!(next_in_frame(&rx, true, drawn, now).is_some());
        assert!(next_in_frame(&rx, false, drawn, now).is_some());
        let long_ago = now.checked_sub(FRAME).unwrap();
        assert!(next_in_frame(&rx, true, drawn, long_ago).is_none());
        assert!(next_in_frame(&rx, false, drawn, long_ago).is_none());
    }

    /// Another session asking for the pane list is no input: it neither
    /// runs the upkeep at once nor makes it run at the busy rate. A key is.
    #[test]
    fn a_pane_list_asked_from_elsewhere_is_no_input() {
        use super::{is_input, upkeep_due};
        use crate::app::AppEvent;
        use crate::protocol::{ClientMsg, Request};
        use std::time::{Duration, Instant};
        let (app, _rx) = super::App::for_test();
        let list = AppEvent::ClientMsg(7, ClientMsg::Request(Request::List));
        assert!(!is_input(&list, &app.clients));
        let conversation = Request::Conversation {
            pane: 0,
            query: crate::conversation::Query::default(),
        };
        let conversation = AppEvent::ClientMsg(7, ClientMsg::Request(conversation));
        assert!(!is_input(&conversation, &app.clients));
        let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(!is_input(&AppEvent::ClientConnected(a), &app.clients));
        assert!(!is_input(&AppEvent::ClientGone(7), &app.clients));
        assert!(!is_input(&AppEvent::PtyOutput, &app.clients));
        let key = AppEvent::ClientMsg(
            7,
            ClientMsg::Event(ratatui::crossterm::event::Event::FocusGained),
        );
        assert!(is_input(&key, &app.clients));
        assert!(is_input(
            &AppEvent::ClientMsg(7, ClientMsg::KillServer),
            &app.clients
        ));

        let ago = |ms| Instant::now().checked_sub(Duration::from_millis(ms));
        assert!(upkeep_due(None, false));
        assert!(upkeep_due(ago(150), true));
        assert!(!upkeep_due(ago(150), false));
        assert!(upkeep_due(ago(600), false));
    }

    /// A detached session asks git nothing: only a client sees what it
    /// says, in the sidebar.
    #[test]
    fn a_detached_session_asks_git_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let world = crate::testdir::root().join("detached-git");
        let _ = std::fs::remove_dir_all(&world);
        std::fs::create_dir_all(&world).unwrap();
        let git = world.join("git");
        let calls = world.join("calls");
        std::fs::write(
            &git,
            format!("#!/bin/sh\necho \"$@\" >> '{}'\n", calls.display()),
        )
        .unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (mut app, _rx) = super::App::for_test();
        app.git_job.program.clone_from(&git);
        app.sidebar = Some(ratatui::layout::Rect::new(0, 0, 30, 20));
        app.ws = crate::workspace::Workspace::new(1);
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        let command = ["sh".to_owned(), "-c".to_owned(), "exec sleep 60".to_owned()];
        let pane = crate::pane::Pane::spawn(
            crate::pane::Spawn {
                id: 1,
                rows: 12,
                cols: 60,
                cwd: Some(&world),
                command: &command,
                socket: std::path::Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
            },
            events,
        )
        .unwrap();
        app.panes.insert(1, pane);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.focused_cwd().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "the pane has no directory"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(app.clients.is_empty());
        app.refresh_shown();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let asked = std::fs::read_to_string(&calls).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&world);
        assert_eq!(asked, "", "git was asked while detached");
    }

    #[test]
    fn config_problems_show_in_the_control_bar_and_the_settings() {
        let (mut app, _rx) = super::App::for_test();
        app.show_config_problems(Some("c.toml:3: hosts: bad; default\nc.toml:4: x: y; z"));
        let note = "config: c.toml:3: hosts: bad; default (+1 more: imkr settings check)";
        assert_eq!(app.flash.as_deref(), Some(note));
        assert_eq!(app.config_note.as_deref(), Some(note));
        let (mut app, _rx) = super::App::for_test();
        app.show_config_problems(None);
        assert_eq!((app.flash, app.config_note), (None, None));
    }

    use super::{remote_change, to_bring_back};

    #[test]
    fn sessions_stopped_by_a_shutdown_come_back() {
        let session = |name: &str, dormant: Option<&str>| protocol::SessionInfo {
            name: name.into(),
            dormant: dormant.map(str::to_owned),
            ..Default::default()
        };
        let local = [
            session("api", None),
            // Went down first when the machine shut down.
            session("deckbox", Some("stopped")),
            // Ended on purpose: closed, in the hive `last`.
            session("old", Some("closed")),
            // Stopped long ago, not running before either.
            session("verwaltung", Some("stopped")),
        ];
        let before = ["deckbox".to_owned(), "imkr".to_owned(), "old".to_owned()];
        assert_eq!(
            to_bring_back("imkr", &local, &before),
            ["api", "deckbox", "imkr"]
        );
        // Once it was ended on purpose, its state is gone.
        assert_eq!(to_bring_back("imkr", &local[..1], &before), ["api", "imkr"]);
    }

    #[test]
    fn agents_elsewhere_alert_on_waiting_and_finishing_only() {
        let was = |s: &str| Some(s.to_owned());
        assert_eq!(
            remote_change(was("working").as_ref(), "blocked"),
            Some("needs you")
        );
        assert_eq!(
            remote_change(was("idle").as_ref(), "blocked"),
            Some("needs you")
        );
        assert_eq!(
            remote_change(was("working").as_ref(), "idle"),
            Some("is done")
        );
        assert_eq!(
            remote_change(was("blocked").as_ref(), "done"),
            Some("is done")
        );
        // Still waiting, just busy, or seen for the first time: quiet.
        assert_eq!(remote_change(was("blocked").as_ref(), "blocked"), None);
        assert_eq!(
            remote_change(was("working").as_ref(), "failed"),
            Some("stopped with an error")
        );
        assert_eq!(remote_change(was("failed").as_ref(), "failed"), None);
        assert_eq!(remote_change(was("idle").as_ref(), "working"), None);
        assert_eq!(remote_change(None, "blocked"), None);
    }

    /// A frame held back for a client that then falls behind: the main loop
    /// must not wake up for it again and again until the client reads.
    #[test]
    fn a_held_frame_does_not_spin_the_loop_while_its_client_is_behind() {
        use std::os::unix::net::UnixStream;
        use std::time::Duration;

        let (mut app, _rx) = super::App::for_test();
        let (_far_end, stream) = UnixStream::pair().unwrap();
        app.next_client_id = 1;
        app.connect(stream).unwrap();
        app.attach(1, false).unwrap();
        app.clients[0].caps.origin = Some(protocol::Origin::default());
        app.render(true);
        app.clients[0].stays_just_drawn();
        app.render(false);
        assert!(app.clients[0].held);
        // Something large that is no frame: a copied text, an image.
        app.active = Some(1);
        app.send_active(&vec![b'x'; 1 << 20]);
        app.clients[0].next_frame_is_due();
        app.render(false);
        assert_ne!(app.held_frame_due_in(), Some(Duration::ZERO));
    }
}
