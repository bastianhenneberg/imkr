use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::thread;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::agent::{self, AgentState};
use crate::config::Notifications;
use crate::layout::{Axis, PaneId};
use crate::menu;
use crate::protocol::{self, RenameTarget, Request};

use super::{
    AgentStart, App, INBOX_LINES, Mode, Place, digit_char, imkr_path, set_account, unix_now,
};

/// Whether an agent that was `was` and is `now` has finished: quiet after
/// work. One that waited for a job in the background finishes only when
/// the job ended without a turn after it; stopping to wait is no finish.
/// (Whether it had a turn at all, `App::no_turn_yet`, is the caller's.)
fn finishes(was: Option<AgentState>, now: AgentState) -> bool {
    now == AgentState::Idle
        && matches!(
            was,
            Some(AgentState::Working | AgentState::Blocked | AgentState::Background)
        )
}

fn on_path(program: &str) -> bool {
    std::process::Command::new("sh")
        .args(["-c", "command -v \"$0\" >/dev/null", program])
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

impl App {
    /// See `Request::CodexTurn`.
    pub(super) fn codex_turn(
        &mut self,
        sessions: &[String],
        turn: Option<&str>,
        prompt: Option<&str>,
        terminals: &[protocol::CodexTerminal],
    ) -> serde_json::Value {
        if let (Some(turn), Some(_)) = (turn, prompt) {
            for pane in self.panes.values_mut() {
                for session in sessions {
                    pane.codex.another_began(session, turn);
                }
            }
        }
        let (mut own, mut sent) = (Vec::new(), Vec::new());
        for (id, pane) in &self.panes {
            let Some(group) = pane.foreground_pid() else {
                continue;
            };
            let listed = terminals.iter().find(|t| t.group == group);
            // Without a session the asking one goes by its Codex, in front here.
            if sessions.is_empty() && listed.is_none() {
                continue;
            }
            if pane.codex.is_own(group, sessions, turn) {
                own.push(id);
            } else if let Some(prompt) = prompt
                && let Some(terminal) = listed
                && pane.codex.has_sent(group, prompt, terminal.given)
            {
                sent.push(id);
            }
        }
        serde_json::json!({ "own": own, "sent": sent, "name": protocol::session_name() })
    }

    pub(super) fn update_agents(&mut self) {
        self.finish_switches();
        self.check_resumed();
        self.check_used_up();
        self.check_near_limit();
        for pane in self.panes.values_mut() {
            pane.refresh_meta();
            pane.forget_closed_codex();
        }
        self.name_accounts();
        self.watch_logins();
        self.report_to_wabe();
        let now = Instant::now();
        if self.carried_until.is_some_and(|until| now > until) {
            self.carried.clear();
            self.carried_until = None;
        }
        let mut seen = HashMap::new();
        for (&id, pane) in &self.panes {
            let Some(state) = pane.agent_state() else {
                continue;
            };
            let since = match self.agents.get(&id) {
                Some(&(old, since)) if old == state => since,
                // Idle before an update or restart: since then.
                _ if state == AgentState::Idle
                    && let Some(at) = self.carried.remove(&id) =>
                {
                    now.checked_sub(Duration::from_secs(unix_now().saturating_sub(at)))
                        .unwrap_or(now)
                }
                _ => now,
            };
            seen.insert(id, (state, since));
        }
        for (id, pane) in &mut self.panes {
            let working = seen.get(id).is_some_and(|(s, _)| *s == AgentState::Working);
            pane.codex.expire(working, unix_now());
        }
        self.watch_input_lines(now);
        if self.config.notifications == Notifications::System {
            let live: HashSet<_> = self
                .panes
                .keys()
                .map(|&pane| crate::desktop::Source {
                    host: String::new(),
                    session: protocol::session_name(),
                    pane,
                })
                .collect();
            self.desktop.retain_sources("", &live);
            for source in live {
                if !seen.contains_key(&source.pane) {
                    self.desktop.observe(source, "absent", String::new());
                }
            }
        }
        for (&id, &(state, _)) in &seen {
            let was = self.agents.get(&id).map(|(s, _)| *s);
            let finished = finishes(was, state) && !self.no_turn_yet(id);
            let kept = match state {
                AgentState::Idle if finished => Some(AgentState::Done),
                AgentState::Working | AgentState::Blocked | AgentState::Failed
                    if was != Some(state) =>
                {
                    Some(state)
                }
                _ => None,
            };
            if kept == Some(AgentState::Done) && self.config.checkpoints {
                self.checkpoint(id);
            }
            if let Some(kept) = kept {
                self.activity.push_back((unix_now(), id, kept));
                if self.activity.len() > 500 {
                    self.activity.pop_front();
                }
            }
            // Nobody looks at anything while detached.
            let in_view = !self.clients.is_empty() && self.ws.contains(id) && self.ws.focus == id;
            if self.config.notifications == Notifications::System {
                let pane = &self.panes[&id];
                let word = match state {
                    AgentState::Blocked => "blocked",
                    AgentState::Failed => "failed",
                    // Not done yet: it goes on when its job ends.
                    AgentState::Working | AgentState::Background => "working",
                    _ => "idle",
                };
                let fingerprint = match state {
                    AgentState::Blocked => crate::desktop::question_identity(&agent::tail(
                        pane.screen().screen(),
                        INBOX_LINES,
                    )),
                    AgentState::Failed => pane.failure_reason().to_owned(),
                    _ => String::new(),
                };
                let changed = self.desktop.observe(
                    crate::desktop::Source {
                        host: String::new(),
                        session: protocol::session_name(),
                        pane: id,
                    },
                    word,
                    fingerprint,
                );
                if changed && state == AgentState::Blocked && !in_view {
                    self.notify_desktop(id, "blocked", "needs you");
                }
                if changed && state == AgentState::Failed {
                    let what = format!("stopped: {}", self.panes[&id].failure_reason());
                    self.notify_desktop(id, "failed", &what);
                }
            }
            if finished && !in_view {
                self.unseen.insert(id);
                self.notify(id, "done", "is done");
            }
            if state == AgentState::Blocked && was != Some(AgentState::Blocked) && !in_view {
                self.flash = Some(format!("pane {id} needs you · ^B a"));
                self.broadcast(b"\x07");
                self.notify(id, "blocked", "needs you");
            }
            // Said even in view: it looked busy, and the user waits for it.
            if state == AgentState::Failed && was != Some(AgentState::Failed) {
                let reason = self
                    .panes
                    .get(&id)
                    .map_or_else(|| "error".to_owned(), |p| p.failure_reason().to_owned());
                self.flash = Some(format!("pane {id} stopped: {reason} · ^B a"));
                self.broadcast(b"\x07");
                self.notify(id, "failed", &format!("stopped: {reason}"));
            }
        }
        // Last, after the state messages: a limit makes an agent fail,
        // and "stopped: limit reached" must not cover the line that says
        // which account it goes on in. Also where `Ctrl+B s C` waits for
        // its numbers, with no limit anywhere.
        self.decide_accounts();
        self.unseen.retain(|id| seen.contains_key(id));
        self.tell_taps(&seen);
        self.check_entered();
        self.digest_pings();
        self.watch_coming_back();
        self.mirror_keeper();
        self.deliver_mail();
        self.tell_keeper(&seen);
        if !self.clients.is_empty() {
            self.unseen.remove(&self.ws.focus);
        }
        self.agents = seen;
        // By the states just seen: a request may have come since the last look.
        self.check_approvals();
    }

    /// `Ctrl+B k`: a new window with an agent. With more than one account
    /// logged in, asks which one; with one, starts it right away.
    pub(super) fn new_agent(&mut self) {
        let tools: Vec<String> = crate::account::TOOLS
            .iter()
            .filter(|tool| on_path(tool))
            .map(|tool| (*tool).to_owned())
            .collect();
        if tools.is_empty() {
            self.flash = Some("neither claude nor codex is installed here".into());
            return;
        }
        self.ask_agent_account(AgentStart {
            tools,
            panes: Vec::new(),
            keeper: None,
        });
    }

    /// Asks which account `start` begins in (`Mode::AgentAccount`), with
    /// the default of its first agent selected; with only one account
    /// logged in, starts in it without asking.
    pub(super) fn ask_agent_account(&mut self, start: AgentStart) {
        self.agent_start = Some(start);
        let (accounts, _) = self.agent_start_items();
        let Ok(store) = crate::account::Store::here() else {
            self.agent_start = None;
            return;
        };
        let usable: Vec<usize> = (0..accounts.len())
            .filter(|&i| store.logged_in(&accounts[i]))
            .collect();
        if let [only] = usable.as_slice() {
            let account = accounts[*only].clone();
            self.start_agent(&account);
            return;
        }
        let tool = self.agent_start.as_ref().map(|s| s.tools[0].clone());
        let default = tool.as_deref().map(|tool| store.default_of(tool));
        let selected = accounts
            .iter()
            .position(|a| Some(&a.tool) == tool.as_ref() && Some(&a.name) == default.as_ref())
            .unwrap_or(0);
        self.mode = Mode::AgentAccount(selected);
    }

    /// The accounts a waiting agent can start in, by agent: logged in ones
    /// as they are, the others with why not.
    pub(super) fn agent_start_items(&self) -> (Vec<crate::account::Account>, Vec<menu::MenuItem>) {
        let (Some(start), Ok(store)) = (&self.agent_start, crate::account::Store::here()) else {
            return (Vec::new(), Vec::new());
        };
        let mut accounts = Vec::new();
        let mut items = Vec::new();
        for tool in &start.tools {
            let default = store.default_of(tool);
            for account in store.listed(tool) {
                let mut hint = match (&account.url, store.identity(&account)) {
                    (None, Some(who)) => who.shown,
                    (None, None) if account.is_standard() => format!("~/.{tool}"),
                    _ => account.kind(),
                };
                if store.login_dead(&account) {
                    hint.push_str(" · logged out");
                } else if !store.logged_in(&account) {
                    hint.push_str(" · not logged in");
                }
                if let Some(ends) = crate::login::login_ends_soon(&store, &account) {
                    let when = crate::usage::reset_label(ends, crate::persist::now());
                    let _ = write!(hint, " · login ends {when}");
                }
                if let Some(until) = store.used_up_until(&account) {
                    let _ = write!(hint, " · used up until {until}");
                }
                let name = store.label(&account);
                items.push(menu::MenuItem {
                    key: digit_char((items.len() + 1) % 10),
                    title: format!(
                        "{name}{}",
                        if account.name == default {
                            " (standard)"
                        } else {
                            ""
                        }
                    ),
                    hint,
                    danger: false,
                    apart: false,
                    color: None,
                    group: Some(tool.clone()),
                    marks: Vec::new(),
                });
                accounts.push(account);
            }
        }
        (accounts, items)
    }

    /// The account choice for a waiting agent: Enter or its number starts
    /// it there; Esc drops a new window's, and starts a template's as the
    /// template says, in the default account.
    pub(super) fn agent_account_key(&mut self, key: KeyEvent, selected: usize) {
        let (accounts, _) = self.agent_start_items();
        let count = accounts.len().max(1);
        let selected = selected.min(count - 1);
        let chosen = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                if let Some(start) = self.agent_start.take() {
                    for (id, command) in start.panes {
                        let _ = self.type_into(id, &command, true);
                    }
                }
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::AgentAccount((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::AgentAccount((selected + 1) % count);
                return;
            }
            // This pane or a new window, for a new agent; until imkr ends.
            KeyCode::Char('p') => {
                if self
                    .agent_start
                    .as_ref()
                    .is_some_and(|s| s.panes.is_empty() && s.keeper.is_none())
                {
                    let other = if self.agent_in_pane() {
                        "window"
                    } else {
                        "pane"
                    };
                    self.config.new_agent_in = other.into();
                }
                return;
            }
            KeyCode::Enter => accounts.get(selected).cloned(),
            KeyCode::Char(c) => c
                .to_digit(10)
                .and_then(|d| accounts.get((d as usize + 9) % 10).cloned()),
            _ => None,
        };
        if let Some(account) = chosen {
            self.mode = Mode::Normal;
            self.start_agent(&account);
        }
    }

    /// Starts the waiting agent in `account`: in a new window named after
    /// it, or in the template's panes of that agent. Typed into the shell
    /// as `imkr account run`, like a switch, so the pane notes the account.
    fn start_agent(&mut self, account: &crate::account::Account) {
        let Some(start) = self.agent_start.take() else {
            return;
        };
        if let Some((place, dir)) = start.keeper {
            self.launch_keeper(place, dir, Some(account));
            return;
        }
        let tool = account.tool.clone();
        let mut panes = start.panes;
        if panes.is_empty()
            && self.agent_in_pane()
            && let Some(id) = self.pane_for_agent()
        {
            panes.push((id, self.config.agent_command(&tool)));
        }
        if panes.is_empty() {
            let Some(n) = self.free_workspace() else {
                self.flash = Some("all 9 windows are in use".into());
                return;
            };
            self.switch_workspace(n);
            if self.workspace != n {
                return;
            }
            let _ = self.rename(RenameTarget::Workspace(n), Some(tool.clone()));
            panes.push((self.ws.focus, self.config.agent_command(&tool)));
        }
        for (id, command) in panes {
            if let Some(pane) = self.panes.get_mut(&id) {
                set_account(&mut pane.accounts, &tool, &account.name);
            }
            let line = format!(
                "{} account run {} -- {command}",
                crate::client::sh_quote(&imkr_path()),
                crate::client::sh_quote(&format!("{tool}:{}", account.name)),
            );
            let _ = self.type_into(id, &line, true);
        }
        self.flash = Some(format!(
            "{tool} starts in account {}",
            crate::account::Store::here().map_or_else(
                |_| account.name.clone(),
                |store| crate::account::shown(&store, account)
            )
        ));
        // A template with another agent waiting: its account next.
        if let Some(rest) = self.waiting_agents.take() {
            self.ask_agent_account(rest);
        }
    }

    /// Starts keeper session `place` in `dir`: on this machine in
    /// the account chosen like for `Ctrl+B k` when more than one is logged
    /// in, elsewhere in the default one there.
    pub(super) fn start_keeper(&mut self, place: Place, dir: &str) {
        let tool = self.config.default_agent.clone();
        if place.host.is_some() || !crate::account::TOOLS.contains(&tool.as_str()) {
            self.launch_keeper(place, dir.to_owned(), None);
            return;
        }
        self.ask_agent_account(AgentStart {
            tools: vec![tool],
            panes: Vec::new(),
            keeper: Some((place, dir.to_owned())),
        });
    }

    /// Runs `imkr keeper` for `place` in the background, which starts the
    /// agent, waits until it is ready and gives it the skill; then goes
    /// there. An agent that asks something first is the user's to answer:
    /// it goes there, too.
    fn launch_keeper(
        &mut self,
        place: Place,
        dir: String,
        account: Option<&crate::account::Account>,
    ) {
        let mut args: Vec<String> = Vec::new();
        if let Some(host) = &place.host {
            args.extend(["--host".into(), host.clone()]);
        }
        args.extend(["keeper".into(), place.name.clone(), "--dir".into(), dir]);
        if let Some(account) = account {
            args.extend([
                "--account".into(),
                format!("{}:{}", account.tool, account.name),
            ]);
        }
        let target = match &place.host {
            Some(host) => format!("{host}:{}", place.name),
            None => place.name.clone(),
        };
        self.flash = Some(format!(
            "{} keeper {target} starts, its agent getting ready …",
            crate::keeper::MARK
        ));
        let socket = self.socket.clone();
        thread::spawn(move || {
            let out = std::process::Command::new(imkr_path())
                .args(&args)
                .env_remove("IMKR_PANE")
                .stdin(std::process::Stdio::null())
                .output();
            let (go, text) = match out {
                Ok(out) if out.status.success() => (true, None),
                Ok(out) => {
                    let error = String::from_utf8_lossy(&out.stderr)
                        .trim()
                        .trim_start_matches("Error: ")
                        .replace('\n', " · ");
                    (error.contains("waiting for an answer"), Some(error))
                }
                Err(e) => (false, Some(format!("imkr keeper did not run: {e}"))),
            };
            if go {
                let _ = crate::client::request_at(&socket, Request::Go { target });
            }
            if let Some(text) = text {
                let _ = crate::client::request_at(&socket, Request::Flash { text });
            }
        });
    }

    /// Whether `Ctrl+B k` starts in the focused pane, see
    /// `Config::new_agent_in`.
    pub(super) fn agent_in_pane(&self) -> bool {
        self.config.new_agent_in != "window"
    }

    /// The pane a new agent starts in, in this window: the focused one
    /// when its shell waits for a command, else a new one beside it.
    /// `None` when there is no room, or a popup is shown.
    fn pane_for_agent(&mut self) -> Option<PaneId> {
        if self.shown_popup().is_some() {
            return None;
        }
        let focus = self.ws.focus;
        let pane = self.panes.get(&focus)?;
        let argv = pane.foreground_argv();
        if !argv.is_empty() && agent::is_shell(&argv) && agent::agent_name(&argv).is_none() {
            return Some(focus);
        }
        self.split(Axis::Row);
        (self.ws.focus != focus).then_some(self.ws.focus)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool server of a Codex names no session: another Codex's turn, of
    /// another account say, is not taken for its own.
    #[test]
    fn without_a_session_only_the_asking_codex_is_found() {
        let (mut app, _rx) = App::for_test();
        let log = crate::testdir::root().join("asking-codex.log");
        let mut pane = super::super::tests::stand_in("❯ ", &log);
        pane.begin_codex_turn("S", "T", "go on");
        let group = pane.foreground_pid().unwrap();
        app.panes.insert(7, pane);
        let mut own = |sessions: &[String], group| {
            let terminal = protocol::CodexTerminal {
                group,
                given: false,
            };
            app.codex_turn(sessions, None, None, &[terminal])["own"].clone()
        };
        assert_eq!(own(&[], group), serde_json::json!([7]));
        assert_eq!(own(&[], group + 1), serde_json::json!([]));
        // In the sandbox no terminal can be seen: the session is enough.
        assert_eq!(own(&["S".to_owned()], group + 1), serde_json::json!([7]));
    }

    /// An agent that stops to wait for a job in the background is not
    /// done (Bug #1804: it showed green while its tests still ran); it is
    /// done when the job ended and it went quiet, and not before.
    #[test]
    fn waiting_in_the_background_is_no_finish() {
        use AgentState::{Background, Blocked, Done, Failed, Idle, Working};
        assert!(!finishes(Some(Working), Background));
        assert!(finishes(Some(Background), Idle));
        assert!(!finishes(Some(Background), Working));
        assert!(finishes(Some(Working), Idle));
        assert!(finishes(Some(Blocked), Idle));
        for was in [None, Some(Idle), Some(Done), Some(Failed)] {
            assert!(!finishes(was, Idle), "{was:?}");
        }
    }
}
