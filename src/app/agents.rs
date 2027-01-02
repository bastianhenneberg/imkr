use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::thread;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::agent::{self, AgentState};
use crate::config::Notifications;
use crate::layout::{Axis, PaneId};
use crate::menu;
use crate::pane::{Pane, own_input_line, shows_working};
use crate::protocol::{self, RenameTarget, Request};

use super::{
    AgentStart, App, INBOX_LINES, Mode, Place, digit_char, imkr_path, input_standing, set_account,
    unix_now,
};

/// How long an agent its hooks called blocked is seen at rest (`at_rest`)
/// before its question is over. Claude Code 2.1.233 and Codex 0.175 hold a
/// dialog back while the user types; it came up to 1.7 s after the last key.
pub(super) const OVER_AFTER: Duration = Duration::from_millis(2500);

/// Whether nothing is open and nothing begun in `pane`: the input line of its
/// agent is in sight and empty, with no dialog, and no turn runs. Text in it
/// says nothing: an agent may hold its dialog back for that. Nor can it be told
/// of an agent whose dialogs imkr does not know.
fn at_rest(pane: &Pane) -> bool {
    let program = pane.program();
    let program = program.as_deref();
    let screen = pane.screen();
    let empty = if program == Some("codex") {
        !agent::codex_works(&screen)
            && input_standing(None, program, &screen).is_some_and(|line| line.is_empty())
    } else {
        own_input_line(&screen).is_some_and(|line| line.is_empty())
    };
    empty
        && agent::dialogs_known(program)
        && !agent::in_dialog(program, &screen)
        && !shows_working(&screen)
}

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
    /// Ends the questions that are over though no hook says so: Esc takes a
    /// dialog of Claude Code or Codex away, and nothing is told of it until the
    /// next prompt. Everything that shows or asks an agent's state goes by what
    /// its pane has as reported, so it is put right there.
    ///
    /// A dialog comes up after its hook, and late while somebody types. So the
    /// agent has to be `at_rest` for `OVER_AFTER` without a break, and nothing
    /// may have gone into its pane in that time.
    pub(super) fn end_questions(&mut self, now: Instant) {
        for pane in self.panes.values_mut() {
            if pane.reported != Some(AgentState::Blocked) || !at_rest(pane) {
                pane.rests_since = None;
                continue;
            }
            let seen = *pane.rests_since.get_or_insert(now);
            let since = pane.touched().map_or(seen, |touched| seen.max(touched));
            if now.saturating_duration_since(since) >= OVER_AFTER {
                pane.end_question();
            }
        }
    }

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
        self.end_questions(now);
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
pub(super) mod tests {
    use super::super::mail::mail_hold;
    use super::*;

    fn ago(millis: u64) -> Instant {
        Instant::now()
            .checked_sub(Duration::from_millis(millis))
            .unwrap()
    }

    /// An app with an agent in pane 7 that shows `screen` in `cols` columns,
    /// its hooks having said blocked. It runs as `program`, and keeps what is
    /// typed into it (`typed_into`).
    pub(in crate::app) fn blocked_at(program: &str, cols: u16, screen: &str) -> App {
        static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = crate::testdir::root().join(format!("agent-blocked-{made}"));
        std::fs::create_dir_all(&folder).unwrap();
        let agent = folder.join(program);
        std::os::unix::fs::symlink("/bin/sh", &agent).unwrap();
        let (rule, log) = ("─".repeat(40), folder.join("log"));
        // Its own name in front, which `cat` would not have.
        let run = format!(
            "cd '{}'; stty raw -echo; printf '{rule}\\r\\n❯ \\r\\n{rule}\\r\\n'; \
             exec '{}' -c ': > log; cat >> log; :'",
            folder.display(),
            agent.display()
        );
        let mut pane = super::super::tests::running(run, &log);
        let until = Instant::now() + Duration::from_secs(10);
        while pane.program().as_deref() != Some(program) {
            assert!(Instant::now() < until, "{program} never ran");
            thread::sleep(Duration::from_millis(10));
        }
        pane.resize(40, cols).unwrap();
        show(&pane, screen);
        let (mut app, _events) = App::for_test();
        app.ws = crate::workspace::Workspace::new(7);
        app.panes.insert(7, pane);
        hook(&mut app, program, AgentState::Blocked);
        app
    }

