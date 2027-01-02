//! What the program in a pane is doing, for coding agents: working, waiting
//! for the user, or done.
//!
//! Agents can report it themselves through `imkr status` (from their
//! hooks). Without that, imkr guesses from the foreground program, how
//! recently it wrote output, and questions on the screen.

use crate::locks::RecoverRw;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentState {
    /// Busy, writing output or thinking.
    Working,
    /// Waiting for the user: a permission prompt or a question.
    Blocked,
    /// Done with its turn, ready for the next prompt.
    Idle,
    /// Finished while the user was elsewhere and not looked at since. Only
    /// shown, never reported: it is `Idle` the user has not seen yet.
    Done,
    /// Stopped by an error: a used up limit, a refused login, an API error.
    /// It waits for the user like `Blocked`, but nothing will answer it.
    Failed,
    /// Its turn is over, but a job it started still runs in the background
    /// (a shell, a monitor, an agent): it goes on by itself when the job
    /// ends. Not done, and nothing for the user to do. Only shown, never
    /// reported: Claude Code says so on its screen, no hook tells it.
    Background,
}

impl AgentState {
    pub fn symbol(self) -> &'static str {
        match self {
            // The resting frame of Claude Code's spinner, as the app draws it.
            AgentState::Working => "✢",
            AgentState::Blocked => "◆",
            AgentState::Idle => "✓",
            AgentState::Done => "✦",
            AgentState::Failed => "✗",
            AgentState::Background => "◔",
        }
    }

    /// The state `name` names, as `name` gives it.
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Working,
            Self::Blocked,
            Self::Idle,
            Self::Done,
            Self::Failed,
            Self::Background,
        ]
        .into_iter()
        .find(|state| state.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            AgentState::Working => "working",
            AgentState::Blocked => "blocked",
            AgentState::Idle => "idle",
            AgentState::Done => "done",
            AgentState::Failed => "failed",
            AgentState::Background => "background",
        }
    }
}

/// Programs recognised as coding agents, by the name they run under.
const AGENTS: &[&str] = &[
    "claude",
    "codex",
    "opencode",
    "aider",
    "gemini",
    "crush",
    "goose",
    "amp",
    "cursor-agent",
    "qwen",
    "kilo",
    "pi",
];

/// Shells: a pane running one of these in the foreground has no agent.
const SHELLS: &[&str] = &["bash", "zsh", "fish", "sh", "dash", "nu", "elvish", "xonsh"];

/// Output within this time counts as working.
pub const ACTIVE: Duration = Duration::from_millis(1500);

/// How long an agent with an error on its screen is quiet before it counts
/// as stopped by it: a working agent keeps drawing its spinner.
pub const QUIET_ERROR: Duration = Duration::from_secs(5);

/// The user's own additions from the config: programs that are agents,
/// and phrases that mean a question waits. See `configure`.
static EXTRA: std::sync::RwLock<(Vec<String>, Vec<String>)> =
    std::sync::RwLock::new((Vec::new(), Vec::new()));

/// Takes the config's `extra_agents` and `question_phrases`.
pub fn configure(agents: &[String], phrases: &[String]) {
    *EXTRA.write_ok() = (agents.to_vec(), phrases.to_vec());
}

/// Whether `name` is an agent imkr knows or one of the config's
/// `extra_agents`.
pub fn is_agent(name: &str) -> bool {
    AGENTS.contains(&name) || EXTRA.read_ok().0.iter().any(|a| a == name)
}

/// The agents whose hooks fetch their mail, and say which
/// prompts they take (`UserPromptSubmit`). pi's extension reports its state
/// alone.
///
/// Codex measured at 0.163 with its real frontend: `Stop` with
/// `decision: block` keeps it in the same turn (same `turn_id`, the next
/// `Stop` says `stop_hook_active`) and hands the model `reason` as a
/// `<hook_prompt>` user message; `UserPromptSubmit`'s `additionalContext`
/// reaches the model as a developer message right after the prompt. A
/// Codex whose hooks were never trusted runs none of them, never takes
/// mail and keeps the typed delivery.
const HOOK_MAIL_AGENTS: &[&str] = &["claude", "codex"];

/// Whether the hooks of `agent` do that (`HOOK_MAIL_AGENTS`).
pub fn hook_takes_mail(agent: &str) -> bool {
    HOOK_MAIL_AGENTS.contains(&agent)
}

/// Agents that take input while they work and queue it for their next step
/// (Claude Code shows it as a queued message). Messages for them need not
/// wait until they are idle, which a long task may never be.
const QUEUES_INPUT: &[&str] = &["claude"];

/// Whether a message may be typed into `agent` while it works.
pub fn queues_input(agent: &str) -> bool {
    QUEUES_INPUT.contains(&agent)
}

/// The agent name if `argv` (a process's command line) runs one, looking at
/// the program and, for interpreters like node, its script: one imkr knows
/// or one of the config's `extra_agents`.
pub fn agent_name(argv: &[String]) -> Option<String> {
    agent_match(argv).map(|(name, _)| name)
}

/// `agent_name` with where the name came from: `known` or `config`.
pub fn agent_match(argv: &[String]) -> Option<(String, &'static str)> {
    let extra = EXTRA.read_ok();
    argv.iter().take(2).find_map(|arg| {
        let base = arg.rsplit('/').next().unwrap_or(arg);
        let base = base.strip_suffix(".js").unwrap_or(base);
        if let Some(agent) = AGENTS.iter().find(|agent| **agent == base) {
            return Some(((*agent).to_owned(), "known"));
        }
        extra
            .0
            .iter()
            .find(|agent| *agent == base)
            .map(|agent| (agent.clone(), "config"))
    })
}

/// The agent `argv` runs among those imkr knows by itself, leaving out the
/// config's `extra_agents`: the name it is sure of. A hook names its agent
/// with these words (`imkr status --agent`), and an alias in the config —
/// a renamed `claude` — would name the pane differently from what its own
/// hooks say, so the server must not compare with it (#1972).
pub fn known_agent(argv: &[String]) -> Option<&'static str> {
    argv.iter().take(2).find_map(|arg| {
        let base = arg.rsplit('/').next().unwrap_or(arg);
        let base = base.strip_suffix(".js").unwrap_or(base);
        AGENTS.iter().find(|agent| **agent == base).copied()
    })
}

pub fn is_shell(argv: &[String]) -> bool {
    argv.first().is_some_and(|arg| {
        let base = arg.rsplit('/').next().unwrap_or(arg);
        SHELLS.contains(&base.trim_start_matches('-'))
    })
}

/// What an agent's transcript tells about it: the model of its last
/// answer and how many tokens of context that answer was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub model: String,
    pub context: u64,
}

