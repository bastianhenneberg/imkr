use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::agent::{self, AgentState};
use crate::config::Config;
use crate::layout::PaneId;
use crate::menu;
use crate::persist;
use crate::protocol::{self, Reply, Request};

use super::{
    AccountChoice, App, Mode, Switch, Throw, Unsent, Wait, digit_char, imkr_path, set_account,
};

/// How often panes' frames look up which account their agent runs in.
const ACCOUNTS_EVERY: Duration = Duration::from_secs(10);

/// How often the logins are looked at, see `watch_logins`.
const LOGINS_EVERY: Duration = Duration::from_mins(30);

/// How many of the last lines of an agent's screen say whether its
/// account is used up.
const USED_UP_LINES: usize = 8;

/// After noticing a used up account, how long its message on the screen
/// does not count again.
const USED_UP_QUIET: Duration = Duration::from_secs(600);

/// How long `switch_account` waits for an agent to end before it says so.
pub(super) const SWITCH_WAIT: Duration = Duration::from_secs(15);

/// How long it keeps waiting after that: an end hook that took more
/// than five minutes was measured, and giving up after 15 s left the pane
/// in a shell with nothing started.
const SWITCH_GIVE_UP: Duration = Duration::from_mins(10);

/// Whether a switch waits for something unsent, as a decision of its own
/// so it can be read and tested without a running pane — like
/// `mail_hold`. Waiting for ever would be a standstill nobody sees, and
/// an agent at its limit never takes the line, so the wait has a cap.
fn switch_waits_for(unsent: Option<Unsent>, waited: Duration) -> Wait {
    match unsent {
        None => Wait::No,
        Some(what) if waited < UNSENT_WAIT => Wait::Yes(what),
        Some(what) => Wait::GiveUp(what),
    }
}

/// How long the automatic fallback waits for an unsent line to be taken
/// before it switches anyway. The agent is at its limit, so it will
/// hardly take it — the wait is mostly for a line a human just began.
pub(super) const UNSENT_WAIT: Duration = Duration::from_secs(60);

/// Codex resume can restore a session's old workspace. Make the selected
/// process directory explicit to Codex too, while retaining configured policy.
fn account_start_command(config: &Config, tool: &str) -> String {
    let command = config.agent_command(tool);
    if tool == "codex" {
        format!("{command} --cd \"$PWD\"")
    } else {
        command
    }
}