    /// Draws `screen` afresh, the cursor in the last input line there.
    pub(in crate::app) fn show(pane: &Pane, screen: &str) {
        let rows: Vec<&str> = screen.trim_end().lines().collect();
        let line = rows
            .iter()
            .rposition(|row| row.starts_with(['›', '❯']))
            .map_or(1, |row| row + 1);
        let hint = "Ask Codex to do anything";
        let rows = rows
            .join("\r\n")
            .replace(hint, &format!("\x1b[2m{hint}\x1b[22m"));
        pane.show(format!("\x1b[?2004h\x1b[2J\x1b[H{rows}\x1b[{line};3H").as_bytes());
    }

    pub(in crate::app) fn hook(app: &mut App, agent: &str, state: AgentState) {
        app.request(Request::Status {
            pane: 7,
            state: Some(state),
            session: None,
            transcript: None,
            reason: None,
            event: None,
            prompt: None,
            agent: Some(agent.into()),
            asks: None,
            turn: None,
        })
        .unwrap();
    }

    /// The state in the list: of `imkr agents`, the phone, other machines. The
    /// sidebar and the inbox have the same (`shown_state`).
    fn listed(app: &mut App) -> String {
        app.update_agents();
        let listed = app.list()[0]["state"].as_str().unwrap().to_owned();
        assert_eq!(app.shown_state(7).unwrap().name(), listed);
        listed
    }

    pub(in crate::app) fn input_line(written: &str) -> String {
        let line = "─".repeat(40);
        format!("● Interrupted\n\n{line}\n❯ {written}\n{line}\n  ? for shortcuts")
    }

    /// Looked at twice, the first time `millis` ago.
    fn listed_after(app: &mut App, millis: u64) -> String {
        app.panes.get_mut(&7).unwrap().rests_since = None;
        app.end_questions(ago(millis));
        listed(app)
    }

    /// Esc ends a question and no hook says so (#12321).
    #[test]
    fn a_question_ended_with_esc_is_over_in_every_list() {
        let interrupted = include_str!("../fixtures/codex-0.175.0/interrupted-200.txt");
        for (program, cols, screen) in [
            ("claude", 80, &*input_line("")),
            ("codex", 200, interrupted),
        ] {
            let mut app = blocked_at(program, cols, screen);
            assert_eq!(listed(&mut app), "blocked", "{program}: not at once");
            let held = |app: &App| mail_hold(false, false, false, app.agent_now(7), true);
            assert_eq!(held(&app), Some("asking something"), "{program}");
            assert_eq!(listed_after(&mut app, 2600), "idle", "{program}");
            assert_eq!(held(&app), None, "{program}");
            let why = app.panes[&7].explain()["why"].to_string();
            assert!(why.contains("no dialog is open"), "{program}: {why}");
            // The next question begins anew.
            hook(&mut app, program, AgentState::Blocked);
            assert_eq!(listed_after(&mut app, 2000), "blocked", "{program}");
        }
    }

    /// A dialog comes up after its hook, and later still while the user types.
    #[test]
    fn a_question_that_may_come_up_yet_is_not_over() {
        macro_rules! held {
            ($name:literal) => {
                include_str!(concat!("../fixtures/claude-2.1.358/held-", $name, ".txt"))
            };
        }
        let working = input_line("").replace("● Interrupted", "✢ Pondering… (6s · thinking)");
        for (program, cols, screen) in [
            ("claude", 120, held!("command")),
            ("claude", 120, held!("command-low")),
            // Emptied, and not yet drawn anew.
            ("claude", 120, &held!("question").replace("xxxxxxxxx", "")),
            ("claude", 120, held!("command-narrow")),
            ("claude", 120, held!("question")),
            ("claude", 120, held!("file")),
            (
                "claude",
                120,
                include_str!("../fixtures/claude-2.1.357/mcp-low.txt"),
            ),
            // Claude Code 2.1.233 shows nothing of a dialog it holds back.
            ("claude", 80, &*input_line("a line begun")),
            ("claude", 80, "no input line in sight"),
            ("aider", 80, &input_line("")),
            // Nor does Codex, whose turn runs on.
            (
                "codex",
                30,
                include_str!("../fixtures/codex-0.175.0/draft-30.txt"),
            ),
            (
                "codex",
                200,
                include_str!("../fixtures/codex-0.175.0/idle-draft-200.txt"),
            ),
            (
                "codex",
                200,
                include_str!("../fixtures/codex-0.175.0/pause-200.txt"),
            ),
        ] {
            let mut app = blocked_at(program, cols, screen);
            assert_eq!(
                listed_after(&mut app, 60_000),
                "blocked",
                "{program}: {screen}"
            );
        }
        // A dialog cut off so far that it looks like none, with an input line
        // drawn in the answer above it, or in the question of an MCP server.
        let cut = include_str!("../fixtures/claude-2.1.357/mcp-30x8.txt").trim_end();
        let line = "─".repeat(28);
        let drawn = format!("{line}\n❯ \n{line}");
        let indented: Vec<String> = drawn.lines().map(|row| format!("  {row}")).collect();
        for screen in [
            format!("{drawn}\n{cut}"),
            format!("{cut}\n{}", indented.join("\n")),
        ] {
            let mut app = blocked_at("claude", 30, &screen);
            assert_eq!(listed_after(&mut app, 60_000), "blocked", "{screen}");
        }
        // It works: the spinner says so, and with it gone the question is open.
        let mut app = blocked_at("claude", 80, &working);
        assert_eq!(listed_after(&mut app, 60_000), "working");
        show(&app.panes[&7], &input_line(""));
        assert_eq!(listed(&mut app), "blocked");
        // Deleted again: the dialog comes up a moment after the last key.
        let mut app = blocked_at("claude", 80, &input_line(""));
        app.panes.get_mut(&7).unwrap().write(b"\x7f").unwrap();
        assert_eq!(listed_after(&mut app, 60_000), "blocked");
        // What was seen in between ends the time too.
        let mut app = blocked_at("claude", 80, &input_line(""));
        app.end_questions(ago(60_000));
        show(&app.panes[&7], held!("command"));
        app.end_questions(ago(50_000));
        show(&app.panes[&7], &input_line(""));
        assert_eq!(listed(&mut app), "blocked");
    }