impl Meta {
    /// What an answer of Claude Code's tells, as its transcript has it.
    pub fn of_message(message: &serde_json::Value) -> Option<Self> {
        let usage = message["usage"].as_object()?;
        let model = message["model"].as_str()?;
        // Synthetic answers (errors, interruptions) are no model's.
        if model.starts_with('<') {
            return None;
        }
        let context = [
            "input_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ]
        .iter()
        .filter_map(|key| usage.get(*key)?.as_u64())
        .sum();
        Some(Self {
            model: model.to_owned(),
            context,
        })
    }

    /// Short, for lists: `opus 5.5 · 297k`.
    pub fn label(&self) -> String {
        format!("{} · {}", short_model(&self.model), tokens(self.context))
    }
}

/// `claude-opus-5-5` → `opus 5.5`, `claude-sonnet-4-5-20250929` →
/// `sonnet 4.5`; other names as they are.
pub fn short_model(id: &str) -> String {
    let id = id.strip_prefix("claude-").unwrap_or(id);
    let id = id.split('[').next().unwrap_or(id);
    let mut parts: Vec<&str> = id.split('-').collect();
    // A date at the end.
    if parts
        .last()
        .is_some_and(|p| p.len() == 8 && p.chars().all(|c| c.is_ascii_digit()))
    {
        parts.pop();
    }
    let Some(digits) = parts
        .iter()
        .position(|p| p.chars().all(|c| c.is_ascii_digit()))
    else {
        return id.to_owned();
    };
    format!(
        "{} {}",
        parts[..digits].join("-"),
        parts[digits..].join(".")
    )
}

/// `296636` → `297k`, `1234567` → `1.2M`.
#[expect(
    clippy::cast_precision_loss,
    reason = "shown to one decimal, the lost digits never show"
)]
pub fn tokens(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..999_500 => format!("{}k", (n + 500) / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// Phrases agents and other tools show when they wait for an answer.
const QUESTIONS: &[&str] = &[
    "Do you want to",
    "Would you like to",
    "(y/n)",
    "[y/N]",
    "[Y/n]",
    "Allow this",
    "Press Enter to continue",
    "Waiting for your approval",
    // Claude Code's dialogs before a session starts (trust this folder,
    // settings errors): no hook has run yet to say it waits.
    "Enter to confirm",
    "trust this folder",
];

/// Whether the last lines written show a question: the bottom of the
/// screen, or above the empty rows of a screen not yet full.
pub fn asks_question(screen: &crate::term::Parser) -> bool {
    question_phrase(screen).is_some()
}

/// The phrase that makes `asks_question` see a question, if one does.
pub fn question_phrase(screen: &crate::term::Parser) -> Option<String> {
    if let Some(dialog) = codex_dialog(screen) {
        return Some(dialog);
    }
    let (_, cols) = screen.size();
    let last = last_row(screen);
    let text = screen.contents_between(last.saturating_sub(14), 0, last, cols);
    if let Some(q) = QUESTIONS.iter().find(|q| text.contains(**q)) {
        return Some((*q).to_owned());
    }
    let extra = EXTRA.read_ok();
    extra
        .1
        .iter()
        .find(|q| !q.is_empty() && text.contains(q.as_str()))
        .cloned()
}

/// Which kind of rights the end of `screen` asks the user for, if any:
/// `trust` (a folder, Claude Code or Codex), `owner` (a conversation
/// started under another login) or `permission` (a tool or command to
/// allow). Those are the user's to answer, never an agent's: `imkr send
/// --key` refuses while one shows.
pub fn asks_for_rights(screen: &crate::term::Parser) -> Option<&'static str> {
    let rows: Vec<(String, bool)> = screen.live_rows().collect();
    let end = rows.iter().rposition(|(row, _)| !row.trim().is_empty());
    let end = end.map_or(rows.len(), |last| last + 1);
    let mut text = String::new();
    for (row, goes_on) in &rows[end.saturating_sub(21)..end] {
        text += row;
        text += if *goes_on { "" } else { " " };
    }
    // In a narrow pane the program breaks its question in two rows.
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let has = |phrases: &[&str]| phrases.iter().any(|p| text.contains(p));
    if has(&[
        "Is this a project you created or one you trust",
        "Yes, I trust this folder",
        "Yes, I trust this repository",
        "Trust this folder?",
        "Trust and continue",
        "Do you trust the files in this folder",
    ]) {
        Some("trust")
    } else if has(&["This session belongs to another"]) {
        Some("owner")
    } else if has(&[
        "Do you want to proceed?",
        "Do you want to make this edit",
        "Do you want to create",
        "Do you want to allow",
        "Allow tool?",
        "Allow this",
        "Waiting for your approval",
    ]) || match codex_dialog(screen).as_deref() {
        // Codex asks to run a command, or an MCP tool ("Allow the …
        // server to run tool …?") in its generic form dialog.
        Some("Press enter to confirm or esc to cancel") => true,
        Some("enter to submit esc to cancel") => text.contains("Allow"),
        _ => false,
    } || (has(&["Do you want to "]) && claude_wants_leave(screen))
    {
        Some("permission")
    } else {
        None
    }
}

/// Whether a dialog or a menu of the agent stands on `screen`: it takes the
/// keys, and Enter chooses there. Known by its form, what it is operated
/// with, and never by its words: those change with each question, and an
/// answer can hold them too (#2099).
///
/// `agent` is the name of the one that runs there, as far as it is known.
/// What Claude Code marks its chosen option with is also what many a shell
/// prompts with: under `❯ aider` that is no dialog. A name of the config's
/// (`extra_agents`) can be a renamed `claude`, so only an agent imkr knows to
/// be another is left out.
///
/// One that Claude Code holds back while a line is begun counts too: the next
/// key can bring it up.
pub fn in_dialog(agent: Option<&str>, screen: &crate::term::Parser) -> bool {
    codex_dialog(screen).is_some()
        || codex_picks(screen)
        || (may_be_claude(agent)
            && (claude_picks(screen) || crate::pane::holds_a_dialog_back(screen)))
}

/// Whether the dialog on `screen` can be said yes or no to. That is how Claude
/// Code asks for leave, whatever for and however its version draws it (2.1.233 to
/// 2.1.358); `/model` and `/config`, which the user opens, have no such options.
/// Enough to say that somebody is waited for, not for what: see
/// `conversation::shown`.
pub fn asks_yes_or_no(agent: Option<&str>, screen: &crate::term::Parser) -> bool {
    if !in_dialog(agent, screen) {
        return false;
    }
    let rows: Vec<String> = screen.live_rows().map(|(row, _)| row).collect();
    let option = |row: &String| {
        let row = row.trim_start_matches([' ', '│', '❯']);
        let text = row.trim_start_matches(|c: char| c.is_ascii_digit());
        let text = text.strip_prefix(". ").filter(|_| text.len() < row.len());
        text.and_then(|text| text.split([' ', ',']).next())
            .is_some_and(|word| ["Yes", "No"].contains(&word))
    };
    under_the_last_line(&rows).iter().any(option)
}

fn may_be_claude(agent: Option<&str>) -> bool {
    agent.is_none_or(|name| name == "claude" || !AGENTS.contains(&name))
}

/// Whether `in_dialog` knows the dialogs of `agent`, so that none found
/// means that none is there.
pub fn dialogs_known(agent: Option<&str>) -> bool {
    agent == Some("codex") || may_be_claude(agent)
}

/// Codex 0.175's lists, `Implement this plan?` among them. Its hooks say that
/// it is idle there.
fn codex_picks(screen: &crate::term::Parser) -> bool {
    codex_controls(screen).ends_with("enter select esc back")
}

/// How Claude Code says which key leaves a dialog.
const LEAVES: &[&str] = &["esc to cancel", "esc to close", "esc to go back"];

/// Whether a dialog of Claude Code stands in the place of its input line, or
/// under it. Measured with 2.1.357 in panes of 12 to 40 rows: its last rows
/// tell its keys, and where a low pane cuts those off, the chosen option is
/// marked still.
fn claude_picks(screen: &crate::term::Parser) -> bool {
    let rows: Vec<String> = screen.live_rows().map(|(row, _)| row).collect();
    let under = under_the_last_line(&rows);
    // Codex's input line, or an option of its own dialogs.
    if under.iter().any(|row| row.starts_with('›')) {
        return false;
    }
    let marked =
        |row: &String| row.trim_matches([' ', '│']).starts_with('❯') || row.contains("  ❯ ");
    // With that in sight, the mark is one in the user's status line.
    let has_its_input_line = crate::pane::own_input_line(screen).is_some();
    under.iter().any(|row| tells_how_to_leave(row))
        || (!has_its_input_line && under.iter().any(marked))
}

/// Whether `row` is a line that parts what Claude Code draws.
fn parts(row: &str) -> bool {
    let row = row.trim();
    row.chars().count() >= 10 && (row.chars().all(|c| c == '─') || row.chars().all(|c| c == '▔'))
}

/// What stands under the last such line. What an agent or its command writes
/// stands above it, or within the dialog: it cannot hide the dialog's own last
/// rows.
fn under_the_last_line(rows: &[String]) -> &[String] {
    let last = rows.iter().rposition(|row| parts(row));
    &rows[last.map_or(0, |at| at + 1)..]
}

fn tells_how_to_leave(row: &str) -> bool {
    row.split('·').any(|key| {
        let key = key.trim().to_lowercase();
        LEAVES.iter().any(|leaves| key.starts_with(leaves))
    })
}

/// Whether the dialog of Claude Code on `screen` is one for a permission, not
/// a question with options to go through (`↑/↓ to navigate`).
fn claude_wants_leave(screen: &crate::term::Parser) -> bool {
    let keys = screen.live_rows().map(|(row, _)| row);
    let keys = keys.filter(|row| !row.trim().is_empty()).last();
    claude_picks(screen) && keys.is_some_and(|row| !row.contains("to navigate"))
}

/// Codex redraws its dialog (and sometimes a spinner) while waiting. Look
/// for its live controls at the bottom, not question text in the transcript.
pub fn codex_dialog(screen: &crate::term::Parser) -> Option<String> {
    let controls = codex_controls(screen);
    [
        "Press enter to confirm or esc to cancel",
        "tab to add notes enter to submit answer esc to interrupt",
        "tab or esc to clear notes enter to submit answer",
        // MCP tool approvals use the generic form dialog controls.
        "enter to submit esc to cancel",
        // Codex 0.174's "Trust this folder?" before a session starts: no
        // hook runs yet, so only the screen says it waits.
        "enter continue esc back ^c quit",
    ]
    .into_iter()
    .find(|footer| controls.ends_with(footer))
    .map(str::to_owned)
}

/// The last words on `screen`, where Codex tells the keys of a dialog.
/// Joined: a narrow pane wraps them.
fn codex_controls(screen: &crate::term::Parser) -> String {
    let mut rows: Vec<String> = screen.live_rows().map(|(row, _)| row).collect();
    rows.retain(|row| row.contains(char::is_alphanumeric));
    rows[rows.len().saturating_sub(4)..]
        .join(" ")
        .split_whitespace()
        .filter(|word| !matches!(*word, "|" | "·"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What Codex writes as long as a turn of its runs.
const CODEX_RUNS: &str = "esc to interrupt";

/// The same when something not sent stands in its input line. `esc to
/// interrupt` comes after it, where there is room.
const CODEX_QUEUES: &str = "tab to queue";

/// What the lists of messages begin with that wait for Codex's turn, sent
/// with Enter or Tab while it runs. They stand right above its input line.
const CODEX_WAITING: [&str; 2] = ["• Messages to be", "• Queued follow-up"];

/// Whether Codex's screen says that its turn still runs: in the row right
/// above its input line (`Working (5s • esc to interrupt)`) and the messages
/// that wait for the turn, or, while an answer comes in, at the start of the
/// last status row below it. Nowhere else: the conversation may hold the same
/// words, and so may the session's title in the status, which is the first
/// prompt. An answer that is such a row may stand right above the input line:
/// Codex draws the time of its own dim, and no answer.
///
/// Measured with Codex 0.175 at 30, 48 and 200 columns. Both are gone once
/// the turn is over or interrupted. While a list (`/`, `@`) or the help (`?`)
/// is open in a pause of the answer, nothing on the screen says that the
/// turn runs, and it is not seen here.
pub fn codex_works(screen: &crate::term::Parser) -> bool {
    let (_, cols) = screen.size();
    let rows: Vec<String> = screen
        .live_rows()
        .map(|(row, _)| row.trim_end().to_owned())
        .collect();
    let blank = |row: &&String| row.trim().is_empty();
    let Some(input) = rows.iter().rposition(|r| r == "›" || r.starts_with("› ")) else {
        return false;
    };
    let hint = rows[input + 1..]
        .iter()
        .rfind(|row| !blank(row))
        .map_or("", |row| row.trim_start());
    let hint = hint.strip_prefix("← for agents · ").unwrap_or(hint);
    let dim = |row: usize| {
        u16::try_from(row).is_ok_and(|row| {
            let mut cells = (0..cols).filter_map(|col| screen.live_cell(row, col));
            cells.any(|cell| cell.dim() && cell.contents() == "(")
        })
    };
    above_waiting(&rows[..input]).is_some_and(|row| codex_clock(&rows[row]) && dim(row))
        || [CODEX_RUNS, CODEX_QUEUES]
            .iter()
            .any(|runs| hint.starts_with(runs))
}

/// The index of the last of `rows` with something in it that is none of a list of messages
/// waiting for Codex's turn (`CODEX_WAITING`).
fn above_waiting(rows: &[String]) -> Option<usize> {
    let written = |(_, row): &(usize, &String)| !row.trim().is_empty();
    let mut rows = rows.iter().enumerate().rev().filter(written);
    loop {
        let (at, last) = rows.next()?;
        // The rows of a list are indented, as those of an answer are.
        let first = if last.starts_with(' ') {
            rows.find(|(_, row)| !row.starts_with(' '))?.1
        } else {
            last
        };
        if !CODEX_WAITING.iter().any(|list| first.starts_with(list)) {
            return Some(at);
        }
    }
}

/// Whether `row` is the one in which Codex counts the time of its turn:
/// `Working (1m 05s • esc to interrupt)`. A narrow pane cuts it off:
/// `Working (7s • esc to interrup…`. It begins at the edge; the further
/// lines of an answer are indented.
fn codex_clock(row: &str) -> bool {
    if row.starts_with(' ') {
        return false;
    }
    let Some((time, hint)) = row
        .split_once(" (")
        .and_then(|(_, rest)| rest.split_once(" • "))
    else {
        return false;
    };
    let counts = time.starts_with(|c: char| c.is_ascii_digit())
        && time
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, 'h' | 'm' | 's' | ' '));
    let cut = hint.trim_end().strip_suffix('…');
    counts && (hint.starts_with(CODEX_RUNS) || cut.is_some_and(|hint| CODEX_RUNS.starts_with(hint)))
}

/// The state of a Codex whose hooks `reported` nothing, `state` being the
/// guess from how long it is quiet: working while its screen says so
/// (`works`, `codex_works`).
///
/// Quiet is no proof with Codex. It counts the seconds while it thinks or
/// runs a command, but with `tui.animations = false` it writes nothing at
/// all while an answer pauses (14 s measured). Taken for idle, it got
/// messages typed into its turn and was told to its keeper as done.
pub fn quiet_codex(
    state: AgentState,
    reported: Option<AgentState>,
    agent: Option<&str>,
    works: impl FnOnce() -> bool,
) -> AgentState {
    let guessed = reported.is_none() && matches!(state, AgentState::Idle | AgentState::Failed);
    if guessed && agent == Some("codex") && works() {
        AgentState::Working
    } else {
        state
    }
}

/// Codex's transcript can retain old approval wording next to the normal
/// composer. Only live dialog controls count for this agent.
pub fn question_for(argv: &[String], screen: &crate::term::Parser) -> Option<String> {
    if agent_name(argv).as_deref() == Some("codex") {
        codex_dialog(screen)
    } else {
        question_phrase(screen)
    }
}

/// What agents print when a turn ends in an error, with the reason shown
/// for it. Looked for only at the bottom of a quiet agent's screen.
///
/// **This list decides what the pane shows, not what imkr does about it.**
/// Whether a used up account is left for a free one is decided by a
/// *second* list, in `account::used_up_in` — the only gate to the
/// automatic switch. The two ran apart once: this list matched “weekly
/// limit” as a substring, the other wanted “weekly limit reached”, so an
/// agent showed ✗ “limit reached” and stood at a full account anyway
///. A wording added here belongs there too.
const FAILURES: &[(&str, &str)] = &[
    ("usage limit", "limit reached"),
    ("hit your limit", "limit reached"),
    ("session limit", "limit reached"),
    ("weekly limit", "limit reached"),
    ("limit reached", "limit reached"),
    ("rate limit", "limit reached"),
    ("Rate limit", "limit reached"),
    ("rate_limit", "limit reached"),
    ("credit balance is too low", "no credit"),
    ("Please run /login", "login refused"),
    ("OAuth token has expired", "login refused"),
    ("authentication_error", "login refused"),
    ("overloaded", "overloaded"),
    ("Overloaded", "overloaded"),
    ("API Error", "API error"),
    ("stream error", "API error"),
    ("stream disconnected", "API error"),
];

/// Why the agent stopped, when the bottom of its screen shows an error.
pub fn failure(screen: &crate::term::Parser) -> Option<&'static str> {
    let (_, cols) = screen.size();
    let last = last_row(screen);
    let text = screen.contents_between(last.saturating_sub(7), 0, last, cols);
    FAILURES
        .iter()
        .find(|(phrase, _)| text.contains(phrase))
        .map(|(_, reason)| *reason)
}

/// The reason shown for an error Claude Code's `StopFailure` hook names.
pub fn failure_reason(error: &str) -> &'static str {
    match error {
        "rate_limit" => "limit reached",
        "overloaded" => "overloaded",
        "authentication_failed" | "oauth_org_not_allowed" => "login refused",
        "billing_error" => "no credit",
        "max_output_tokens" => "answer too long",
        _ => "API error",
    }
}