/// A conversation belongs to its tool. Only an account change within
/// that tool may resume it; changing tools uses the configured fresh start.
fn account_switch_line(
    imkr: &str,
    config: &Config,
    account: &crate::account::Account,
    same_tool: bool,
    session: Option<&str>,
) -> String {
    let mut command = vec![
        imkr.to_owned(),
        "account".to_owned(),
        "run".to_owned(),
        format!("{}:{}", account.tool, account.name),
        "--".to_owned(),
    ];
    if same_tool {
        // Preserve configured policy/model flags on native resume too. The
        // session is positional data, never interpolated into shell source.
        command.extend([
            "sh".to_owned(),
            "-c".to_owned(),
            format!(
                "exec {} \"$@\"",
                account_start_command(config, &account.tool)
            ),
            "imkr-resume".to_owned(),
        ]);
        command.extend(
            crate::account::resume_command(&account.tool, session)
                .into_iter()
                .skip(1),
        );
    } else {
        command.extend([
            "sh".to_owned(),
            "-c".to_owned(),
            account_start_command(config, &account.tool),
        ]);
    }
    command
        .iter()
        .map(|w| crate::client::sh_quote(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A waiting shell retains its own CWD. Pass the selected target CWD as data
/// and refuse to launch if it disappeared between persistence and startup.
fn switch_in_cwd(line: &str, cwd: &std::path::Path) -> String {
    let script = format!(
        "cd -- \"$1\" || {{ printf '%s\\n' 'imkr: selected working directory unavailable; target not started' >&2; exit 1; }}; exec {line}"
    );
    [
        "sh".to_owned(),
        "-c".into(),
        script,
        "imkr-source-cwd".into(),
        cwd.to_string_lossy().into_owned(),
    ]
    .iter()
    .map(|w| crate::client::sh_quote(w))
    .collect::<Vec<_>>()
    .join(" ")
}

/// Pass the short instruction as one positional argument, never shell source.
/// Configured agent flags are retained; the adapter supports Claude and Codex.
fn handoff_switch_line(
    imkr: &str,
    config: &Config,
    account: &crate::account::Account,
    path: &std::path::Path,
    same_tool: bool,
    session: Option<&str>,
    brief: Option<&std::path::Path>,
) -> String {
    let resume = if same_tool {
        crate::account::resume_command(&account.tool, session)
            .into_iter()
            .skip(1)
            .map(|w| crate::client::sh_quote(&w))
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        String::new()
    };
    let references = match (brief.is_some(), account.tool.as_str()) {
        (true, "claude") => " \"$3\"",    // Claude's variadic --add-dir.
        (true, _) => " --add-dir \"$3\"", // Codex's repeated single-directory option.
        (false, _) => "",
    };
    let script = format!(
        "exec {} {resume} --add-dir \"$1\"{references} -- \"$2\"",
        account_start_command(config, &account.tool)
    );
    let mut command = vec![
        imkr.to_owned(),
        "account".into(),
        "run".into(),
        format!("{}:{}", account.tool, account.name),
        "--".into(),
        "sh".into(),
        "-c".into(),
        script,
        "imkr-handoff".into(),
        path.parent()
            .expect("handoff directory")
            .to_string_lossy()
            .into_owned(),
        crate::handoff::prompt(path, brief.and_then(|p| p.parent())),
    ];
    if let Some(origin) = brief.and_then(|p| p.parent()) {
        command.push(origin.to_string_lossy().into_owned());
    }
    command
        .iter()
        .map(|w| crate::client::sh_quote(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// How long `check_resumed` lets a restarted agent start before it looks:
/// right after the command the shell is still in front.
const RESUME_GRACE: Duration = Duration::from_secs(4);

/// How long it waits for a restarted agent before it says it did not come
/// back.
const RESUME_WAIT: Duration = Duration::from_secs(60);

/// How old the measured usage may be to still stand in the account list.
/// A little longer than `usage::FRESH`, which decides where an agent
/// goes: the list only tells, and nothing is shown without a number —
/// `Ctrl+B s C` and `s u` are what measure.
const ACCOUNTS_MEASURED: u64 = 600;

/// How long a decision about an account waits for the measurement of the
/// others before it goes by the list order instead. Asking Anthropic per
/// account takes a moment, and an agent at its limit has stopped anyway —
/// but it must not wait forever on a machine that is offline.
const USAGE_WAIT: Duration = Duration::from_secs(25);

/// How often `check_near_limit` looks at the resting agents. It reads a
/// small file each time; the measurement itself is `NEAR_LIMIT_MEASURED`.
const NEAR_LIMIT_EVERY: Duration = Duration::from_secs(10);

/// How old the numbers may be for `check_near_limit` before they are
/// measured again: one request per subscription every five minutes, for
/// all sessions of the machine together (`usage.json` is shared). A
/// window rarely climbs the last few percent faster than that, and the
/// fallback at the limit still catches it.
const NEAR_LIMIT_MEASURED: u64 = 300;

/// Whether an agent in `state` may be moved to another account ahead of
/// its limit: only one that rests. Working would lose its turn,
/// blocked the question it asks, and a failed one is the limit's case
/// (`check_used_up`); without a known state nothing is moved.
fn switches_ahead(state: Option<AgentState>) -> bool {
    matches!(state, Some(AgentState::Idle | AgentState::Done))
}

/// Whether `program` is on the PATH.
/// `d` in the account list: what `imkr account default` does — new shells
/// in every session of this machine start in `account`; running agents
/// keep theirs. Returns the flash line.
fn set_machine_default(account: &crate::account::Account) -> String {
    let store = match crate::account::Store::here() {
        Ok(store) => store,
        Err(e) => return format!("{e:#}"),
    };
    if !store.logged_in(account) {
        return format!(
            "{} is not logged in: `imkr account login {}`",
            account.name, account.name
        );
    }
    match store.set_default(account) {
        Ok(()) => format!(
            "standard on this machine: {} account {} (running agents keep theirs)",
            account.tool,
            crate::account::shown(&store, account)
        ),
        Err(e) => format!("{e:#}"),
    }
}

/// Accounts whose login went from one person to another between two
/// looks (`App::watch_place_logins`): `(tool, name)`, was, is. Logging
/// out or in after being logged out is no change of person.
fn login_changes(
    before: &HashMap<(String, String), Option<String>>,
    now: &HashMap<(String, String), Option<String>>,
) -> Vec<((String, String), String, String)> {
    let mut changed: Vec<_> = now
        .iter()
        .filter_map(|(place, is)| {
            let was = before.get(place)?.as_ref()?;
            let is = is.as_ref()?;
            (was != is).then(|| (place.clone(), was.clone(), is.clone()))
        })
        .collect();
    changed.sort();
    changed
}

/// Which of Claude Code's account dialogs the end of a screen shows:
/// `owner` (the conversation started under another login) or `trust`
/// (the folder, asked once per account).
pub(super) fn account_dialog(tail: &str) -> Option<&'static str> {
    if tail.contains("This session belongs to another") {
        Some("owner")
    } else if tail.contains("Is this a project you created or one you trust")
        || tail.contains("Yes, I trust this folder")
    {
        Some("trust")
    } else {
        None
    }
}

/// What imkr says about an account dialog in pane `id`.
fn account_dialog_text(dialog: &str, id: PaneId, account: &str) -> String {
    match dialog {
        "owner" => format!(
            "pane {id}: Claude Code asks which account — its conversation started under another \
             login than account {account} has now (a /login in an agent of {account} changes \
             them all). Exit, then Ctrl+B s c to the account it started in; \"Copy to …\" \
             shares the conversation with the new one"
        ),
        _ => format!(
            "pane {id}: Claude Code asks whether to trust this folder — each account keeps its \
             own list, so account {account} asks once; answer in the pane"
        ),
    }
}

impl App {
    /// Watches the Claude logins of the accounts, see `login`: the one imkr
    /// on this machine holding `renew.lock` says once, every
    /// `LOGINS_EVERY` at most, when a login ends soon or is logged out,
    /// with the command that logs it in again.
    pub(super) fn watch_logins(&mut self) {
        if self
            .logins_checked
            .is_some_and(|at| at.elapsed() < LOGINS_EVERY)
        {
            return;
        }
        self.logins_checked = Some(Instant::now());
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        if self.renewer.is_none() {
            self.renewer = crate::login::take_renewer(&store);
            if self.renewer.is_none() {
                return;
            }
        }
        let mut said = Vec::new();
        let dead: HashSet<String> = crate::login::dead(&store)
            .into_iter()
            .map(|a| a.name)
            .collect();
        let mut newly: Vec<&String> = dead.difference(&self.dead_logins).collect();
        newly.sort();
        for name in newly {
            said.push((
                format!("Claude account {name} is logged out"),
                format!("imkr account login claude:{name}"),
            ));
        }
        self.dead_logins = dead;
        let ending = crate::login::ending(&store);
        self.ending_logins
            .retain(|name| ending.iter().any(|(a, _)| a.name == *name));
        for (account, ends) in ending {
            if self.ending_logins.insert(account.name.clone()) {
                said.push((
                    format!(
                        "Claude login of {} ends {}",
                        account.name,
                        crate::usage::reset_label(ends, crate::persist::now())
                    ),
                    format!("imkr account login claude:{}", account.name),
                ));
            }
        }
        for (title, how) in said {
            self.flash = Some(format!("{title}: {how}"));
            self.send_notification(&title, &how);
        }
    }

    /// Looks at what every agent is doing. When one starts waiting for the
    /// user where the user is not looking, it rings the bell and says so.
    /// Names, for each pane's frame, the subscription or provider its agent
    /// runs in (`Pane::shown_account`). Read from the accounts' login files,
    /// so at most every `ACCOUNTS_EVERY`, and only for Claude and Codex
    /// running here: a hosted window's agent runs in an account there.
    /// The account is the one the agent's own environment names
    /// (`Pane::follow_account`), so lists, frames and the Wabe follow an
    /// agent started by hand in another one.
    pub(super) fn name_accounts(&mut self) {
        if self
            .accounts_named
            .is_some_and(|at| at.elapsed() < ACCOUNTS_EVERY)
        {
            return;
        }
        self.accounts_named = Some(Instant::now());
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        self.follow_accounts(&store);
        let mut known: HashMap<(String, String), String> = HashMap::new();
        for pane in self.panes.values_mut() {
            let tool = pane.program().filter(|p| {
                crate::account::TOOLS.contains(&p.as_str()) && pane.remote_agent().is_none()
            });
            pane.shown_account = tool.and_then(|tool| {
                let name = pane
                    .accounts
                    .get(&tool)
                    .cloned()
                    .unwrap_or_else(|| crate::account::STANDARD.to_owned());
                if let Some(shown) = known.get(&(tool.clone(), name.clone())) {
                    return Some(shown.clone());
                }
                let account = store.find(&tool, &name)?;
                let shown = crate::account::shown(&store, &account);
                known.insert((tool, name), shown.clone());
                Some(shown)
            });
        }
        self.watch_place_logins(&store);
        self.explain_account_dialogs();
    }

    /// Notes in each pane the account its agent, Claude or Codex running
    /// here, really runs in (`Pane::follow_account`).
    pub(super) fn follow_accounts(&mut self, store: &crate::account::Store) {
        let ids: Vec<PaneId> = self.panes.keys().copied().collect();
        for id in ids {
            let tool = self.panes.get(&id).and_then(|pane| {
                pane.program().filter(|p| {
                    crate::account::TOOLS.contains(&p.as_str()) && pane.remote_agent().is_none()
                })
            });
            if let Some(tool) = tool {
                self.follow_account(id, &tool, store);
            }
        }
    }

    /// `Pane::follow_account` for pane `id` and its agent `tool`, but not
    /// while imkr itself restarts that agent in another account
    /// (`switching`, `resumed`): until the new one runs, the old agent or
    /// none is in front, and would take back the account the switch noted.
    pub(super) fn follow_account(&mut self, id: PaneId, tool: &str, store: &crate::account::Store) {
        if self.switching.contains_key(&id) || self.resumed.contains_key(&id) {
            return;
        }
        if let Some(pane) = self.panes.get_mut(&id)
            && pane.remote_agent().is_none()
        {
            pane.follow_account(tool, store);
        }
    }

    /// Says when the login of an account changes under the agents running
    /// in it: every agent of one account reads the same login file, so a
    /// `/login` in one of them moves them all to whoever the browser was
    /// signed in as (a `/login` in a keeper can turn one account into
    /// another person's, and every bee in it with it).
    /// imkr cannot stop that — Claude Code writes the file — it says it,
    /// with the panes it hits and the way that moves only one.
    fn watch_place_logins(&mut self, store: &crate::account::Store) {
        let mut now = HashMap::new();
        for tool in crate::account::TOOLS {
            for (account, key) in store.logins(tool) {
                now.insert((account.tool, account.name), key);
            }
        }
        let before = self.place_logins.replace(now.clone());
        let Some(before) = before else {
            return;
        };
        for ((tool, name), was, is) in login_changes(&before, &now) {
            let hit: Vec<PaneId> = self
                .panes
                .iter()
                .filter(|(_, p)| {
                    p.program().as_deref() == Some(tool.as_str())
                        && p.accounts
                            .get(&tool)
                            .map_or(name == crate::account::STANDARD, |n| *n == name)
                })
                .map(|(&id, _)| id)
                .collect();
            let shown = |key: &str| key.split('|').next().unwrap_or(key).to_owned();
            let place = store
                .find(&tool, &name)
                .map(|a| store.label(&a))
                .unwrap_or(name.clone());
            let what = format!(
                "account {place} is {} now, was {} — a /login in one of its agents? {}; \
                 Ctrl+B s c moves one agent to another account",
                shown(&is),
                shown(&was),
                match hit.len() {
                    0 => "no agent of this session runs in it".to_owned(),
                    _ => format!(
                        "every agent in it changed with it, here panes {}",
                        hit.iter()
                            .map(std::string::ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                }
            );
            self.flash = Some(what.clone());
            if let Some(&first) = hit.first() {
                self.notify(first, "account", &what);
            }
        }
    }

    /// Explains the dialogs Claude Code shows because of accounts, where
    /// an agent stops at one: “This session belongs to another account”
    /// (its login changed under it, see `watch_place_logins`) and the
    /// question whether to trust the folder, which each account asks once
    /// for itself — after a switch the agent waits there. Once per pane
    /// and dialog; nothing is answered.
    fn explain_account_dialogs(&mut self) {
        let mut said = Vec::new();
        for (&id, pane) in &self.panes {
            if !pane
                .program()
                .is_some_and(|p| crate::account::TOOLS.contains(&p.as_str()))
            {
                continue;
            }
            let tail = agent::tail(&pane.screen(), 30);
            let Some(dialog) = account_dialog(&tail) else {
                self.account_dialogs.remove(&id);
                continue;
            };
            if self.account_dialogs.get(&id) == Some(&dialog) {
                continue;
            }
            self.account_dialogs.insert(id, dialog);
            let account = pane
                .program()
                .and_then(|tool| pane.accounts.get(&tool).cloned())
                .unwrap_or_else(|| "~/.claude".to_owned());
            said.push((id, account_dialog_text(dialog, id, &account)));
        }
        for (id, what) in said {
            self.flash = Some(what.clone());
            self.notify(id, "account", &what);
        }
    }

    /// Whether something unsent would be thrown away by restarting the
    /// agent in pane `id`: a message imkr typed in that the agent has not
    /// taken yet, or a line a human began. Neither is kept anywhere — an
    /// input line lives only in the process.
    fn unsent_here(&self, id: PaneId) -> Option<Unsent> {
        if self.unsent_typed(id) {
            return Some(Unsent::Message);
        }
        let drafting = self.panes.get(&id).is_some_and(crate::pane::Pane::drafting);
        drafting.then_some(Unsent::Line)
    }

    /// Starts the chosen agent in pane `id` in `account`. The same agent
    /// resumes its conversation; another reads a durable local handoff. Once its shell is back in front
    /// (`finish_switches`), `imkr account run` starts it with that
    /// account's environment, so no key shows on the screen.
    ///
    /// `keep` refuses the switch while something unsent stands in the
    /// pane. Only the automatic fallback passes `Throw::Away`, and only
    /// after it waited (`decide_accounts`): there the agent sits at its
    /// limit and will never take the line, so waiting for ever would be a
    /// standstill instead of a loss.
    pub(super) fn switch_account(
        &mut self,
        id: PaneId,
        account: &crate::account::Account,
        keep: Throw,
        brief: Option<&std::path::Path>,
        dir: Option<&std::path::Path>,
        source_session: Option<&str>,
    ) -> Reply {
        if self.switching.contains_key(&id) || self.resumed.contains_key(&id) {
            return Err(format!(
                "pane {id}: an account switch is already in progress"
            ));
        }
        let pane = self.panes.get(&id).ok_or(format!("no pane {id}"))?;
        let current_tool = pane.program();
        let same_tool = current_tool.as_deref() == Some(account.tool.as_str());
        if !current_tool
            .as_deref()
            .is_some_and(|tool| crate::account::TOOLS.contains(&tool))
        {
            return Err(format!(
                "no {tool} runs in pane {id}: start it there with `imkr account run {tool}:{name} -- {tool}`",
                tool = account.tool,
                name = account.name
            ));
        }
        // A restart empties the input line, and nothing keeps it: not the
        // transcript, not the mailbox (imkr took the message out of it to
        // type it in). A switch seconds after a message was typed in would
        // throw it away — imkr knows both facts and must not destroy the
        // first with the second.
        if keep == Throw::Never
            && let Some(unsent) = self.unsent_here(id)
        {
            return Err(format!(
                "{what} in pane {id} and not taken yet: a switch restarts {tool} and would throw \
                 it away. Wait until the agent takes it, or switch after.",
                what = unsent.what(),
                tool = account.tool
            ));
        }
        // A switch of account is a restart: the environment of a running
        // process cannot be changed from outside. So before the agent is
        // ended, make sure there is a conversation to pick up again —
        // without one it dies for nothing, and takes along whatever it
        // was told.
        let store = crate::account::Store::here()
            .map_err(|e| format!("cannot read the accounts here: {e}"))?;
        if same_tool
            && store.conversation(&account.tool, pane.session.as_deref())
                == crate::account::Conversation::Missing
        {
            let session = pane.session.as_deref().unwrap_or("unknown");
            return Err(format!(
                "{tool} in pane {id} has nothing saved to pick up again (conversation {session}): \
                 a switch restarts it, so it would be lost. Let it finish one turn, then switch — \
                 or start a new one: `imkr account run {tool}:{name} -- {tool}`",
                tool = account.tool,
                name = account.name
            ));
        }
        // Cross-agent context must be durable before stop_foreground. Resolve
        // Codex's native resume identity here too: never resume an unrelated --last.
        let source_tool = current_tool.as_deref().expect("checked above");
        let source_session =
            crate::handoff::source_session(source_tool, source_session, pane.session.as_deref())
                .map_err(|e| format!("cannot preserve context; source kept running: {e}"))?;
        // `codex resume --last` takes the newest conversation of all, which
        // with two Codex at work is another one's. Without its own
        // id there is nothing to restart into.
        if same_tool && source_tool == "codex" && source_session.is_none() {
            return Err(format!(
                "codex in pane {id} has not told its session id yet, so a switch could not \
                 pick up its conversation. Its hooks tell it (`imkr hooks --install`, then \
                 trust them once in Codex) after its next turn; or pass the id from Codex's \
                 /status with --source-session."
            ));
        }
        // Preserve the actual original reference base even for a selected symlink.
        let selected_brief = brief
            .map(std::fs::canonicalize)
            .transpose()
            .map_err(|e| format!("cannot read selected brief; source kept running: {e}"))?;
        let brief = selected_brief.as_deref();
        if let Some(origin) = brief.and_then(|p| p.parent()) {
            crate::handoff::check_cwd(origin).map_err(|e| {
                format!("brief reference directory unavailable; source kept running: {e}")
            })?;
        }
        // The foreground agent can chdir without changing its waiting shell.
        // Capture once, validate before SIGTERM, and explicitly cd at startup.
        let cwd = pane
            .cwd()
            .ok_or("source working directory unavailable; source kept running")?;
        let target_cwd = dir.unwrap_or(&cwd);
        crate::handoff::check_cwd(target_cwd).map_err(|e| {
            format!("selected working directory unavailable; source kept running: {e}")
        })?;
        // Each account answers Claude Code's trust question for itself:
        // without this the restarted agent waits at it. Exactly this folder, only if the account it comes
        // from trusts it; a failure costs the question, not the switch.
        if source_tool == "claude"
            && let Some(from) = store.find(
                source_tool,
                pane.accounts
                    .get(source_tool)
                    .map_or(crate::account::STANDARD, String::as_str),
            )
        {
            let _ = store.carry_trust(&from, account, target_cwd);
        }
        let mut source = None;
        if !same_tool || brief.is_some() || source_tool == "codex" {
            let source_account = pane
                .accounts
                .get(source_tool)
                .map_or(crate::account::STANDARD, String::as_str);
            let root = store
                .find(source_tool, source_account)
                .and_then(|a| store.dir_of(&a))
                .unwrap_or_else(|| store.usual_dir(source_tool));
            source = Some(
                crate::handoff::locate(
                    source_tool,
                    pane.transcript.as_deref(),
                    source_session,
                    &root,
                    &cwd,
                    pane.foreground_pid().ok_or("source PID unavailable")?,
                )
                .map_err(|e| {
                    let hint = if source_tool == "codex" {
                        "; read local /status in that Codex (no model turn or tokens), then retry account switch with --source-session UUID; a readable saved conversation is still required"
                    } else { "" };
                    format!("cannot preserve context; source kept running: {e}{hint}")
                })?,
            );
        }
        let handoff = if !same_tool || brief.is_some() {
            let source = source.as_ref().expect("resolved above");
            let context = serde_json::json!({
                "machine": protocol::machine_name(), "session": protocol::session_name(),
                "pane": id, "pane_name": pane.name, "cwd": cwd, "target_cwd": target_cwd,
                "work_state": crate::handoff::work_state(target_cwd),
                "keeper": self.keeper, "started_by": self.by,
                "source_tool": source_tool, "source_accounts": pane.accounts,
                "target_tool": account.tool, "target_account": account.name,
                "selected_brief": brief,
                "brief_reference_directory": brief.and_then(|p| p.parent()),
                "keeper_directory": crate::keeper::dir(&protocol::session_name()).ok(),
                "pending_mail": self.mailbox.iter().filter(|m| m.pane == id).collect::<Vec<_>>(),
                "handed_mail": pane.handed, "notes": pane.notes,
            });
            Some(
                crate::handoff::save(
                    &persist::state_dir().map_err(|e| e.to_string())?,
                    source,
                    source_tool,
                    &context,
                    brief,
                )
                .map_err(|e| format!("handoff not saved; source kept running: {e}"))?,
            )
        } else {
            None
        };
        let resume_session = pane
            .session
            .as_deref()
            .or_else(|| source.as_ref().map(|s| s.session.as_str()));
        let line = if let Some(path) = handoff.as_deref() {
            handoff_switch_line(
                &imkr_path(),
                &self.config,
                account,
                path,
                same_tool,
                resume_session,
                brief,
            )
        } else {
            account_switch_line(
                &imkr_path(),
                &self.config,
                account,
                same_tool,
                resume_session,
            )
        };
        let line = switch_in_cwd(&line, target_cwd);
        if !pane.stop_foreground() {
            return Err(format!("could not end the agent in pane {id}"));
        }
        self.switching.insert(
            id,
            Switch {
                line,
                shown: crate::account::shown(&store, account),
                tool: account.tool.clone(),
                account: account.name.clone(),
                since: Instant::now(),
                told: false,
            },
        );
        if handoff.is_some() {
            self.flash = Some(format!("Handoff saved, starting {} …", account.tool));
        }
        // The agent is gone: whatever its hook fetched and it had not acted
        // on was in no context and in no mailbox. Back it goes.
        self.give_back_mail(id, "its agent was restarted in another account first");
        Ok(
            serde_json::json!({ "pane": id, "tool": account.tool, "account": account.name,
            "conversation": if same_tool { "same" } else { "handoff" }, "handoff": handoff,
            "cwd": target_cwd,
            "brief": handoff.as_ref().filter(|_| brief.is_some()).map(|path| path.parent().expect("package directory").join("brief.md")) }),
        )
    }

    /// Types the commands of `switching` into shells that are back in front,
    /// see `switch_account`; gives up on an agent that does not end.
    pub(super) fn finish_switches(&mut self) {
        let ids: Vec<PaneId> = self.switching.keys().copied().collect();
        for id in ids {
            let Some(pane) = self.panes.get(&id) else {
                self.switching.remove(&id);
                continue;
            };
            let in_front = agent::is_shell(&pane.foreground_argv());
            let Switch {
                line,
                shown: account,
                tool,
                account: name,
                since,
                told,
            } = self.switching[&id].clone();
            if in_front {
                self.switching.remove(&id);
                // SessionEnd is not guaranteed (Codex has no such hook).
                // The next agent must establish its own session and mail
                // hook, even when it is the same tool in another account.
                let pane = self.panes.get_mut(&id).expect("looked up above");
                // Only now: an agent that never ends keeps its account,
                // and the pane must not claim the new one.
                set_account(&mut pane.accounts, &tool, &name);
                pane.session = None;
                pane.reported = None;
                pane.failure = None;
                pane.transcript = None;
                pane.meta = None;
                pane.takes_mail = false;
                pane.submitted.clear();
                if let Err(error) = self.type_into(id, &line, true) {
                    let what =
                        format!("pane {id}: could not start the agent in {account}: {error}");
                    self.notify(id, "account", &what);
                    self.flash = Some(what);
                    continue;
                }
                // From here the restart is watched: it must not fail
                // quietly. The account travels with it, because
                // once the agent is gone the pane no longer names it.
                self.resumed.insert(id, (account, tool, Instant::now()));
            } else if since.elapsed() > SWITCH_GIVE_UP {
                self.switching.remove(&id);
                let what = format!(
                    "pane {id}: the agent did not end in {} min, not switched to {account}",
                    SWITCH_GIVE_UP.as_secs() / 60
                );
                self.notify(id, "account", &what);
                self.flash = Some(what);
            } else if since.elapsed() > SWITCH_WAIT && !told {
                // Still watched: an agent whose end hook runs long ends
                // later, and then the restart goes in after all.
                if let Some(switch) = self.switching.get_mut(&id) {
                    switch.told = true;
                }
                let what =
                    format!("pane {id}: the agent has not ended yet, {account} starts once it has");
                self.notify(id, "account", &what);
                self.flash = Some(what);
            }
        }
    }

    /// Watches a restarted agent until it is back, and says so when it is
    /// not: picking the conversation up again can fail even where one was
    /// saved, and a session that dies must never die quietly.
    pub(super) fn check_resumed(&mut self) {
        let ids: Vec<PaneId> = self.resumed.keys().copied().collect();
        for id in ids {
            let Some(pane) = self.panes.get(&id) else {
                self.resumed.remove(&id);
                continue;
            };
            let (account, tool, since) = self.resumed[&id].clone();
            let waited = since.elapsed();
            if waited < RESUME_GRACE {
                continue;
            }
            let failed = crate::account::resume_failed(&agent::tail(&pane.screen(), USED_UP_LINES));
            let back = pane.program().is_some_and(|p| p == tool);
            let gone = crate::agent::is_shell(&pane.foreground_argv());
            if back && !failed {
                self.resumed.remove(&id);
                continue;
            }
            if !failed && !gone && waited < RESUME_WAIT {
                continue;
            }
            self.resumed.remove(&id);
            let where_to = if account.is_empty() {
                String::new()
            } else {
                format!(" in {account}")
            };
            let what = if failed {
                format!(
                    "pane {id}: the restart{where_to} found no conversation — the agent is gone"
                )
            } else {
                format!("pane {id}: the agent did not come back after the restart{where_to}")
            };
            self.notify(id, "account", &what);
            self.flash = Some(what);
        }
    }

    /// Notices agents whose account is used up (`account::used_up_in` on
    /// the end of their screen), notes it, and goes on in the next free
    /// account or says which, as the settings say.
    pub(super) fn check_used_up(&mut self) {
        if self.config.account_fallback == crate::config::AccountFallback::Off {
            return;
        }
        let now = crate::persist::now();
        let mut hits = Vec::new();
        for (&id, pane) in &self.panes {
            let Some(tool) = pane
                .program()
                .filter(|p| crate::account::TOOLS.contains(&p.as_str()))
            else {
                continue;
            };
            // A used up account stops the agent: one at work is not.
            if self.shown_state(id) == Some(AgentState::Working)
                || self
                    .used_up_seen
                    .get(&id)
                    .is_some_and(|at| at.elapsed() < USED_UP_QUIET)
            {
                continue;
            }
            let tail = agent::tail(&pane.screen(), USED_UP_LINES);
            if let Some(until) = crate::account::used_up_in(&tail, now) {
                let current = pane
                    .accounts
                    .get(&tool)
                    .cloned()
                    .unwrap_or_else(|| crate::account::STANDARD.to_owned());
                hits.push((id, tool, current, until));
            }
        }
        if hits.is_empty() {
            return;
        }
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        let auto = self.config.account_fallback == crate::config::AccountFallback::Auto;
        for (id, tool, current, until) in hits {
            self.used_up_seen.insert(id, Instant::now());
            if let Some(account) = store.find(&tool, &current) {
                let _ = store.mark_used_up(&account, until);
            }
            self.account_choices.push(AccountChoice {
                pane: id,
                tool,
                current,
                until: Some(until),
                switch: auto,
                throw: Throw::Never,
                said: false,
                since: Instant::now(),
            });
        }
    }

    /// Moves a resting agent whose account has reached
    /// `account_switch_at` percent of its week or five hours to the
    /// freest account below that, before it runs out. Until then
    /// imkr only switched at the limit message, after the agent had
    /// stopped mid-work.
    ///
    /// Only an agent that rests (`switches_ahead`): one at work would lose
    /// its turn, one that asks something would lose the question. The
    /// switch is `switch_account`'s, so a conversation that is not saved
    /// yet is refused before anything is ended. `account_fallback`
    /// decides as at the limit: `auto` moves, `ask` names the account,
    /// `off` leaves it alone. With no account below the threshold the
    /// agent stays, and imkr says so once.
    pub(super) fn check_near_limit(&mut self) {
        let at = self.config.account_switch_at;
        if at == 0 || self.config.account_fallback == crate::config::AccountFallback::Off {
            return;
        }
        if self
            .near_limit_at
            .is_some_and(|t| t.elapsed() < NEAR_LIMIT_EVERY)
        {
            return;
        }
        self.near_limit_at = Some(Instant::now());
        let mut resting = Vec::new();
        for (&id, pane) in &self.panes {
            let Some(tool) = pane
                .program()
                .filter(|p| crate::account::TOOLS.contains(&p.as_str()))
            else {
                self.near_limit_said.remove(&id);
                continue;
            };
            if !switches_ahead(self.shown_state(id))
                || self.switching.contains_key(&id)
                || self.resumed.contains_key(&id)
                || self.account_choices.iter().any(|c| c.pane == id)
            {
                continue;
            }
            let current = pane
                .accounts
                .get(&tool)
                .cloned()
                .unwrap_or_else(|| crate::account::STANDARD.to_owned());
            resting.push((id, tool, current));
        }
        if resting.is_empty() {
            return;
        }
        // The numbers are shared by every session here (`usage.json`):
        // only the first to find them old measures.
        let Some(numbers) = crate::usage::cached(NEAR_LIMIT_MEASURED) else {
            self.measure_limits();
            return;
        };
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        let auto = self.config.account_fallback == crate::config::AccountFallback::Auto;
        let name = |account: &str, tool: &str| {
            store
                .find(tool, account)
                .map_or_else(|| account.to_owned(), |a| crate::account::shown(&store, &a))
        };
        for (id, tool, current) in resting {
            let Some(usage) = crate::usage::numbers_for(&numbers, &tool, &current) else {
                continue;
            };
            if !crate::usage::reaches(usage, f64::from(at)) {
                self.near_limit_said.remove(&id);
                continue;
            }
            let full = crate::usage::fullest(usage).map_or_default(crate::usage::window_label);
            let here = name(&current, &tool);
            let lead = format!("{tool} in {here} is at {full}");
            let next = store.freest_below(&tool, &current, &numbers, f64::from(at));
            let (said, text) = match next {
                None => (
                    format!("{current}:stays"),
                    format!("{lead}, and no other account is below {at} % — it stays there"),
                ),
                Some((next, window)) => {
                    let free =
                        window.map_or_default(|w| format!(" ({})", crate::usage::window_label(&w)));
                    let there = crate::account::shown(&store, &next);
                    if auto {
                        match self.switch_account(id, &next, Throw::Never, None, None, None) {
                            Ok(_) => (
                                format!("{current}:moved:{}", next.name),
                                format!(
                                    "{lead}: restarts {tool} in {there}{free} before it runs out, same conversation"
                                ),
                            ),
                            Err(e) => (
                                format!("{current}:refused:{}", next.name),
                                format!("{lead}, not moved to {there}: {e}"),
                            ),
                        }
                    } else {
                        (
                            format!("{current}:ask:{}", next.name),
                            format!(
                                "{lead}: Ctrl+B s C restarts it in {there}{free} before it runs out, {}",
                                crate::config::CHOOSE_ACCOUNT
                            ),
                        )
                    }
                }
            };
            if self.near_limit_said.get(&id) == Some(&said) {
                continue;
            }
            self.near_limit_said.insert(id, said);
            self.notify(id, "account", &text);
            self.flash = Some(format!("pane {id}: {text}"));
        }
    }

    /// Measures the limits of the accounts in a thread, without the
    /// tokens (`usage::limits`), for `check_near_limit`.
    fn measure_limits(&mut self) {
        if self
            .measuring_usage
            .is_some_and(|at| at.elapsed() < USAGE_WAIT)
        {
            return;
        }
        self.measuring_usage = Some(Instant::now());
        std::thread::spawn(|| {
            let _ = crate::usage::limits();
        });
    }

    /// Acts on the agents in `account_choices` once the usage of the
    /// accounts is measured: switches to the freest one, or says which it
    /// would be. Runs on every tick, as the measurement answers through
    /// `usage::cached` and not through an event.
    ///
    /// Without fresh numbers it starts a measurement and leaves the
    /// decision for a later tick; after `USAGE_WAIT` it decides anyway,
    /// then by the list order (`Store::freest` falls back to it).
    pub(super) fn decide_accounts(&mut self) {
        if self.account_choices.is_empty() {
            return;
        }
        let numbers = crate::usage::cached(crate::usage::FRESH);
        if numbers.is_none() {
            self.measure_usage();
        }
        let waited = |choice: &AccountChoice| choice.since.elapsed() > USAGE_WAIT;
        if numbers.is_none() && !self.account_choices.iter().any(waited) {
            return;
        }
        let numbers = numbers.unwrap_or_default();
        let Ok(store) = crate::account::Store::here() else {
            return;
        };
        let decide: Vec<AccountChoice> = if numbers.is_empty() {
            let mut keep = Vec::new();
            let mut now = Vec::new();
            for choice in self.account_choices.drain(..) {
                if waited(&choice) { &mut now } else { &mut keep }.push(choice);
            }
            self.account_choices = keep;
            now
        } else {
            std::mem::take(&mut self.account_choices)
        };
        for mut choice in decide {
            let id = choice.pane;
            // Something unsent in the pane holds the switch back rather
            // than being thrown away with the process. Only the
            // automatic way waits: a switch asked for by hand is refused
            // in `switch_account`, so the user can decide. After
            // `UNSENT_WAIT` it goes ahead — the agent sits at its limit
            // and will never take the line, and a standstill nobody sees
            // is no better than the loss.
            let unsent = choice
                .switch
                .then(|| self.unsent_here(id))
                .flatten()
                .filter(|_| choice.throw == Throw::Never);
            match switch_waits_for(unsent, choice.since.elapsed()) {
                Wait::No => {}
                Wait::Yes(what) => {
                    if !choice.said {
                        choice.said = true;
                        self.flash = Some(format!(
                            "pane {id}: {} in — the switch waits for it",
                            what.what()
                        ));
                    }
                    self.account_choices.push(choice);
                    continue;
                }
                Wait::GiveUp(what) => {
                    choice.throw = Throw::Away;
                    let text = format!(
                        "pane {id}: {} in and the agent never took it — switching anyway, send it again afterwards",
                        what.what()
                    );
                    self.notify(id, "account", &text);
                    self.flash = Some(text);
                }
            }
            let text = self.account_text(&store, &choice, &numbers);
            if choice.until.is_some() {
                self.notify(id, "account", &text);
            }
            self.flash = Some(format!("pane {id}: {text}"));
        }
    }

    /// Carries out one decision of `decide_accounts` and says what came of
    /// it: which account, how full both are, and what to press when the
    /// setting is `ask`.
    fn account_text(
        &mut self,
        store: &crate::account::Store,
        choice: &AccountChoice,
        numbers: &[crate::usage::AccountUsage],
    ) -> String {
        let AccountChoice {
            pane: id,
            tool,
            current,
            ..
        } = choice;
        // How full the account it leaves is, where that is known.
        let full = crate::usage::numbers_for(numbers, tool, current)
            .and_then(crate::usage::deciding)
            .map_or_default(|w| format!(" ({})", crate::usage::window_label(w)));
        // By the subscription, as the frame and the lists name it: that
        // is the name the user reads everywhere else, and the commands
        // take it too.
        let here = store.find(tool, current).map_or_else(
            || current.clone(),
            |account| crate::account::shown(store, &account),
        );
        let lead = match choice.until {
            Some(until) => {
                let when = crate::protocol::chrono_like(until).unwrap_or_default();
                format!("account {here}{full} used up until {when}")
            }
            None => format!("{tool} runs in {here}{full}"),
        };
        let Some((next, window)) = store.freest(tool, current, numbers) else {
            return match choice.until {
                Some(_) => format!("{lead}, no other free one"),
                None => format!("{lead}, no other free account"),
            };
        };
        let free = window.map_or_default(|w| format!(" ({})", crate::usage::window_label(&w)));
        let there = crate::account::shown(store, &next);
        if !choice.switch {
            // "there": the key moves the agent in the *focused* pane, and
            // the pane this is about is named in front of the message.
            return format!(
                "{lead}: Ctrl+B s C restarts it there in {there}{free}, {}",
                crate::config::CHOOSE_ACCOUNT
            );
        }
        match self.switch_account(*id, &next, choice.throw, None, None, None) {
            Ok(_) => format!("{lead}: restarts {tool} in {there}{free}, same conversation"),
            Err(e) => format!("{lead}, not switched: {e}"),
        }
    }

    /// Measures what the accounts have used, in a thread: it asks
    /// Anthropic per account and must not hold up the loop. The answer
    /// lands in `usage::cached`, where `decide_accounts` picks it up.
    fn measure_usage(&mut self) {
        if self
            .measuring_usage
            .is_some_and(|at| at.elapsed() < USAGE_WAIT)
        {
            return;
        }
        self.measuring_usage = Some(Instant::now());
        std::thread::spawn(|| {
            // `report` keeps its answer; a failure leaves no numbers, and
            // then the list order decides.
            let _ = crate::usage::report();
        });
    }

    /// `Ctrl+B s C`: moves the agent in the focused pane to the account
    /// with most of its limit left, in the same conversation. The numbers
    /// may have to be measured first, so the switch can come a moment
    /// later — `decide_accounts` does it.
    pub(super) fn move_to_freest_account(&mut self) {
        let id = self.input_pane();
        let Some(pane) = self.panes.get(&id) else {
            self.flash = Some(format!("no pane {id}"));
            return;
        };
        let Some(tool) = pane
            .program()
            .filter(|p| crate::account::TOOLS.contains(&p.as_str()))
        else {
            self.flash = Some(format!(
                "pane {id}: no agent runs here — {} do",
                crate::account::TOOLS.join(" and ")
            ));
            return;
        };
        if self.account_choices.iter().any(|c| c.pane == id) {
            self.flash = Some(format!("pane {id}: already on its way to another account"));
            return;
        }
        let current = pane
            .accounts
            .get(&tool)
            .cloned()
            .unwrap_or_else(|| crate::account::STANDARD.to_owned());
        self.account_choices.push(AccountChoice {
            pane: id,
            tool,
            current,
            until: None,
            switch: true,
            throw: Throw::Never,
            said: false,
            since: Instant::now(),
        });
        if crate::usage::cached(crate::usage::FRESH).is_none() {
            self.flash = Some(format!("pane {id}: asking what the accounts have used…"));
        }
        self.decide_accounts();
    }

    /// `Ctrl+B s U`: what happens when an account runs out —
    /// off, ask, auto — stepped here as the settings menu steps it
    /// (`config::AccountFallback::ALL`, one order for both).
    ///
    /// **It writes the config file, and the file is the whole config:**
    /// values are kept, comments are not. That is how every switch in
    /// imkr saves, see `step_computer_use`.
    pub(super) fn step_account_fallback(&mut self) {
        self.config.account_fallback = crate::config::step_in(
            &crate::config::AccountFallback::ALL,
            &self.config.account_fallback,
            true,
        );
        let word = self.config.account_fallback.word();
        let note = match self.config.account_fallback {
            crate::config::AccountFallback::Off => "a used up account just stops the agent",
            crate::config::AccountFallback::Ask => "imkr names the freest account, C switches",
            crate::config::AccountFallback::Auto => "imkr moves the agent there by itself",
        };
        self.flash = Some(match self.config.save() {
            Ok(_) => format!("account used up: {word} — {note}"),
            Err(e) => format!("account used up: {word} (not saved: {e:#})"),
        });
    }

    /// Every account of every agent, grouped by agent, with what uses it:
    /// ● new shells of this session, ▸ the focused agent.
    pub(super) fn account_items(&self) -> (Vec<crate::account::Account>, Vec<menu::MenuItem>) {
        let Ok(store) = crate::account::Store::here() else {
            return (Vec::new(), Vec::new());
        };
        let focused = self.panes.get(&self.ws.focus);
        // What each account has used, as last measured: read once here,
        // never per account, and never asked of Anthropic from the loop.
        let numbers = crate::usage::cached(ACCOUNTS_MEASURED).unwrap_or_default();
        let mut accounts = Vec::new();
        let mut items = Vec::new();
        for tool in crate::account::TOOLS {
            let default = store.default_of(tool);
            for account in store.listed(tool) {
                let session = self
                    .accounts
                    .get(*tool)
                    .map_or(account.name == default, |name| *name == account.name);
                let agent = focused.is_some_and(|pane| {
                    pane.program().as_deref() == Some(*tool)
                        && pane
                            .accounts
                            .get(*tool)
                            .map_or(account.is_standard(), |name| *name == account.name)
                });
                let mut hint = match (&account.url, store.identity(&account)) {
                    (None, Some(who)) => who.shown,
                    _ => account.kind(),
                };
                if !store.logged_in(&account) {
                    match store.last_identity(&account) {
                        Some(was) if hint != was.shown => {
                            hint = format!("{hint} · not logged in (was {})", was.shown);
                        }
                        _ => hint.push_str(" · not logged in"),
                    }
                }
                if let Some(ends) = crate::login::login_ends_soon(&store, &account) {
                    let when = crate::usage::reset_label(ends, crate::persist::now());
                    let _ = write!(hint, " · login ends {when}");
                }
                if let Some(window) = crate::usage::numbers_for(&numbers, tool, &account.name)
                    .and_then(crate::usage::deciding)
                {
                    let _ = write!(hint, " · {}", crate::usage::window_label(window));
                }
                if let Some(until) = store.used_up_until(&account) {
                    let _ = write!(hint, " · used up until {until}");
                }
                let marks = format!(
                    "{}{}",
                    if agent { "▸" } else { " " },
                    if session { "●" } else { " " }
                );
                items.push(menu::MenuItem {
                    key: digit_char((items.len() + 1) % 10),
                    title: format!(
                        "{marks} {}{}",
                        store.label(&account),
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
                    group: Some((*tool).to_owned()),
                    marks: Vec::new(),
                });
                accounts.push(account);
            }
        }
        (accounts, items)
    }

    /// The account list: Enter puts the focused agent into the chosen
    /// account, starting a new conversation when changing agents. With
    /// a shell in front (and with `u`) it chooses for new shells; `d`
    /// makes it the standard of this machine (`imkr account default`).
    pub(super) fn accounts_key(&mut self, key: KeyEvent, selected: usize) {
        let (accounts, _) = self.account_items();
        let count = accounts.len().max(1);
        let selected = selected.min(count - 1);
        let chosen = |i: usize| accounts.get(i).cloned();
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Accounts((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Accounts((selected + 1) % count);
                return;
            }
            KeyCode::Enter => chosen(selected).map(|a| (a, true)),
            KeyCode::Char('u') => chosen(selected).map(|a| (a, false)),
            KeyCode::Char('d') => {
                if let Some(account) = chosen(selected) {
                    self.mode = Mode::Normal;
                    self.flash = Some(set_machine_default(&account));
                }
                return;
            }
            KeyCode::Char(c) => c
                .to_digit(10)
                .and_then(|d| chosen((d as usize + 9) % 10))
                .map(|a| (a, true)),
            _ => None,
        };
        let Some((account, now)) = pick else {
            return;
        };
        self.mode = Mode::Normal;
        let focus = self.ws.focus;
        let runs_it = self.panes.get(&focus).is_some_and(|p| {
            p.program()
                .as_deref()
                .is_some_and(|tool| crate::account::TOOLS.contains(&tool))
        });
        let same_tool = self
            .panes
            .get(&focus)
            .is_some_and(|p| p.program().as_deref() == Some(account.tool.as_str()));
        let pane = (now && runs_it).then_some(focus);
        let request = Request::UseAccount {
            tool: account.tool.clone(),
            name: account.name.clone(),
            pane,
        };
        self.flash = Some(match self.request(request) {
            Ok(_) if pane.is_some() => {
                format!(
                    "starts {} in account {} ({})",
                    account.tool,
                    account.name,
                    if same_tool {
                        "same conversation"
                    } else {
                        "new conversation"
                    }
                )
            }
            Ok(_) => format!(
                "new shells of this session use {} account {}",
                account.tool, account.name
            ),
            Err(e) => e,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::agent::AgentState;

    use super::super::{Unsent, Wait};
    use super::{
        UNSENT_WAIT, account_dialog, account_dialog_text, account_switch_line, login_changes,
        switch_waits_for, switches_ahead,
    };

    /// The account noted for a pane follows the agent that really runs in
    /// it, but not while imkr restarts that agent in another account: until
    /// the new one runs, the old one in front would take the switch back
    /// (#1973).
    #[test]
    fn a_pane_follows_its_agents_account_but_not_during_a_switch() {
        let base =
            crate::testdir::root().join(format!("imkr-follow-account-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = crate::account::Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        for name in ["alpha", "beta"] {
            store
                .add(crate::account::Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..crate::account::Account::default()
                })
                .unwrap();
        }
        // An agent started by hand in beta, in a pane noted as alpha: this
        // test binary under the name claude, waiting as the platform
        // tests' helper. Not a shell script: macOS 27 shows nothing of the
        // environment of its own programs, /bin/sh among them (#1982).
        let claude = base.join("claude");
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &claude).unwrap();
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        let script = format!(
            "CLAUDE_CONFIG_DIR={} IMKR_PLATFORM_TEST=1 exec {} \
             --exact platform::tests::waits_as_a_helper --ignored",
            store.root.join("claude/beta").display(),
            claude.display()
        );
        let mut pane = crate::pane::Pane::spawn(
            crate::pane::Spawn {
                id: 7,
                rows: 12,
                cols: 60,
                cwd: None,
                command: &["sh".to_owned(), "-c".to_owned(), script],
                socket: std::path::Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
            },
            events,
        )
        .unwrap();
        let start = std::time::Instant::now();
        // Until the exec is through: the shell before it has an environment
        // of its own, or none at all.
        while !pane
            .foreground_argv()
            .first()
            .is_some_and(|first| first.ends_with("/claude"))
        {
            assert!(start.elapsed().as_secs() < 10, "the agent never started");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        pane.accounts.insert("claude".into(), "alpha".into());
        let (mut app, _rx) = super::super::App::for_test();
        app.panes.insert(7, pane);
        // imkr switches it to alpha: the agent in beta is still in front.
        app.switching.insert(
            7,
            super::super::Switch {
                line: String::new(),
                shown: "alpha".into(),
                tool: "claude".into(),
                account: "alpha".into(),
                since: std::time::Instant::now(),
                told: false,
            },
        );
        app.follow_accounts(&store);
        assert_eq!(
            app.panes[&7].accounts.get("claude").map(String::as_str),
            Some("alpha")
        );
        app.switching.clear();
        app.resumed.insert(
            7,
            ("alpha".into(), "claude".into(), std::time::Instant::now()),
        );
        app.follow_accounts(&store);
        assert_eq!(
            app.panes[&7].accounts.get("claude").map(String::as_str),
            Some("alpha")
        );
        // No switch under way: the agent's own account counts.
        app.resumed.clear();
        app.follow_accounts(&store);
        assert_eq!(
            app.panes[&7].accounts.get("claude").map(String::as_str),
            Some("beta")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A /login in a keeper can move its account to another person; every
    /// bee in it goes with it, unsaid. A change of
    /// person is said, logging out or in again is not.
    #[test]
    fn a_login_that_changes_person_under_an_account_is_noticed() {
        let place = |name: &str| ("claude".to_owned(), name.to_owned());
        let before: HashMap<_, _> = [
            (place("acme"), Some("info@y|o2".to_owned())),
            (place("alice"), Some("alice@x|o1".to_owned())),
            (place("bob"), None),
        ]
        .into();
        let now: HashMap<_, _> = [
            (place("acme"), Some("team@x|o1".to_owned())),
            (place("alice"), None),
            (place("bob"), Some("bob@x|o1".to_owned())),
            (place("new"), Some("new@x|o1".to_owned())),
        ]
        .into();
        assert_eq!(
            login_changes(&before, &now),
            [(
                place("acme"),
                "info@y|o2".to_owned(),
                "team@x|o1".to_owned()
            )]
        );
    }

    /// The two dialogs Claude Code shows because of accounts, as measured
    /// with 2.1.334 (the owner one in the bees of 02.12., the trust one
    /// after `account switch` in the probe of the same day).
    #[test]
    fn claude_codes_account_dialogs_are_told_apart() {
        let owner = "This session belongs to another account\n\n  Started as\n  alice@x\n  \
                     Logged in as\n  team@x\n\n  ❯ Exit Claude Code\n    Change login";
        let trust = " Quick safety check: Is this a project you created or one you trust?\n \
                     ❯ No, exit\n   Yes, I trust this folder";
        assert_eq!(account_dialog(owner), Some("owner"));
        assert_eq!(account_dialog(trust), Some("trust"));
        assert_eq!(account_dialog("❯ Try \"how do I log an error?\""), None);
        assert!(account_dialog_text("owner", 3, "acme").contains("pane 3"));
    }

    #[test]
    fn account_switch_resumes_only_the_same_agent() {
        for tool in ["claude", "codex"] {
            let account = crate::account::Account {
                tool: tool.into(),
                name: "work".into(),
                ..Default::default()
            };
            let mut config = crate::config::Config::default();
            config
                .agent_commands
                .insert(tool.into(), format!("{tool} --model 'custom model'"));
            let run = |same, session| {
                account_switch_line("/tmp/my imkr", &config, &account, same, session)
            };
            let resumed = run(true, Some("saved-session"));
            assert!(resumed.contains("saved-session"));
            assert!(resumed.contains("custom model"));
            assert!(resumed.contains(if tool == "codex" {
                "resume"
            } else {
                "--resume"
            }));
            let fresh = run(false, Some("foreign-session"));
            assert!(!fresh.contains("foreign-session"));
            assert!(!fresh.contains("resume"));
            assert!(fresh.contains("custom model"));
            assert!(fresh.contains("'/tmp/my imkr' account run"));
            let fallback = run(true, None);
            assert!(fallback.contains(if tool == "codex" {
                "--last"
            } else {
                "--continue"
            }));
        }
    }

    /// A switch of account restarts the agent, and a restart empties its
    /// input line — the line lives nowhere else. That can throw away a
    /// decision typed in five seconds earlier. So the
    /// automatic way waits for it; a switch asked for by hand is refused
    /// in `switch_account`, so the person can decide.
    #[test]
    fn only_a_resting_agent_moves_ahead_of_its_limit() {
        assert!(switches_ahead(Some(AgentState::Idle)));
        assert!(switches_ahead(Some(AgentState::Done)));
        // At work it would lose its turn, asking it would lose the
        // question; a failed one is the limit's own case.
        for state in [AgentState::Working, AgentState::Blocked, AgentState::Failed] {
            assert!(!switches_ahead(Some(state)), "{state:?}");
        }
        assert!(!switches_ahead(None));
    }

    #[test]
    fn a_switch_waits_for_an_unsent_line_but_not_for_ever() {
        use std::time::Duration;
        // Nothing unsent: nothing to weigh.
        assert_eq!(switch_waits_for(None, Duration::ZERO), Wait::No);
        assert_eq!(
            switch_waits_for(None, UNSENT_WAIT + Duration::from_secs(1)),
            Wait::No
        );
        // Both kinds are the same good: a message imkr typed in, and a
        // line a human began. A half-written line is no less the user's
        // than a message is.
        for what in [Unsent::Message, Unsent::Line] {
            assert_eq!(
                switch_waits_for(Some(what), Duration::ZERO),
                Wait::Yes(what)
            );
            assert_eq!(
                switch_waits_for(
                    Some(what),
                    UNSENT_WAIT.saturating_sub(Duration::from_secs(1))
                ),
                Wait::Yes(what)
            );
            // But not for ever: an agent at its limit never takes it, and
            // a standstill nobody sees is no better than the loss.
            assert_eq!(
                switch_waits_for(Some(what), UNSENT_WAIT),
                Wait::GiveUp(what)
            );
            assert_eq!(
                switch_waits_for(Some(what), UNSENT_WAIT + Duration::from_secs(60)),
                Wait::GiveUp(what)
            );
        }
        // The two reasons must read differently — the message names which
        // of the two it is, and the user acts differently on each.
        assert_ne!(Unsent::Message.what(), Unsent::Line.what());
        // And neither may carry a gap from a broken line continuation:
        // that happened twice in this change and is invisible in code.
        for what in [Unsent::Message, Unsent::Line] {
            assert!(
                !what.what().contains("  "),
                "double space in {:?}: {:?}",
                what,
                what.what()
            );
        }
    }
}