    /// The input line of Claude Code with the session's name in its upper end, and
    /// with a status line of the user's under it that draws lines too.
    #[test]
    fn a_name_and_a_status_line_do_not_hide_the_input_line() {
        macro_rules! real {
            ($name:literal) => {
                [
                    (
                        40,
                        include_str!(concat!("../fixtures/claude-", $name, "-40.txt")),
                    ),
                    (
                        110,
                        include_str!(concat!("../fixtures/claude-", $name, "-110.txt")),
                    ),
                ]
            };
        }
        let ended = [
            real!("2.1.358/named"),
            real!("2.1.358/named-long"),
            real!("2.1.358/renamed"),
            real!("2.1.358/status-line"),
            real!("2.1.358/status-prompt"),
            real!("2.1.358/named-status"),
            real!("2.1.233/named-long"),
            real!("2.1.233/named-status"),
        ];
        let agent = include_str!("../fixtures/claude-2.1.358/agent-40.txt");
        for (cols, screen) in ended.into_iter().flatten().chain([(40, agent)]) {
            let mut app = blocked_at("claude", cols, screen);
            assert_eq!(listed_after(&mut app, 60_000), "idle", "{screen}");
            app.panes.get_mut(&7).unwrap().takes_mail = false;
            assert_eq!(app.mail_waits_for(7), None, "{screen}");
            // What stands in it is read there, and not in the status line.
            let like_a_name = format!("{} ─", "x".repeat(usize::from(cols) - 4));
            let begun = screen.replace("\n❯\n", &format!("\n❯ begun\n  {like_a_name}\n  on\n"));
            assert_ne!(begun, screen);
            show(&app.panes[&7], &begun);
            let line = app.panes[&7].input_line();
            let typed = format!("begun\n{like_a_name}\non");
            assert_eq!(line, Some(typed), "{begun}");
            let mut app = blocked_at("claude", cols, &begun);
            assert_eq!(listed_after(&mut app, 60_000), "blocked", "{begun}");
        }
        // The name stands under a dialog, and is no end of an input line there.
        let cut = include_str!("../fixtures/claude-2.1.357/mcp-30x8.txt").trim_end();
        let named = format!("{} fix-auth ─", "─".repeat(19));
        let line = "─".repeat(30);
        for (cols, screen) in real!("2.1.358/named-asks").into_iter().chain([
            (30, &*format!("{cut}\n{named}")),
            (30, &format!("{named}\n❯ \n{line}\n{cut}\n{named}")),
        ]) {
            let mut app = blocked_at("claude", cols, screen);
            assert_eq!(listed_after(&mut app, 60_000), "blocked", "{screen}");
            hook(&mut app, "claude", AgentState::Idle);
            assert!(app.mail_waits_for(7).is_some(), "{screen}");
        }
    }