/// The last row of the screen with text on it.
fn last_row(screen: &crate::term::Parser) -> u16 {
    let (rows, cols) = screen.size();
    screen
        .rows(0, cols)
        .take(rows as usize)
        .enumerate()
        .filter(|(_, row)| !row.trim().is_empty())
        .map(|(i, _)| u16::try_from(i).unwrap_or(u16::MAX))
        .last()
        .unwrap_or(rows.saturating_sub(1))
}

/// The last `max` lines with text at the bottom of the screen, without
/// the frames agents draw around them: what a waiting agent asks, or what
/// a finished one said last.
pub fn tail(screen: &crate::term::Parser, max: usize) -> String {
    let (_, cols) = screen.size();
    let last = last_row(screen);
    let text = screen.contents_between(last.saturating_sub(29), 0, last, cols);
    let frame: &[char] = &['│', '╭', '╮', '╰', '╯', '─', '┃', '|'];
    let lines: Vec<&str> = text
        .lines()
        .map(|line| line.trim_end().trim_matches(frame).trim_end())
        .filter(|line| !line.trim().is_empty() && !line.chars().all(|c| frame.contains(&c)))
        .collect();
    lines[lines.len().saturating_sub(max)..].join("\n")
}

/// The state to show, from what is known about a pane. `reported` comes
/// from `imkr status`, `since_output` is the time since the last output,
/// `asking` whether an unanswered question is on the screen.
pub fn state(
    argv: &[String],
    reported: Option<AgentState>,
    since_output: Duration,
    asking: bool,
    failed: bool,
) -> Option<AgentState> {
    // A script run by a shell, like `bash /usr/bin/claude`, is the agent,
    // not the shell.
    let agent = agent_name(argv);
    if argv.is_empty() || (agent.is_none() && is_shell(argv)) {
        return None;
    }
    // For Codex `asking` is a live modal, not a transcript phrase. It
    // remains blocked even while drawing, or after an old hook said idle.
    if agent.as_deref() == Some("codex") && asking {
        return Some(AgentState::Blocked);
    }
    // Working, said or guessed, but quiet with an error at the bottom: the
    // turn ended in it, and no hook says so (Codex, or an older Claude).
    let quiet_error = failed && since_output >= QUIET_ERROR;
    match reported {
        Some(AgentState::Working) if quiet_error => return Some(AgentState::Failed),
        Some(_) => return reported,
        None => {}
    }
    agent?;
    Some(if since_output < ACTIVE {
        AgentState::Working
    } else if quiet_error {
        AgentState::Failed
    } else if asking {
        AgentState::Blocked
    } else {
        AgentState::Idle
    })
}