    /// Claude Code names a helper the user looks at where it names a session, and
    /// what is typed there goes to the helper.
    #[test]
    fn the_line_to_a_helper_is_not_the_agents_own() {
        let hint = "Message @general-purpose…";
        for (cols, screen) in [
            (
                40,
                include_str!("../fixtures/claude-2.1.358/helper-view-40.txt"),
            ),
            (
                110,
                include_str!("../fixtures/claude-2.1.358/helper-view-110.txt"),
            ),
            (
                40,
                include_str!("../fixtures/claude-2.1.358/helper-view-begun-40.txt"),
            ),
            (
                110,
                include_str!("../fixtures/claude-2.1.358/helper-view-begun-110.txt"),
            ),
            (
                40,
                include_str!("../fixtures/claude-2.1.233/helper-view-40.txt"),
            ),
            (
                110,
                include_str!("../fixtures/claude-2.1.233/helper-view-110.txt"),
            ),
            // Its list not there any more.
            (
                40,
                &format!("{} slow ─\n❯ {hint}\n{}", "─".repeat(33), "─".repeat(40)),
            ),
        ] {
            let screen = screen.replace(hint, &format!("\x1b[2m{hint}\x1b[22m"));
            let mut app = blocked_at("claude", cols, &screen);
            assert_eq!(listed_after(&mut app, 60_000), "blocked", "{screen}");
            hook(&mut app, "claude", AgentState::Idle);
            app.panes.get_mut(&7).unwrap().takes_mail = false;
            app.update_agents();
            assert!(app.mail_waits_for(7).is_some(), "{screen}");
            // `imkr send` asks for it here.
            assert_eq!(app.panes[&7].input_line(), None, "{screen}");
        }
    }

    /// More helpers than the list of Claude Code shows: it says so behind `main`.
    #[test]
    fn the_line_to_one_of_many_helpers_is_not_the_agents_own() {
        let many = include_str!("../fixtures/claude-2.1.233/helper-view-many-40.txt");
        assert!(many.contains("◯ main ") && many.contains(" more"));
        let app = blocked_at("claude", 42, many);
        assert_eq!(app.panes[&7].input_line(), None, "{many}");
        // However narrow the pane is.
        let narrow = many.replace(&" ".repeat(24), " ");
        assert!(narrow.contains("◯ main ↑ 2 more"));
        let app = blocked_at("claude", 42, &narrow);
        assert_eq!(app.panes[&7].input_line(), None, "{narrow}");
        // A status line of the user's begins like that.
        let own = many.replace("↑ 2 more", "· opus");
        let app = blocked_at("claude", 42, &own);
        assert_eq!(app.panes[&7].input_line().as_deref(), Some(""), "{own}");
    }

    /// Two helper agents ask, and the agent itself stops or goes on meanwhile.
    #[test]
    fn a_question_on_the_screen_is_open_whatever_the_hooks_said_after_it() {
        let asks = |command: &str| {
            let asks = serde_json::json!({"hook_event_name": "PermissionRequest",
                "tool_name": "Bash", "tool_input": {"command": command}});
            crate::conversation::Asks::of_hook(&asks).unwrap()
        };
        let helpers = include_str!("../fixtures/claude-2.1.357/helpers.txt");
        let held = include_str!("../fixtures/claude-2.1.358/held-command.txt");
        // Not to be matched with what its hook told: no lines around the
        // command in 2.1.233, and no command at all.
        let plain = include_str!("../fixtures/claude-2.1.233/helper-narrow.txt");
        let file = include_str!("../fixtures/claude-2.1.357/overwrite.txt");
        for (screen, command) in [
            (helpers, "touch sub-one.txt"),
            (held, "touch made-laterun"),
            (plain, "touch h2"),
            (file, "touch something-else"),
        ] {
            for after in [AgentState::Idle, AgentState::Working] {
                let mut app = blocked_at("claude", 120, screen);
                app.panes.get_mut(&7).unwrap().asked = vec![asks(command)];
                hook(&mut app, "claude", after);
                assert_eq!(listed(&mut app), "blocked", "{after:?}: {screen}");
                // Answered: the hooks count again.
                show(&app.panes[&7], &input_line(""));
                assert_eq!(listed(&mut app), after.name());
                // A menu the user opens is no question of the agent.
                let menu = include_str!("../fixtures/claude-2.1.357/model.txt");
                show(&app.panes[&7], menu);
                assert_eq!(listed(&mut app), after.name());
            }
        }
    }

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