/// Agents whose screen is read past what their hooks said
/// (`past_its_turn`): they go on by themselves after their turn — when a
/// job they started in the background ends, they take it up without a
/// prompt and without a hook saying so — and after a question is answered,
/// and they draw a spinner while they work. Codex has background terminals
/// too, but polls them within its turn and does not wake up for them. An idle
/// Codex is looked at for its spinner only: the hooks of a turn that cannot be
/// told to be this pane's say nothing (`codex_turn`).
const READ_PAST_HOOKS: &[&str] = &["claude"];

/// What an `Idle` or `Blocked` agent named `agent` is doing past what its
/// hooks said, from its screen.
///
/// Idle: working again while its spinner runs (`spinner`), a turn taken up
/// by itself that no hook reports; waiting in the background while it
/// names jobs of its own still running (`jobs`).
///
/// Blocked: working while its spinner runs. Claude Code asks even with
/// permissions skipped — a safety check (`Dangerous rm operation on
/// possibly-empty variable path`) that blocks by itself after two
/// minutes — and its `PermissionRequest` hook says blocked. Once that is
/// answered, or blocked by itself, no hook fires until its next tool
/// starts, which is minutes away while the command runs or it thinks
/// (Bug #1820). The spinner sits right above its input line, which a
/// dialog replaces: while it shows, nothing waits for an answer.
///
/// Else `state`.
pub fn past_its_turn(
    state: AgentState,
    agent: Option<&str>,
    spinner: impl FnOnce() -> bool,
    jobs: impl FnOnce() -> bool,
) -> AgentState {
    let wakes = agent.is_some_and(|a| READ_PAST_HOOKS.contains(&a));
    let looked_at = match state {
        AgentState::Idle => wakes || agent == Some("codex"),
        AgentState::Blocked => wakes,
        _ => false,
    };
    if !looked_at {
        state
    } else if spinner() {
        AgentState::Working
    } else if wakes && state == AgentState::Idle && jobs() {
        AgentState::Background
    } else {
        state
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A working agent's symbol is the resting frame of Claude Code's
    /// spinner, the same the app draws (and turns) for it
    /// (android `Glyphs.look`, `Glyphs.SPINNER`).
    #[test]
    fn working_is_the_apps_spinner_at_rest() {
        assert_eq!(AgentState::Working.symbol(), "✢");
    }

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(std::string::ToString::to_string).collect()
    }

    /// Only Claude Code wakes for its jobs: an idle one naming jobs waits
    /// in the background, one whose spinner runs works again (no hook says
    /// so), Codex works while its spinner runs, the others stay idle. A blocked one whose spinner
    /// runs works (its question was answered, Bug #1820), its jobs never
    /// looked at; other reported states are never looked at.
    #[test]
    fn an_idle_claude_is_looked_at_again() {
        let never = || -> bool { panic!("not looked at") };
        let yes = || true;
        let no = || false;
        let idle = AgentState::Idle;
        assert_eq!(
            past_its_turn(idle, Some("claude"), no, yes),
            AgentState::Background
        );
        assert_eq!(
            past_its_turn(idle, Some("claude"), yes, never),
            AgentState::Working
        );
        assert_eq!(past_its_turn(idle, Some("claude"), no, no), idle);
        for agent in [Some("pi"), None] {
            assert_eq!(past_its_turn(idle, agent, never, never), idle, "{agent:?}");
        }
        let codex = |spinner: fn() -> bool| past_its_turn(idle, Some("codex"), spinner, never);
        assert_eq!(codex(no), idle);
        assert_eq!(codex(yes), AgentState::Working);
        let blocked = AgentState::Blocked;
        assert_eq!(
            past_its_turn(blocked, Some("claude"), yes, never),
            AgentState::Working
        );
        assert_eq!(past_its_turn(blocked, Some("claude"), no, never), blocked);
        for agent in [Some("codex"), Some("pi"), None] {
            assert_eq!(
                past_its_turn(blocked, agent, never, never),
                blocked,
                "{agent:?}"
            );
        }
        for state in [AgentState::Working, AgentState::Failed, AgentState::Done] {
            assert_eq!(past_its_turn(state, Some("claude"), never, never), state);
        }
        assert_eq!(
            AgentState::from_name("background"),
            Some(AgentState::Background)
        );
    }

    fn screen(text: &str) -> crate::term::Parser {
        let mut parser = crate::term::Parser::new(10, 60, 0);
        parser.process(text.as_bytes());
        parser
    }

    /// What asks for rights is found, so `send` refuses it; a
    /// question or a menu is not, so `send --key` can answer it.
    #[test]
    fn rights_are_told_apart_from_questions() {
        let at = |fixture: &str| {
            let mut parser = crate::term::Parser::new(40, 120, 0);
            parser.process(fixture.replace('\n', "\r\n").as_bytes());
            asks_for_rights(&parser)
        };
        assert_eq!(
            at(include_str!("fixtures/codex-0.174.0/trust.txt")),
            Some("trust")
        );
        assert_eq!(
            at(
                " Quick safety check: Is this a project you created or one you trust?\n ❯ 1. Yes, I trust this folder\n   2. No, exit"
            ),
            Some("trust")
        );
        assert_eq!(at("This session belongs to another account"), Some("owner"));
        assert_eq!(
            at("Bash command\n rm -rf build\n Do you want to proceed?\n ❯ 1. Yes\n   2. No"),
            Some("permission")
        );
        // As Claude Code breaks it in 24 columns.
        for broken in [
            " touch made-by-helper\n\n Do you want to\n proceed?\n ❯ 1. Yes\n   2. No",
            " Do you want to make\n this edit to main.rs?\n ❯ 1. Yes\n   2. No",
        ] {
            assert_eq!(at(broken), Some("permission"), "{broken}");
        }
        assert_eq!(
            at(include_str!("fixtures/codex-0.163.0/mcp-approval.txt")),
            Some("permission")
        );
        for free in [
            include_str!("fixtures/codex-0.163.0/question.txt"),
            "Which approach?\n ❯ 1. Small\n   2. Large",
            "~/Development/imkr % ",
        ] {
            assert_eq!(at(free), None, "{free}");
        }
    }

    /// Taken from the real programs, Claude Code 2.1.357 and Codex 0.175,
    /// each with its rights and whether a key goes into a dialog there.
    #[test]
    fn a_dialog_is_known_by_its_form_and_not_by_its_words() {
        let screen = |rows, cols, text: &str| {
            let mut parser = crate::term::Parser::new(rows, cols, 0);
            parser.process(text.trim_end().replace('\n', "\r\n").as_bytes());
            parser
        };
        macro_rules! real {
            ($name:literal) => {
                ($name, include_str!(concat!("fixtures/", $name, ".txt")))
            };
        }
        let permission = Some("permission");
        for ((name, text), rights) in [
            (real!("claude-2.1.357/overwrite"), permission),
            (real!("claude-2.1.357/notebook"), permission),
            (real!("claude-2.1.357/helpers-narrow"), permission),
            (real!("claude-2.1.357/long-narrow"), permission),
            (real!("claude-2.1.357/trust-home"), Some("trust")),
            (real!("claude-2.1.357/exit-plan"), None),
            (real!("claude-2.1.357/plan-small"), None),
            (real!("claude-2.1.357/model"), None),
            // "Do you want to use red or blue?": another agent may answer.
            (real!("claude-2.1.357/question"), None),
            (real!("claude-2.1.357/config"), None),
            // So low that the row with the keys is cut off.
            (real!("claude-2.1.357/mcp-low"), None),
            (real!("codex-0.163.0/approval"), permission),
            (real!("codex-0.163.0/question"), None),
            (real!("codex-0.163.0/notes"), None),
            (real!("codex-0.174.0/trust"), Some("trust")),
            (real!("codex-0.175.0/plan"), None),
        ] {
            let screen = screen(40, 120, text);
            assert!(in_dialog(None, &screen), "{name}");
            assert_eq!(asks_for_rights(&screen), rights, "{name}");
            // It stands there still when the user scrolls up.
            let mut scrolled = crate::term::Parser::new(40, 120, 100);
            let before = "before\r\n".repeat(90) + "\x1b[2J\x1b[H";
            scrolled.process((before + &text.trim_end().replace('\n', "\r\n")).as_bytes());
            scrolled.set_scrollback(45);
            assert!(scrolled.rows(0, 6).all(|row| row == "before"), "{name}");
            assert!(in_dialog(None, &scrolled), "{name}");
            assert_eq!(asks_for_rights(&scrolled), rights, "{name}");
        }
        for (name, text) in [
            // "Do you want to proceed? Allow this in the settings."
            real!("claude-2.1.357/said"),
            real!("claude-2.1.357/mcp-answered"),
            real!("claude-2.1.341/safety-check-answered"),
            real!("codex-0.175.0/said"),
            real!("codex-0.175.0/command-48"),
            real!("codex-0.175.0/draft-30"),
        ] {
            assert!(!in_dialog(None, &screen(40, 120, text)), "{name}");
        }
        // A command cannot hide its dialog behind an input line it draws.
        let line = "─".repeat(70);
        let hides = format!("touch x\n{line}\n❯\n{line}");
        let text = include_str!("fixtures/claude-2.1.357/helpers.txt");
        let text = text.replace("touch sub-one.txt", &hides);
        assert!(text.contains(&hides) && in_dialog(None, &screen(40, 120, &text)));
        // Nor does what stands above it.
        let above = include_str!("fixtures/claude-2.1.357/overwrite.txt");
        assert!(in_dialog(
            None,
            &screen(60, 120, &format!("› said\n{above}"))
        ));
        // The command line another agent was started with is none either.
        let text = "❯ aider\nAider v0.86\nModel: some\n> ";
        for (agent, waits) in [
            ("aider", false),
            ("gemini", false),
            ("opencode", false),
            ("codex", false),
            ("claude", true),
            // May be a `claude` by another name.
            ("mine", true),
        ] {
            assert_eq!(
                in_dialog(Some(agent), &screen(24, 80, text)),
                waits,
                "{agent}"
            );
        }
        // Codex has its own form, whatever it was started with.
        let plan = include_str!("fixtures/codex-0.175.0/plan.txt");
        let plan = format!("❯ codex\n{plan}");
        assert!(in_dialog(Some("codex"), &screen(60, 120, &plan)));
        // What is being typed is no dialog, whatever it says.
        let typed = format!("{line}\n❯ 1. Yes · esc to cancel\n{line}\n  ❯ main · ? for shortcuts");
        assert!(!in_dialog(None, &screen(40, 120, &typed)));
        // Nor is the status line, in a session with a name.
        let typed = format!("{line} fix-auth ─\n❯ \n{line}\n  ❯ main");
        assert!(!in_dialog(None, &screen(40, 81, &typed)));
    }

    /// Claude Code 2.1.358 does not wait for the user to stop typing, as 2.1.233
    /// did: it draws the dialog over its input line, with nothing chosen.
    #[test]
    fn a_dialog_held_back_by_a_begun_line_is_one() {
        let screen = |text: &str| {
            let mut parser = crate::term::Parser::new(40, 120, 0);
            parser.process(text.trim_end().replace('\n', "\r\n").as_bytes());
            parser
        };
        macro_rules! real {
            ($name:literal) => {
                include_str!(concat!("fixtures/claude-2.1.358/held-", $name, ".txt"))
            };
        }
        let held = [
            real!("command"),
            real!("command-low"),
            real!("command-narrow"),
            real!("file"),
            real!("question"),
        ];
        for text in held {
            assert!(in_dialog(Some("claude"), &screen(text)), "{text}");
            assert!(!in_dialog(Some("aider"), &screen(text)), "{text}");
        }
        // The same words further up, or in the line itself, are none.
        let line = "─".repeat(70);
        let input = |typed: &str| format!("{line}\n❯ {typed}\n{line}\n  ? for shortcuts");
        let says = "Send or clear your message to answer · ctrl+s to stash";
        for text in [
            format!("● {says}\n\n✻ Worked for 3s\n\n{}", input("")),
            format!(
                "● {says}, and then much more of the answer that comes\n\n{}",
                input("")
            ),
            format!("● Ready\n\n{}", input(says)),
            format!("● {says}"),
        ] {
            assert!(!in_dialog(Some("claude"), &screen(&text)), "{text}");
        }
    }

    #[test]
    fn an_answer_tells_its_model_and_context() {
        let lines = [
            r#"{"type":"user","message":{"content":"hi"}}"#,
            r#"{"type":"assistant","message":{"model":"claude-sonnet-4-5-20250929","usage":{"input_tokens":5,"cache_read_input_tokens":1000,"output_tokens":3}}}"#,
            r#"{"type":"assistant","message":{"model":"claude-opus-5-5","usage":{"input_tokens":2,"cache_creation_input_tokens":2866,"cache_read_input_tokens":296636,"output_tokens":830}}}"#,
            r#"{"type":"assistant","message":{"model":"<synthetic>","usage":{"input_tokens":0}}}"#,
        ];
        let mut told = lines.iter().filter_map(|line| {
            let line: serde_json::Value = serde_json::from_str(line).unwrap();
            Meta::of_message(&line["message"])
        });
        let meta = told.next_back().unwrap();
        assert_eq!(meta.model, "claude-opus-5-5");
        assert_eq!(meta.context, 299_504);
        assert_eq!(meta.label(), "opus 5.5 · 300k");
        assert_eq!(short_model("claude-sonnet-4-5-20250929"), "sonnet 4.5");
        assert_eq!(short_model("gpt-5"), "gpt 5");
        assert_eq!(tokens(1_234_567), "1.2M");
    }

    /// The pane's own agent must be named with the word its hooks say
    /// (`--agent codex`; none, which means claude, for Claude Code), or its
    /// own reports would be dropped as a stranger's (#1972). The command
    /// lines of the installs measured on this machine, wrappers resolved
    /// (`/usr/bin/codex` and Omarchy's account dispatcher both `exec`).
    #[test]
    fn a_panes_agent_is_named_as_its_hooks_name_it() {
        let codex = [
            &[
                "/usr/lib/openai-codex/bin/codex",
                "-c",
                "check_for_update_on_startup=false",
            ][..],
            &[
                "node",
                "/home/u/.npm-global/lib/node_modules/@openai/codex/bin/codex.js",
            ],
            &["/bin/sh", "/usr/bin/codex"],
        ];
        for line in codex {
            assert_eq!(known_agent(&argv(line)), Some("codex"), "{line:?}");
        }
        let claude = argv(&[
            "/home/u/.local/share/mise/installs/claude/latest/claude",
            "--dangerously-skip-permissions",
        ]);
        assert_eq!(known_agent(&claude), Some("claude"));
        // Not recognised, so never compared: their hooks are taken.
        assert_eq!(known_agent(&argv(&["timeout", "300", "codex"])), None);
        assert_eq!(
            known_agent(&argv(&["node", "/x/@anthropic-ai/claude-code/cli.js"])),
            None
        );
        // An alias from `extra_agents` is no name its hooks use.
        assert_eq!(known_agent(&argv(&["/opt/imkr-test-agent"])), None);
    }

    #[test]
    fn the_config_adds_agents_and_question_phrases() {
        assert_eq!(agent_name(&argv(&["imkr-test-agent"])), None);
        configure(&["imkr-test-agent".into()], &["Shall I go on".into()]);
        assert_eq!(
            agent_match(&argv(&["/opt/imkr-test-agent", "-v"])),
            Some(("imkr-test-agent".into(), "config"))
        );
        assert!(asks_question(screen("Shall I go on, then?\r\n").screen()));
        configure(&[], &[]);
    }

    #[test]
    fn tail_drops_frames_and_blank_lines() {
        let parser = screen(
            "one\r\n\r\n╭────╮\r\n│ Do you want to proceed? │\r\n│ ❯ 1. Yes │\r\n╰────╯\r\n",
        );
        assert_eq!(
            tail(parser.screen(), 2),
            " Do you want to proceed?\n ❯ 1. Yes"
        );
        assert_eq!(tail(parser.screen(), 10).lines().count(), 3);
    }

    #[test]
    fn spots_questions_at_the_bottom() {
        let asking = screen("Edit file src/main.rs\r\nDo you want to make this edit?\r\n❯ 1. Yes");
        assert!(asks_question(asking.screen()));
        assert!(!asks_question(screen("Here is the plan.\r\n> ").screen()));
        // A question on a screen not yet full, above its empty rows.
        let mut tall = crate::term::Parser::new(40, 80, 0);
        tall.process(b"Edit main.rs\r\nDo you want to proceed?\r\n 1. Yes\r\n");
        assert!(asks_question(tall.screen()));
        // Claude Code asking whether to trust a new folder, before any hook.
        let trust = screen(
            " Quick safety check: Is this a project you created or one you trust?\r\n \
             ❯ No, exit\r\n   Yes, I trust this folder\r\n Enter to confirm · Esc to cancel",
        );
        assert!(asks_question(trust.screen()));
    }

    /// A Codex screen kept as text, each time in brackets dim as Codex draws
    /// its clock's.
    pub(crate) fn drawn(text: &str) -> String {
        let dim = text.trim_end().replace(" (", " \x1b[2m(");
        dim.replace('\n', "\x1b[22m\r\n")
    }

    /// Codex 0.175 as it drew itself: with its clock, moving and still, and
    /// done, its whole answer being such a row.
    #[test]
    fn a_codex_that_only_says_what_its_clock_says_is_done() {
        for (screen, cols, works) in [
            (
                &include_bytes!("fixtures/codex-0.175.0/clock-48.ansi")[..],
                48,
                true,
            ),
            (
                &include_bytes!("fixtures/codex-0.175.0/clock-200.ansi")[..],
                200,
                true,
            ),
            (
                &include_bytes!("fixtures/codex-0.175.0/clock-said-48.ansi")[..],
                48,
                false,
            ),
        ] {
            let mut parser = crate::term::Parser::new(16, cols, 0);
            parser.process(screen);
            assert!(parser.contents().contains("s • esc to interrupt)"));
            assert_eq!(codex_works(&parser), works, "{cols}");
        }
    }

    /// Codex 0.175 at work, as its screen was while it wrote nothing for
    /// seconds: thinking, running a command, and pausing in an answer. And
    /// the same panes after the turn and after an interruption.
    #[test]
    fn codex_at_work_is_read_off_its_screen() {
        let at = |text: &str, cols: u16| {
            let mut parser = crate::term::Parser::new(40, cols, 100);
            parser.process("before\r\n".repeat(100).as_bytes());
            parser.process(b"\x1b[H\x1b[2J");
            parser.process(drawn(text).as_bytes());
            let works = codex_works(&parser);
            // Also while the user has scrolled up, as in a Codex started
            // with `--no-alt-screen`.
            parser.set_scrollback(60);
            assert!(parser.rows(0, 6).all(|row| row == "before"));
            assert_eq!(codex_works(&parser), works, "scrolled up");
            works
        };
        for (name, screen, cols) in [
            (
                "pause-30",
                include_str!("fixtures/codex-0.175.0/pause-30.txt"),
                30,
            ),
            (
                "pause-48",
                include_str!("fixtures/codex-0.175.0/pause-48.txt"),
                48,
            ),
            (
                "pause-200",
                include_str!("fixtures/codex-0.175.0/pause-200.txt"),
                200,
            ),
            (
                "thinking-30",
                include_str!("fixtures/codex-0.175.0/thinking-30.txt"),
                30,
            ),
            (
                "thinking-48",
                include_str!("fixtures/codex-0.175.0/thinking-48.txt"),
                48,
            ),
            (
                "thinking-200",
                include_str!("fixtures/codex-0.175.0/thinking-200.txt"),
                200,
            ),
            (
                "command-48",
                include_str!("fixtures/codex-0.175.0/command-48.txt"),
                48,
            ),
            (
                "command-200",
                include_str!("fixtures/codex-0.175.0/command-200.txt"),
                200,
            ),
            // Messages wait for the turn.
            (
                "queue-24",
                include_str!("fixtures/codex-0.175.0/queue-24.txt"),
                24,
            ),
            (
                "queue-48",
                include_str!("fixtures/codex-0.175.0/queue-48.txt"),
                48,
            ),
            (
                "queue-200",
                include_str!("fixtures/codex-0.175.0/queue-200.txt"),
                200,
            ),
            // Something not sent stands in the input line.
            (
                "draft-30",
                include_str!("fixtures/codex-0.175.0/draft-30.txt"),
                30,
            ),
            (
                "draft-48",
                include_str!("fixtures/codex-0.175.0/draft-48.txt"),
                48,
            ),
            (
                "draft-200",
                include_str!("fixtures/codex-0.175.0/draft-200.txt"),
                200,
            ),
            (
                "bang-30",
                include_str!("fixtures/codex-0.175.0/bang-30.txt"),
                30,
            ),
        ] {
            assert!(at(screen, cols), "{name}");
        }
        let done = include_str!("fixtures/codex-0.175.0/done-200.txt");
        for (name, screen, cols) in [
            (
                "done-30",
                include_str!("fixtures/codex-0.175.0/done-30.txt"),
                30,
            ),
            ("done-200", done, 200),
            (
                "interrupted-30",
                include_str!("fixtures/codex-0.175.0/interrupted-30.txt"),
                30,
            ),
            (
                "interrupted-200",
                include_str!("fixtures/codex-0.175.0/interrupted-200.txt"),
                200,
            ),
            (
                "idle-draft-30",
                include_str!("fixtures/codex-0.175.0/idle-draft-30.txt"),
                30,
            ),
            (
                "idle-draft-200",
                include_str!("fixtures/codex-0.175.0/idle-draft-200.txt"),
                200,
            ),
        ] {
            assert!(!at(screen, cols), "{name}");
        }
        // The words in the conversation, and in what the user is writing.
        let said = done.replace("ACK part done", "press esc to interrupt (5s • or wait)");
        assert_ne!(said, done);
        assert!(!at(&said, 200));
        let asked = done.replace("Ask Codex to do anything", "what does esc to interrupt do?");
        assert_ne!(asked, done);
        assert!(!at(&asked, 200));
        assert!(!at("no input line, Working (5s • esc to interrupt)", 200));
        // The end of an answer of several lines, right above the input line.
        let quoted = done.replace(
            "• ACK part done",
            "• The log ends with:\n  Working (5s • esc to interrupt)",
        );
        assert_ne!(quoted, done);
        assert!(!at(&quoted, 200));
        // The session's title below it, which is the first prompt.
        let titled = done.replace("MARKER_TOOL_200", "what is esc to interrupt");
        assert_ne!(titled, done);
        assert!(!at(&titled, 200));
    }

    #[test]
    fn the_row_codex_counts_in_is_known_cut_off_too() {
        for row in [
            "Working (5s • esc to interrupt)",
            "• Working (1m 05s • esc to interrupt)",
            "◦ Reading the tests (1h 02m 05s • esc to interrupt) · 1 …",
            "Working (7s • esc to interrup…",
            "Working (7s • e…",
        ] {
            assert!(codex_clock(row), "{row}");
        }
        for row in [
            "  Worked for 8s • 2:29 PM",
            "Working (5s • done)",
            "Working (soon • esc to interrupt)",
            "Working (7s • and more…",
            "esc to interrupt",
        ] {
            assert!(!codex_clock(row), "{row}");
        }
    }

    /// Only a guess is overruled, and only Codex's: what its hooks said
    /// stands, and no other agent's screen is read.
    #[test]
    fn a_quiet_codex_that_says_it_works_is_working() {
        let works = || true;
        let never = || -> bool { panic!("not looked at") };
        let codex = Some("codex");
        for guess in [AgentState::Idle, AgentState::Failed] {
            assert_eq!(quiet_codex(guess, None, codex, works), AgentState::Working);
            assert_eq!(quiet_codex(guess, None, codex, || false), guess);
            assert_eq!(quiet_codex(guess, Some(guess), codex, never), guess);
            assert_eq!(quiet_codex(guess, None, Some("claude"), never), guess);
        }
        let blocked = AgentState::Blocked;
        assert_eq!(quiet_codex(blocked, None, codex, never), blocked);
    }

    #[test]
    fn codex_live_dialogs_override_output_and_stale_hooks() {
        let codex = argv(&["/opt/codex"]);
        for fixture in [
            include_str!("fixtures/codex-0.163.0/approval.txt"),
            include_str!("fixtures/codex-0.163.0/question.txt"),
            include_str!("fixtures/codex-0.163.0/notes.txt"),
            include_str!("fixtures/codex-0.163.0/mcp-approval.txt"),
            include_str!("fixtures/codex-0.174.0/trust.txt"),
            // Four-option variant reported from a real worker session.
            "Field 1/1\nAllow tool?\n1. Allow\n2. Allow for this session\n3. Always allow\n4. Cancel\nenter to submit | esc to cancel",
            "Question 1/1 (1 unanswered)\nWhich approach?\n  tab to add notes\n  enter to submit answer\n  esc to interrupt",
        ] {
            let mut parser = crate::term::Parser::new(40, 120, 0);
            parser.process(fixture.replace('\n', "\r\n").as_bytes());
            assert!(question_for(&codex, &parser).is_some());
            for reported in [None, Some(AgentState::Working), Some(AgentState::Idle)] {
                assert_eq!(
                    state(&codex, reported, Duration::ZERO, true, false),
                    Some(AgentState::Blocked)
                );
            }
            // The old dialog remains visible above the normal composer.
            parser.process(
                b"\r\nDone.\r\n\r\n\xe2\x80\xba Ask Codex to do anything\r\n? for shortcuts",
            );
            assert!(question_for(&codex, &parser).is_none());
            assert_eq!(
                state(&codex, None, ACTIVE, false, false),
                Some(AgentState::Idle)
            );
        }
        for text in [
            "Would you like to run the following command?\r\nDone.\r\n> ",
            "Which approach should we use?\r\n> ",
            "Working (5s • esc to interrupt)\r\n> Ask Codex to do anything\r\n? for shortcuts",
        ] {
            assert!(question_for(&codex, &screen(text)).is_none());
        }
    }

    #[test]
    fn recognises_agents_directly_and_behind_node() {
        assert_eq!(agent_name(&argv(&["claude"])).as_deref(), Some("claude"));
        assert_eq!(
            agent_name(&argv(&["/home/me/.local/bin/claude", "--resume"])).as_deref(),
            Some("claude")
        );
        assert_eq!(
            agent_name(&argv(&["node", "/usr/lib/node_modules/gemini.js"])).as_deref(),
            Some("gemini")
        );
        // pi, as mise runs it.
        assert_eq!(
            agent_name(&argv(&[
                "/home/me/.local/share/mise/installs/pi/0/pi/pi",
                "-c"
            ]))
            .as_deref(),
            Some("pi")
        );
        assert_eq!(agent_name(&argv(&["nvim", "claude.md"])), None);
        assert_eq!(agent_name(&argv(&["vim"])), None);
        assert_eq!(agent_name(&argv(&["pip", "install"])), None);
    }

    #[test]
    fn shells_have_no_state_even_when_reported() {
        assert_eq!(
            state(
                &argv(&["-zsh"]),
                Some(AgentState::Working),
                Duration::ZERO,
                false,
                false
            ),
            None
        );
        assert_eq!(
            state(&argv(&["/bin/bash"]), None, Duration::ZERO, false, false),
            None
        );
    }

    #[test]
    fn agents_run_as_shell_scripts_are_agents() {
        let script = argv(&["/bin/bash", "/home/me/bin/claude"]);
        assert_eq!(
            state(&script, None, Duration::ZERO, false, false),
            Some(AgentState::Working)
        );
    }

    #[test]
    fn reported_state_wins_for_any_program() {
        let reported = Some(AgentState::Blocked);
        assert_eq!(
            state(&argv(&["my-tool"]), reported, Duration::ZERO, false, false),
            reported
        );
    }

    #[test]
    fn guesses_from_output_and_questions() {
        let quiet = Duration::from_secs(5);
        let claude = argv(&["claude"]);
        assert_eq!(
            state(&claude, None, Duration::ZERO, false, false),
            Some(AgentState::Working)
        );
        assert_eq!(
            state(&claude, None, quiet, false, false),
            Some(AgentState::Idle)
        );

        assert_eq!(
            state(&claude, None, quiet, true, false),
            Some(AgentState::Blocked)
        );

        assert_eq!(state(&argv(&["htop"]), None, quiet, true, false), None);
    }

    #[test]
    fn a_quiet_agent_with_an_error_at_the_bottom_failed() {
        let claude = argv(&["claude"]);
        let quiet = QUIET_ERROR;
        let working = Some(AgentState::Working);
        // Its hook said working, then the turn died: no hook said more.
        assert_eq!(
            state(&claude, working, quiet, false, true),
            Some(AgentState::Failed)
        );
        // Still drawing: working, whatever the screen says.
        assert_eq!(
            state(&claude, working, Duration::ZERO, false, true),
            working
        );
        // Done or waiting as its hook says: an old error does not count.
        for said in [AgentState::Idle, AgentState::Blocked] {
            assert_eq!(state(&claude, Some(said), quiet, false, true), Some(said));
        }
        // Without hooks, like Codex.
        assert_eq!(
            state(&argv(&["codex"]), None, quiet, false, true),
            Some(AgentState::Failed)
        );
    }

    #[test]
    fn errors_are_read_from_the_bottom_of_the_screen() {
        let limit = screen("> fix it\r\n\r\n  ⎿  You've hit your session limit · resets 5pm\r\n");
        assert_eq!(failure(&limit), Some("limit reached"));
        let api = screen("  ⎿  API Error: 529 {\"type\":\"error\"}\r\n");
        assert_eq!(failure(&api), Some("API error"));
        assert_eq!(failure(&screen("all good\r\n> ")), None);
        // Far above the bottom it is history, not the end of the turn.
        let old = format!("API Error: 500\r\n{}", "line\r\n".repeat(9));
        assert_eq!(failure(&screen(&old)), None);
    }

    #[test]
    fn hook_errors_get_short_reasons() {
        assert_eq!(failure_reason("rate_limit"), "limit reached");
        assert_eq!(failure_reason("authentication_failed"), "login refused");
        assert_eq!(failure_reason("server_error"), "API error");
        assert_eq!(failure_reason(""), "API error");
    }
}
