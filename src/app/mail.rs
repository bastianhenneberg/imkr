use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::agent::{self, AgentState};
use crate::config::Notifications;
use crate::layout::PaneId;
use crate::pane::{Pane, Submitted, own_input_line};
use crate::protocol::{self, Reply, Request};

use super::conversation::{ASKED, Words, words};
use super::{
    App, Entered, KeeperTold, Waiting, codex_composer, input_standing, type_keys, unix_now,
};

/// How many messages the orchestration view remembers.
const MAIL_LOG: usize = 400;

/// How long an agent has to stay done, blocked or failed before its keeper
/// is told. A `Stop` that hands the agent its mail by hook
/// (`decision: block`) reports idle for a moment, and the agent goes on
/// working in the same turn: that is no stop.
const STOP_SETTLES: Duration = Duration::from_secs(10);

/// How long an agent has to work on end for a second stop in the same
/// state to be told, where it does not say which prompts it took.
/// A flicker between idle and working is shorter than that.
const WORK_COUNTS: Duration = Duration::from_secs(30);

/// The word a keeper is told for an agent's state: `done`,
/// `blocked`, `failed`, `waiting` while a job of its own still runs in
/// the background; `None` while it works.
pub(super) fn stop_word(state: AgentState) -> Option<&'static str> {
    match state {
        AgentState::Idle | AgentState::Done => Some("done"),
        AgentState::Blocked => Some("blocked"),
        AgentState::Failed => Some("failed"),
        AgentState::Background => Some("waiting"),
        AgentState::Working => None,
    }
}

/// Whether a keeper is told that its bee stopped with `word`, the
/// stop having lasted `STOP_SETTLES` (`settled`).
///
/// Once per stop, never again for a flicker: the same word again only
/// after new work — a prompt the agent took since (`prompts` above what it
/// was when told), or `WORK_COUNTS` of work on end for an agent that does
/// not say which prompts it takes. A different word is a different stop:
/// a bee that was blocked and is done now has news.
fn tells_keeper(told: &KeeperTold, word: &'static str, settled: bool, prompts: u64) -> bool {
    let new_work = prompts > told.prompts || told.worked >= WORK_COUNTS;
    settled && (told.word != Some(word) || new_work)
}

/// The message a keeper gets when its bee stops: who (session and
/// address to answer to), which stop, and what it said last or why. A
/// `done` the bee has already written to its keeper about this turn
/// (`wrote`) comes as one line without the screen, so as not to say twice
/// what the bee said itself; blocked and failed always come whole.
fn keeper_note(session: &str, from: &str, word: &str, said: Option<&str>, wrote: bool) -> String {
    let who = format!("[imkr] bee {session} ({from})");
    let said = said.filter(|s| !s.is_empty());
    match (word, said) {
        ("done", _) if wrote => format!("{who} is done; it wrote to you this turn"),
        ("blocked", Some(said)) => format!("{who} is blocked and asks: {said}"),
        ("failed", Some(said)) => format!("{who} failed: {said}"),
        ("waiting", Some(jobs)) => {
            format!("{who} is not done yet, it waits for its background jobs: {jobs}")
        }
        (word, Some(said)) => format!("{who} is {word}: {said}"),
        (word, None) => format!("{who} is {word}"),
    }
}

impl Waiting {
    /// Looks at the waiting bee's screen (`print`) at `now`: whether its
    /// keeper is to be told now that it waits, its screen unchanged for
    /// `after` seconds. Once per stretch; a screen that changes starts a
    /// new one. `after` 0: never.
    fn looks(&mut self, print: u64, now: Instant, after: u64) -> bool {
        if print != self.print {
            *self = Waiting {
                print,
                since: now,
                told: false,
            };
        }
        let due = after > 0 && now.duration_since(self.since) >= Duration::from_secs(after);
        let tell = due && !self.told;
        self.told |= tell;
        tell
    }
}

/// What a screen shows, hashed: to see whether it changed.
fn screen_print(screen: &crate::term::Parser) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    screen.contents().hash(&mut hasher);
    hasher.finish()
}

/// The message a keeper gets when its bee has waited `waited` for a
/// background job of its own with nothing changing on its screen: the job
/// may hang. Not for the board — the keeper may have to act.
fn long_wait_note(session: &str, from: &str, waited: Duration, jobs: Option<&str>) -> String {
    let secs = waited.as_secs();
    let waited = if secs < 120 {
        format!("{secs} s")
    } else {
        format!("{} min", secs / 60)
    };
    let jobs = jobs.map_or_else(String::new, |j| format!(": {j}"));
    format!(
        "[imkr] bee {session} ({from}) is waiting on its own run for {waited}, \
         nothing changed on its screen{jobs}"
    )
}

/// The sender of the one line about the bees on a keeper's board.
const DIGEST_FROM: &str = "imkr";

/// What a note `keeper_note` wrote says, when it belongs on the keeper's
/// board and not into its conversation: the bee's session and
/// `done`, `waiting` or `wrote` (done, and it wrote to the keeper this
/// turn itself). `None` for blocked, failed and every other message: those
/// the keeper has to act on.
///
/// Read from the text, not from a flag: the note comes from the bee's
/// imkr, which may be an older one and on another machine.
fn board_ping(text: &str) -> Option<(String, &'static str)> {
    let rest = text.trim_start().strip_prefix("[imkr] bee ")?;
    let (bee, rest) = rest.split_once(" (")?;
    let (_, said) = rest.split_once(") ")?;
    let word = if said.starts_with("is done; it wrote to you") {
        "wrote"
    } else if said.starts_with("is done") {
        "done"
    } else if said.starts_with("is not done yet") {
        "waiting"
    } else {
        return None;
    };
    // It goes into the keeper's conversation: a name, no words.
    protocol::valid_session_name(bee).then(|| (bee.to_owned(), word))
}

/// How often a keeper's folder is looked at for its mirror.
const MIRROR_LOOK: Duration = Duration::from_secs(60);

/// How often a keeper's folder is mirrored even when nothing changed: AI
/// Brain counts a keeper as active while it hears from it.
const MIRROR_ALIVE: Duration = Duration::from_secs(600);

/// The one line a keeper gets about the bees on its board: name
/// and state, never what the bee said last — that stands in the message
/// pane, and it is what flooded the conversation.
fn digest_line(pings: &[&protocol::Ping]) -> String {
    let bees: Vec<String> = pings
        .iter()
        .map(|ping| format!("{} {}", ping.bee, ping.word))
        .collect();
    format!(
        "[imkr] bees that stopped and have not written to you: {} (what they said: imkr mail)",
        bees.join(", ")
    )
}

/// What the keeper of the agent in `pane` is told of it, in a line, when it
/// stops in `state`.
fn report_of(pane: &Pane, state: AgentState) -> Option<String> {
    // Stopped with a background job still running, it goes on by itself
    // when the job ends: a stop of its own, not done. What runs is what it
    // said.
    if state == AgentState::Background
        && let Some(jobs) = crate::pane::background_jobs(&pane.screen())
    {
        return Some(jobs);
    }
    if state == AgentState::Failed {
        return Some(pane.failure_reason().to_owned());
    }
    match words(pane, state) {
        Some(Words::Closing(text)) => last_paragraph(&text),
        Some(Words::Asks(asks)) => crate::pane::in_a_line(&asks.line(ASKED)),
        None => crate::pane::last_said(&pane.screen()),
    }
}

/// The end of an agent's answer, in a line.
fn last_paragraph(text: &str) -> Option<String> {
    let last = text.rsplit("\n\n").find(|part| !part.trim().is_empty())?;
    crate::pane::in_a_line(last)
}

/// Sends `text` to the keeper at `to` as pane `from`, the way `imkr msg`
/// does: into its session here, over ssh to another machine, or into the
/// outbox when that is out of reach. In the background, by this
/// very binary, so that every way `msg` knows is this one too. A machine that
/// is no host here only gets it from the outbox (`may_go_unasked`).
fn send_to_keeper(to: &str, from: &str, text: &str) {
    let Ok(exe) = crate::protocol::own_exe() else {
        return;
    };
    let (to, from, text) = (to.to_owned(), from.to_owned(), text.to_owned());
    thread::spawn(move || {
        if let Ok((Some(machine), session, who)) = crate::cli::parse_address(&to)
            && crate::contacts::find(&machine).is_none()
            && !crate::machines::may_go_unasked(&machine)
        {
            let queued = crate::client::queue_outbox(&crate::client::OutboxMessage {
                machine: machine.clone(),
                session: Some(session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned())),
                who,
                text,
                from,
                at: crate::persist::now(),
                returned: None,
            });
            match queued {
                Ok(()) => eprintln!(
                    "telling the keeper {to}: {machine} is no host here, so it waits in `imkr \
                     outbox` until {machine} fetches it"
                ),
                Err(e) => eprintln!("telling the keeper {to}: {e:#}"),
            }
            return;
        }
        let child = std::process::Command::new(exe)
            .args(["msg", "--stdin", "--from", &from, &to])
            // Its own pane's session would take the note for its own.
            .env_remove("IMKR_PANE")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if let Ok(out) = child.wait_with_output()
            && !out.status.success()
        {
            eprintln!(
                "telling the keeper {to}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    });
}

/// Whether an agent that went quiet has had no turn to be done with:
/// nothing has reached it yet (`addressed`: no prompt it took, no input
/// it took, no Enter from the user), it has just started and taken no
/// prompt since (`fresh_start`), or what imkr typed in stands unsent in its
/// input line (`unsent`).
///
/// Quiet after output was all "done" asked for, and a starting agent
/// writes plenty: a bee whose briefing stood unsent in its input line was
/// told to its keeper as "done", and the keeper took it for finished.
fn no_turn(addressed: bool, fresh_start: bool, unsent: bool) -> bool {
    !addressed || fresh_start || unsent
}

/// Whether Enter has to go into a pane again, `ENTER_AGAIN` after it was
/// typed there.
///
/// `took`: the agent itself said it took the input line (`took_input`:
/// its `UserPromptSubmit` count went up, or, without hooks, it reported a
/// turn). That is the only proof that the Enter arrived. What is on the
/// screen is none: an agent redraws its input line whether it took the
/// Enter or not, and once it has taken it the text stands in its
/// transcript, which from outside looks the same.
///
/// `typed_since`: the user has touched this pane since. Then never — an
/// Enter would send whatever they are writing, the very mistake this is
/// here to stop. Their own Enter is theirs to press.
///
/// `shown`: the end of what was typed is still on the screen at all. Gone
/// from there, nothing can be stuck in an input line.
pub(super) fn enter_again(took: bool, typed_since: bool, shown: bool) -> bool {
    !took && !typed_since && shown
}

/// Whether a pane that once fetched its mail by hook (`takes_mail`) still
/// does, with `front` the command line of what runs in front.
/// Back at the shell, the agent is gone; a Codex that quits sends no
/// `SessionEnd` that would say so, and its messages would wait for a hook
/// that never comes.
fn fetches_mail(takes_mail: bool, front: &[String]) -> bool {
    takes_mail && !agent::is_shell(front)
}

/// Whether a message waits for the agent's own hook rather than being
/// typed into its input line.
///
/// `fetches`: the agent has fetched its mail through its own hook before,
/// so that way exists at all. `busy`: it is working, and the `Stop` at the
/// end of its turn is bound to come. `age`: a message younger than
/// `HOOK_WITHIN` waits for the hook even from an agent that looks parked,
/// because the `Stop` of a turn that has just ended is still on its way.
///
/// An agent that is really parked fires no hook at all: it is typed to, or
/// nobody would ever reach it. That typing is not taken on trust — it has
/// to be confirmed by the agent itself, and is said out loud if it is not.
///
/// A parked agent with **more than one** message pending is typed to as
/// well. Holding all of them back for the hook would keep their order
/// (otherwise the later ones can arrive in its `Stop` hook while the first
/// still stands unsent in its input line), but a parked agent fires no
/// hook, so only a person could ever free them: measured at one keeper,
/// five messages from its bees waited 31 minutes until the user wrote to
/// it. The order is kept elsewhere: the oldest is typed, the next waits for it to be taken (`unsent_typed`, the
/// `settling` gap), and `take_mail` hands nothing out while a typed one
/// stands unconfirmed — so the hook can no longer overtake it.
fn waits_for_hook(fetches: bool, busy: bool, age: u64) -> bool {
    fetches && (busy || age < HOOK_WITHIN)
}

/// Whether the user's half-written line holds a message back:
/// `drafting` is what the keys said (`Pane::drafting`), `standing` what
/// imkr sees in the input line (`None`: it cannot see one), `lately`
/// whether keys came in so lately that the screen may not show them yet.
///
/// The keys are a guess. Every key but Enter, Esc, Ctrl+C and Ctrl+U
/// counts as writing — an arrow, Shift+Tab, Ctrl+O as much as a letter —
/// because imkr cannot see most programs' input lines, and for those the
/// guess is all there is. Where it can see the line, the screen decides,
/// as it already did for `imkr send` (`send_hold`): an input line seen
/// empty, with no key in the last moment, holds no draft, whatever key
/// came before. Without this, one keeper was held "you are typing" for
/// half an hour (`DRAFT_HOLDS`) on such a guess.
///
/// Only the guess is overruled, never what stands there: text seen in the
/// line keeps holding, and so does a line imkr cannot see.
fn drafting_seen(standing: Option<&str>, drafting: bool, lately: bool) -> bool {
    drafting && (lately || standing.is_none_or(|text| !text.trim().is_empty()))
}

/// Why a message must not be typed into a pane whose foreground program
/// is `argv`: never into a shell. A message is for an agent; in a
/// shell it is a command line, and the Enter after it runs it. Seen after an
/// account switch that gave up: `imkr msg` said "delivered" and typed into
/// zsh, which only refused it because the text began with `[imkr`. It waits
/// instead, for an agent to come back or for the overdue notice.
fn shell_hold(argv: &[String]) -> Option<&'static str> {
    agent::is_shell(argv).then_some("no agent runs there, a shell is in front")
}

/// The session and pane to tell that a message has not arrived, from the
/// `from` a message carries: the machine (`None`: this one), the
/// session, and the pane there.
///
/// `None` where there is nobody to tell. Not every sender is a pane: a
/// person typing `imkr msg` in a plain terminal is "the user at <machine>",
/// and `review` and `notes` put messages in the mailbox as well. Those must
/// not be guessed into an address — a notice sent to a pane that does not
/// exist is worse than none, because it looks like one that went out.
pub(crate) fn sender_place(from: &str) -> Option<(Option<String>, String, PaneId)> {
    let (machine, session, who) = crate::cli::parse_address(from).ok()?;
    let pane = who.parse::<PaneId>().ok()?;
    Some((
        machine,
        session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned()),
        pane,
    ))
}

/// Whether one of the prompts an agent took carries what imkr typed, and
/// so really went off.
///
/// `submitted` are the prompts it said it took (`Pane::submitted`), `since`
/// the count when the message was typed in: only prompts after it can be
/// about it.
///
/// Counting alone is not enough. If imkr types a message in and the agent
/// is restarted seconds later (an account switch), Claude Code comes back
/// with its resume prompt — `isMeta` "Continue from where you left off."
/// and a synthetic 0-token answer — which raises the count while carrying
/// none of the message. The count would say "taken" while the agent never
/// saw a word of it, and nobody would be told.
///
/// The restart is what loses the text; the count is what would hide it.
/// Any prompt that is not ours does that, whoever wrote it — so the proof
/// cannot be that a prompt happened.
fn prompt_taking<'a>(submitted: &'a [Submitted], since: u64, typed: &str) -> Option<&'a Submitted> {
    submitted
        .iter()
        .find(|prompt| prompt.count > since && crate::pane::shows_text(&prompt.text, typed))
}

/// Why a message cannot be typed into a pane right now, if it cannot.
///
/// `restarting`: its agent was ended to start again in another account and
/// is not back yet — `switching` while it is being ended, `resumed` from
/// the moment the restart command is typed until the agent answers.
/// **Both halves**, because `finish_switches` takes the pane out
/// of `switching` and only then types the command: the second half is the
/// one where the bare shell really is in front, and guarding only the
/// first leaves it open.
///
/// It outranks everything, because a pane in that state has no agent at
/// all. What lands in the shell is eaten by it — and for a note without
/// imkr's header (`review`, `notes`) the first word is run as a command;
/// a message from `imkr msg` begins with `[imkr message from …]`, which
/// the shell refuses (measured: `zsh: bad pattern: [imkr`), so there the
/// loss is the whole of it. The message waits in the mailbox and the new
/// agent's hook fetches it; past `MAIL_OVERDUE` it is said out loud, so
/// the wait is named rather than silent.
///
/// `drafting`: the user began a line there and has not sent it.
/// Typing a message into it would land in the middle of what they write,
/// and the Enter after the message would send the lot — the whole reason
/// this exists. It beats every agent state: an idle agent is exactly the
/// one whose input line somebody is using.
///
/// `unsent`: imkr typed a message into this pane and the agent has not
/// taken it yet (`unsent_typed`). Typing the next one in would append it to
/// the first, and the Enter would send both as one prompt with the older
/// message's header in front — the receiving agent then reads the same
/// message again and the new one is buried. Waiting is always the better half of that trade.
///
/// Then the agent: never into a question, which is the user's to answer,
/// and into work only for agents that queue what is typed meanwhile, so a
/// long task does not hold a message back.
pub(super) fn mail_hold(
    restarting: bool,
    drafting: bool,
    unsent: bool,
    state: Option<AgentState>,
    queues: bool,
) -> Option<&'static str> {
    if restarting {
        return Some("its agent is restarting in another account");
    }
    if drafting {
        return Some("you are typing");
    }
    if unsent {
        return Some("what was typed in before is still in its input line");
    }
    match state {
        None
        | Some(AgentState::Idle | AgentState::Done | AgentState::Failed | AgentState::Background) => {
            None
        }
        Some(AgentState::Working) if queues => None,
        Some(AgentState::Working) => Some("working"),
        Some(AgentState::Blocked) => Some("asking something"),
    }
}

/// Why a message waits for an agent that is at rest with a menu open.
const MENU_OPEN: &str = "a menu or dialog is open there";

/// Why a message waits for an agent that shows nothing to type into.
const NO_INPUT_LINE: &str = "its input line is not in sight";

/// Why nothing may be typed into `pane` by what it shows, whatever the state of
/// its agent. A message typed into the open `/model` of Claude Code was lost,
/// and the Enter after it changed the model of every new session (#2115). What
/// shows neither a dialog nor an input line may be anything, a question in too
/// low a pane too, and there is no telling what an Enter does in it: as with
/// `imkr send` (`send_hold`), nothing goes in then.
///
/// Only for Claude Code and Codex, which fetch their mail by a hook as well. Of
/// another agent imkr does not know the input line, and its mail would wait for
/// good. One by another name is known by its hooks.
fn takes_no_text(pane: &Pane) -> Option<&'static str> {
    let program = pane.program();
    let program = program.as_deref();
    if !(matches!(program, Some("claude" | "codex")) || pane.takes_mail) {
        return None;
    }
    let screen = pane.screen();
    if agent::in_dialog(program, &screen) {
        return Some(MENU_OPEN);
    }
    let has_a_line = (program != Some("codex") && own_input_line(&screen).is_some())
        || (program != Some("claude") && codex_composer(&screen).is_some());
    (!has_a_line).then_some(NO_INPUT_LINE)
}

/// How long a message for an agent that fetches its own mail waits before
/// it is typed in after all, in seconds.
///
/// The hooks come at the end of every turn (`Stop`) and with every prompt
/// the user sends (`UserPromptSubmit`). While the agent works, the end of
/// its turn is bound to come, so the message waits however long that takes
/// and is never typed. Only an agent sitting idle with nobody talking to
/// it fires no hook at all, and that one has to be typed to or it would
/// never hear of the message: this is the grace it gets, long enough for
/// the `Stop` of a turn that has just ended to come through.
const HOOK_WITHIN: u64 = 10;

/// How long after Enter was typed into an agent it has to have started
/// working, before Enter goes again: a program that was still
/// starting swallows it after a paste, and then the text stands in its
/// input line while the agent sits idle with work it never began.
pub(super) const ENTER_AGAIN: Duration = Duration::from_secs(2);

/// How often Enter is sent again before giving up and saying so, where
/// imkr cannot tell an input line from a transcript. Once: after a
/// successful one an agent may well still show what was typed (in its
/// transcript now, not its input line), and telling those two apart from
/// outside is guesswork. More would only be empty lines nobody asked for.
const ENTER_TRIES: u8 = 1;

/// How often Enter is sent again where that is no guesswork
/// (`enter_tries`): Enter at 2, 6, 14 and 30 s after the first one
/// (`enter_wait`).
///
/// One was not enough. Bug #1814: two bees, started right after an
/// `imkr upgrade` with the machine under load, drew their input line and
/// said idle 8 s after Claude Code started, took the briefing's text into
/// it, and lost the Enter after it and the one retry 2 s later. The
/// briefing stood unsent until the keeper pressed Enter 19 s after it was
/// typed, and that one went off.
pub(super) const ENTER_TRIES_SEEN: u8 = 4;

/// How often Enter may go into a pane again: `ENTER_TRIES_SEEN` where
/// both the line and its sending are seen for sure — what was typed
/// stands in the framed input line the agent draws (`boxed`, so not in
/// its transcript), and the agent says itself when it takes a prompt
/// (`speaks`: its hooks report its turns) — else `ENTER_TRIES`.
pub(super) fn enter_tries(boxed: bool, speaks: bool) -> u8 {
    if boxed && speaks {
        ENTER_TRIES_SEEN
    } else {
        ENTER_TRIES
    }
}

/// How long after the Enter before it the next one goes, `tries` Enters
/// having gone again already: `ENTER_AGAIN`, doubled each time. An agent
/// still busy starting gets longer and longer, and a stuck line is not
/// hammered.
pub(super) fn enter_wait(tries: u8) -> Duration {
    ENTER_AGAIN * 2u32.pow(u32::from(tries))
}

/// Whether the agent in `pane` says itself which prompts it takes, so that
/// a message it has not named has not arrived: it has done so, or fetched
/// mail by its hook, or its hooks at least run (`hooks_answer`).
pub(super) fn says_what_it_takes(pane: &Pane) -> bool {
    pane.takes_mail
        || pane.says_prompts()
        || hooks_answer(pane.reported.is_some(), pane.program().as_deref())
}

/// Whether the hooks of `agent` will name the prompts it takes, none
/// having come yet: it has `reported` a state through them. A fresh agent
/// reports its start (`SessionStart`) before its first prompt, and that
/// one is often a long briefing, which Claude Code shows as "[Pasted text
/// #1 +N lines]": taken for sent because it was not on the screen, one
/// whose Enter was lost was never spoken of again (#2055).
fn hooks_answer(reported: bool, agent: Option<&str>) -> bool {
    reported && agent.is_some_and(agent::hook_takes_mail)
}

/// How long an agent may take to report for the first time: one that is
/// starting does so once it is up.
const FIRST_REPORT: Duration = Duration::from_secs(60);

/// Whether a message typed into `agent` is still open although it is not
/// on the screen and its hooks have said nothing. It was typed `ago`;
/// `stands`: something imkr cannot read stands in the input line, such as
/// "[Pasted text #1 +9 lines]". An agent that was still starting loses the
/// Enter, or all of it, and says so of itself only later.
fn may_yet_report(agent: Option<&str>, ago: Duration, stands: bool) -> bool {
    agent.is_some_and(agent::hook_takes_mail) && (ago < FIRST_REPORT || stands)
}

/// `MAIL_OVERDUE`, which a test world may shorten in a debug build
/// (`IMKR_TEST_MAIL_OVERDUE`, seconds).
fn mail_overdue() -> Duration {
    let shortened = std::env::var("IMKR_TEST_MAIL_OVERDUE")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|secs| secs.parse().ok());
    shortened.map_or(MAIL_OVERDUE, Duration::from_secs)
}

fn typed_still_shown(pane: &Pane, text: &str) -> bool {
    if pane.program().as_deref() == Some("codex") {
        let screen = pane.screen();
        return codex_composer(&screen).is_none_or(|input| !input.is_empty());
    }
    pane.shows_tail(text, ENTER_LINES)
}

/// How many lines at the bottom of the screen count as the input line when
/// looking for what was typed in (`Pane::shows_tail`).
pub(super) const ENTER_LINES: usize = 8;

/// How long a pane has to have been quiet before a message is typed into an
/// agent that fetches its own mail. Reported idle is not enough: an
/// agent between two turns reports idle for a moment while it is in the
/// middle of its work, and typing into it then lands in an input line it
/// has not emptied yet. A parked agent is quiet, a working one never is.
const QUIET_BEFORE_TYPING: Duration = Duration::from_secs(5);

/// How long a message may wait for its agent before imkr says so, in
/// seconds.
///
/// Not a new deadline for typing it in after all — typing is what lost a
/// message in the first place — but the point at which the sender is told
/// instead of being left with a receipt that promised delivery.
///
/// Ten minutes, and the number is the whole point, so here is the
/// arithmetic. A notice that fires while a message is still on its way
/// teaches whoever reads it to ignore the next one, and then it is worth
/// nothing. So it has to sit above a *healthy* wait. Measured on messages
/// that arrived perfectly well, fetched by the
/// agent's own `Stop` hook at the end of a long turn: 6m33s (393s) and
/// 6m05s (365s). Both are above five minutes — the figure first proposed,
/// from reading "6m33s" as if it were under 300s — so five minutes would
/// have cried wolf over the normal case. Ten minutes clears both measured
/// waits with room for a longer turn, and is still far short of the half
/// hour a bee once sat idle on a decision that had been given.
///
/// Whoever lowers this: find a healthy turn longer than the number you
/// pick, or the notice stops meaning anything.
pub(super) const MAIL_OVERDUE: Duration = Duration::from_secs(600);

/// Why a message waits for a pane whose program has not read what was
/// typed into it before.
const NOT_READING: &str = "the pane does not read its input";

impl App {
    /// Types `text` into pane `pane`, then Enter if `enter`, as a paste if
    /// it has several lines or goes to Codex, if the program takes pastes
    /// (`type_keys`).
    pub(super) fn type_into(
        &mut self,
        pane: PaneId,
        text: &str,
        enter: bool,
    ) -> Result<(), String> {
        let agent = self.agent_now(pane).is_some();
        let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
        type_keys(p, text, enter)?;
        if enter && agent {
            // Nobody's message: there is no delivery to confirm.
            self.watch_enter(pane, text, 0, "");
        }
        Ok(())
    }

    /// Watches whether the Enter just typed into `pane` was taken: a
    /// program that is still starting swallows the Enter after a paste, and
    /// then the text stands in its input line while the agent sits idle
    /// with work it never began (seen with `imkr spawn`).
    ///
    /// Only for text typed into an agent, which the caller asks before it
    /// types: a shell always takes its Enter, and for it an "it is not
    /// working" would mean nothing. Asked after, a shell that ran the
    /// command line typed in may have started an agent already, and its
    /// command line, still on the screen above, stood for a message that
    /// agent never took: a switch of account refused, mail waited.
    pub(super) fn watch_enter(&mut self, pane: PaneId, text: &str, seq: u64, from: &str) {
        let prompts = self.panes.get(&pane).map_or(0, |p| p.prompts);
        self.entered.retain(|e| e.pane != pane);
        self.entered.push(Entered {
            pane,
            at: Instant::now(),
            since: Instant::now(),
            typed_at: unix_now(),
            seq,
            from: from.to_owned(),
            told: false,
            text: text.to_owned(),
            tries: 0,
            prompts,
            began: false,
            speaks: false,
        });
    }

    /// Sends Enter again where the program did not take it (`watch_enter`,
    /// `enter_again`). Never into a pane the user has touched since: there
    /// an Enter would send what they are writing, which is the very thing
    /// this change is about.
    pub(super) fn check_entered(&mut self) {
        // What is true of each pane first: the closure below cannot ask
        // while it holds `entered`. Panes that are gone are left out.
        let now: Vec<(PaneId, bool, bool, bool, bool, bool, u8)> = self
            .entered
            .iter()
            .filter_map(|e| {
                let pane = self.panes.get(&e.pane)?;
                let program = pane.program();
                let by_hand = pane.last_typed().is_some_and(|typed| typed > e.at);
                let stands = pane
                    .input_line()
                    .is_some_and(|line| !line.trim().is_empty());
                Some((
                    e.pane,
                    matches!(
                        pane.reported,
                        Some(AgentState::Working | AgentState::Blocked)
                    ),
                    // Codex has no submit hook. Never retry Enter from a
                    // historical screen match or an unfamiliar dialog.
                    program.as_deref() == Some("codex") || by_hand,
                    typed_still_shown(pane, &e.text),
                    self.took_input(pane, e),
                    e.speaks
                        || says_what_it_takes(pane)
                        || (e.seq != 0
                            && may_yet_report(
                                program.as_deref(),
                                e.since.elapsed(),
                                stands && !by_hand,
                            )),
                    enter_tries(
                        crate::pane::input_box(pane.screen().screen()).is_some(),
                        // It says of itself when it starts a turn: a fresh
                        // agent has handed over no prompt yet, but one that
                        // reported its start (`SessionStart`) reports its
                        // first turn too (`began`).
                        pane.takes_mail || pane.says_prompts() || pane.reported.is_some(),
                    ),
                ))
            })
            .collect();
        let mut again = Vec::new();
        let mut confirmed = Vec::new();
        let mut late = Vec::new();
        let mut reached = Vec::new();
        self.entered.retain_mut(|e| {
            let Some(&(_, working, typed_since, shown, took, will_say, tries)) =
                now.iter().find(|(pane, ..)| *pane == e.pane)
            else {
                return false;
            };
            // Looked at every tick, not only after the wait: a turn can be
            // over again before anybody looks.
            e.began |= working;
            // The agent has it: nothing more to watch here.
            if took {
                if e.seq != 0 {
                    confirmed.push((e.pane, e.seq, e.prompts, e.text.clone()));
                }
                reached.push(e.pane);
                return false;
            }
            // Gone from the screen: nothing is standing in an input line,
            // so nothing is stuck and nothing is in the way of the next
            // message either. For an agent that hands over what it takes
            // that says nothing at all, though. Claude Code shows a long
            // message as "[Pasted text #1 +N lines]", so the very messages
            // that carry decisions are never on the screen to read back —
            // while its hook does hand over the whole text (measured
            // against 2.1.238: a 4094-character prompt, placeholder
            // nowhere in it). The screen cannot settle this; the agent
            // can. Keep watching those until it says it took it, or until
            // it is overdue. One whose hooks have not said anything yet may
            // still be starting (`may_yet_report`).
            if !shown && !will_say {
                reached.push(e.pane);
                return false;
            }
            // Said once, and only about a real message.
            if !e.told && e.since.elapsed() >= mail_overdue() {
                e.told = true;
                if e.seq != 0 {
                    late.push((e.pane, e.seq, e.from.clone(), e.text.clone()));
                }
            }
            // Nothing left to wait for: it was said, and there is nothing
            // standing in an input line that the next message must avoid.
            if e.told && !shown {
                return false;
            }
            if e.at.elapsed() < enter_wait(e.tries) {
                return true;
            }
            // Kept even once the tries are used up: as long as it stands in
            // the input line, the next message must not be typed on top of
            // it (`unsent_typed`).
            if e.tries >= tries || !enter_again(took, typed_since, shown) {
                return true;
            }
            e.tries += 1;
            e.at = Instant::now();
            again.push(e.pane);
            true
        });
        for pane in again {
            if let Some(p) = self.panes.get_mut(&pane) {
                let _ = p.write(b"\r");
            }
            // Said as exactly what is known: the agent reported no turn.
            // Whether it took the Enter after all is not something imkr can
            // read off a screen, and an agent without hooks reports nothing
            // either way.
            self.flash = Some(format!(
                "⏎ pane {pane} reported no turn after what was typed in: Enter sent again"
            ));
        }
        for pane in reached {
            if let Some(p) = self.panes.get(&pane) {
                p.note_addressed();
            }
        }
        for (pane, seq, since, text) in confirmed {
            // By the prompt that carried it: its turn may be over already.
            let turns = self.panes.get(&pane).and_then(|pane| {
                prompt_taking(&pane.submitted, since, &text).map(|prompt| prompt.turns)
            });
            self.note_arrived(pane, protocol::MailWhat::Confirmed, seq, turns);
        }
        for (pane, seq, from, text) in late {
            self.say_overdue(
                pane,
                seq,
                "it was typed in but its agent never took it",
                &from,
                &text,
            );
        }
    }

    /// Says that a message for pane `pane` has not arrived: a note against
    /// it in the log (so `imkr mail` and `Ctrl+B O` show it), a flash, and
    /// the same notification blocked and done already use — never a message
    /// of its own, which would queue behind the very message it is about.
    pub(super) fn say_overdue(
        &mut self,
        pane: PaneId,
        seq: u64,
        why: &str,
        from: &str,
        text: &str,
    ) {
        // The mail log survives an update; mail_told does not. A
        // message the log already calls overdue was told about before the
        // update: the note, the flash, the push and the sender's notice
        // would all go out a second time after every `imkr update`.
        if !crate::desktop::delivery_warning_is_new(&self.mail_log, pane, seq) {
            return;
        }
        self.note_became(pane, protocol::MailWhat::Overdue, Some(why), seq);
        let who = self
            .pane_who(pane)
            .unwrap_or_else(|| format!("pane {pane}"));
        let what = format!("a message for {who} has not arrived: {why}");
        self.flash = Some(format!("✉ {what}"));
        // As `blocked`, on purpose: that is the kind a push config already
        // has switched on for "a human is needed here", and a decision that
        // never arrived needs one exactly that way. A kind of its own would
        // reach nobody until everyone edited their config — silence is the
        // very thing this notice exists to end.
        self.notify_with_desktop(pane, "blocked", &what, false);
        if self.config.notifications == Notifications::System {
            let identity = format!("overdue:{seq}:{}", self.mail_seq);
            self.notify_desktop_identified(pane, "delivery", why, &identity);
        }
        // The sender gets the message's own text back, not this notice: on
        // their side the notice is about what they sent.
        self.tell_sender(pane, from, text, why);
    }

    /// Tells the session a message came from that it has not arrived, and
    /// tells the sender too, on whatever machine it is: talking over
    /// machines is the normal case here, not the exception. Three keepers on
    /// three machines may talk to each other all day, and a notice that only
    /// lands locally reaches nobody in exactly the situation it is for.
    ///
    /// It is a `Request`, never a message: a message would queue behind the
    /// one it is about. In a thread, because the far end is ssh — and
    /// whatever happens there, the local note already stands, which is what
    /// `imkr mail <address>` and `--confirm` read.
    ///
    /// Errors are swallowed on purpose, and that covers the version skew as
    /// well: an older server cannot parse a `Request` variant it does not
    /// know, and an older imkr over ssh has no `overdue` command. Both just
    /// fail, and the notice is then only where it always is — in the log of
    /// the session that did not get the message. A notice must never be the
    /// thing that breaks.
    ///
    /// Returns the thread, for a server about to end; `None` when there is
    /// nobody to tell.
    pub(super) fn tell_sender(
        &self,
        pane: PaneId,
        from: &str,
        text: &str,
        why: &str,
    ) -> Option<thread::JoinHandle<()>> {
        // Nobody to tell: a person in a plain terminal, or `review`/`notes`.
        let (machine, session, sender) = sender_place(from)?;
        let to = format!(
            "{}:{}/{pane}",
            protocol::machine_name(),
            protocol::session_name()
        );
        let (text, why) = (text.to_owned(), why.to_owned());
        Some(thread::spawn(move || match machine {
            None => {
                let Ok(socket) = protocol::session_socket(&session) else {
                    return;
                };
                let _ = crate::client::request_at(
                    &socket,
                    Request::Overdue {
                        pane: sender,
                        to,
                        text,
                        why,
                    },
                );
            }
            Some(machine) if !crate::machines::may_go_unasked(&machine) => {
                eprintln!("{machine} is no host here, so it is not told what has not arrived");
            }
            Some(machine) => {
                let pane = sender.to_string();
                let args = ["-s", &session, "overdue", &pane, "--to", &to, "--why", &why];
                let _ = crate::client::remote_output(&machine, &args, &text);
            }
        }))
    }

    /// The pane a message `to` means: its number, or the one pane with that
    /// name or program.
    pub(super) fn addressee(&self, to: &str) -> Result<PaneId, String> {
        if let Ok(id) = to.parse::<PaneId>() {
            return self
                .panes
                .contains_key(&id)
                .then_some(id)
                .ok_or(format!("no pane {id}"));
        }
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        let wanted = to.to_lowercase();
        let mut found: Vec<PaneId> = self
            .panes
            .iter()
            .filter(|(id, _)| !popups.contains(id))
            .filter(|(_, pane)| {
                pane.name.as_deref().map(str::to_lowercase).as_deref() == Some(wanted.as_str())
                    || pane.program().map(|p| p.to_lowercase()).as_deref() == Some(wanted.as_str())
            })
            .map(|(&id, _)| id)
            .collect();
        found.sort_unstable();
        match found.as_slice() {
            [id] => Ok(*id),
            [] => Err(format!("no pane named {to}, see `imkr agents`")),
            many => Err(format!(
                "{} panes are {to} ({}), name one with its number",
                many.len(),
                many.iter()
                    .map(std::string::ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Puts a message for pane `pane` into the mailbox and notes it:
    /// `from` is the sender's address (or what put it there, `review`,
    /// `notes`), `log` what the log shows, `text` what the agent gets:
    /// typed into its terminal or handed to its hook, so nothing in it may
    /// steer one.
    pub(super) fn post_mail(&mut self, pane: PaneId, from: &str, log: &str, text: &str) {
        let seq = self.note_mail(pane, from, false, log);
        self.mailbox.push(protocol::Mail {
            seq,
            pane,
            from: from.to_owned(),
            text: crate::plain::lines(text),
            at: crate::persist::now(),
        });
    }

    /// Notes a message pane `pane` sent to or got from `peer`, for the
    /// orchestration view and the message pane; the newest `MAIL_LOG` stay.
    /// Returns its number, which says what became of it later.
    pub(super) fn note_mail(&mut self, pane: PaneId, peer: &str, sent: bool, text: &str) -> u64 {
        self.note_what(pane, peer, sent, text, protocol::MailWhat::Message, None)
    }

    /// Notes what became of a message for pane `pane` (held, typed in,
    /// fetched by its hook), for the message pane (`imkr mail`).
    pub(super) fn note_became(
        &mut self,
        pane: PaneId,
        what: protocol::MailWhat,
        why: Option<&str>,
        seq: u64,
    ) {
        self.note_what(pane, "", false, "", what, why);
        // Its own number counts on, so `imkr mail --follow` shows it; the
        // message it is about is named beside it.
        if let Some(note) = self.mail_log.last_mut() {
            note.about = Some(seq);
        }
    }

    /// Notes that message `seq` reached the agent in `pane` (`what`: taken
    /// or confirmed), which had ended `turns` turns by then.
    fn note_arrived(
        &mut self,
        pane: PaneId,
        what: protocol::MailWhat,
        seq: u64,
        turns: Option<u64>,
    ) {
        self.note_became(pane, what, None, seq);
        if let Some(note) = self.mail_log.last_mut() {
            note.turns = turns;
        }
    }

    /// The mail a hook fetched in another session before the window with
    /// pane `id` moved here: it had that session's numbers, which are other
    /// messages' here, and maybe another pane's.
    pub(super) fn number_moved_mail(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let turns = Some(pane.turns);
        let mut moved = std::mem::take(&mut pane.handed);
        for mail in &mut moved {
            mail.pane = id;
            mail.seq = self.note_mail(id, &mail.from, false, &mail.text);
            self.note_arrived(id, protocol::MailWhat::Taken, mail.seq, turns);
        }
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.handed = moved;
        }
    }

    pub(super) fn note_what(
        &mut self,
        pane: PaneId,
        peer: &str,
        sent: bool,
        text: &str,
        what: protocol::MailWhat,
        why: Option<&str>,
    ) -> u64 {
        // The log is printed: by `imkr mail`, beside a keeper.
        let text = crate::plain::line(text).chars().take(200).collect();
        self.mail_seq += 1;
        self.mail_log.push(protocol::MailNote {
            at: crate::persist::now(),
            seq: self.mail_seq,
            pane,
            peer: crate::plain::line(peer),
            sent,
            text,
            what,
            about: None,
            why: why.map(crate::plain::line),
            turns: None,
        });
        let over = self.mail_log.len().saturating_sub(MAIL_LOG);
        self.mail_log.drain(..over);
        self.mail_seq
    }

    /// Why a message for pane `id` waits: it cannot be typed in
    /// (`mail_hold`), or its agent's own hook comes for it.
    pub(super) fn mail_why(&self, id: PaneId) -> Option<&'static str> {
        self.mail_waits_for(id)
            .or_else(|| self.fetches_mail(id).then_some("its own hook fetches it"))
    }

    /// Whether pane `id` holds its messages for its own hook (`take_mail`).
    /// Not with the shell back in front: the agent that fetched them is
    /// gone, and Codex sends no `SessionEnd` to say so.
    fn fetches_mail(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .is_some_and(|p| fetches_mail(p.takes_mail, &p.foreground_argv()))
    }

    /// Whether something imkr typed into pane `id` is still standing in its
    /// input line, unsent. Until it is gone, nothing else goes in.
    pub(super) fn unsent_typed(&self, id: PaneId) -> bool {
        let Some(pane) = self.panes.get(&id) else {
            return false;
        };
        // The composer itself protects Codex drafts and collapsed pastes,
        // whoever typed them.
        if pane.program().as_deref() == Some("codex") {
            return codex_composer(&pane.screen()).is_none_or(|input| !input.is_empty());
        }
        self.typed_unconfirmed(id)
    }

    /// Whether a message imkr typed into pane `id` still stands there and
    /// the agent has not taken it (`entered`). Unlike `unsent_typed` not
    /// the Codex composer: a draft of the user's there keeps imkr from
    /// typing, but not the hook from fetching (`take_mail`).
    fn typed_unconfirmed(&self, id: PaneId) -> bool {
        let Some(pane) = self.panes.get(&id) else {
            return false;
        };
        self.entered
            .iter()
            .filter(|e| e.pane == id)
            .any(|e| !self.took_input(pane, e) && typed_still_shown(pane, &e.text))
    }

    /// Whether the agent in pane `id`, quiet now, has had no turn to report
    /// as done (`no_turn`).
    pub(super) fn no_turn_yet(&self, id: PaneId) -> bool {
        let Some(pane) = self.panes.get(&id) else {
            return false;
        };
        no_turn(
            pane.addressed(),
            pane.fresh_start,
            self.typed_unconfirmed(id),
        )
    }

    /// Whether the agent in `pane` has taken what was typed in for
    /// `entered`. Its own `UserPromptSubmit` is the proof, where it sends
    /// one; an agent without hooks can only be taken at its word that it
    /// started working.
    pub(super) fn took_input(&self, pane: &Pane, entered: &Entered) -> bool {
        // Where the agent hands over what it took, that decides: the count
        // alone said "taken" for a continuation the agent wrote itself.
        // Codex does that through its hooks too.
        if pane.says_prompts() || entered.speaks {
            return prompt_taking(&pane.submitted, entered.prompts, &entered.text).is_some();
        }
        if pane.takes_mail {
            return pane.prompts > entered.prompts;
        }
        entered.began
    }

    /// Why a message for pane `id` cannot be typed in right now, if it
    /// cannot, see `mail_hold`.
    pub(super) fn mail_waits_for(&self, id: PaneId) -> Option<&'static str> {
        let pane = self.panes.get(&id)?;
        let program = pane.program();
        // An agent whose hook fetches its mail gets it at the end of its
        // turn: working is no reason to hold it.
        let queues = program.as_deref().is_some_and(agent::queues_input) || self.fetches_mail(id);
        // Codex may run without hooks: a redraw can start a turn between
        // ticks. Do not type into it based on the previous tick's cached Idle.
        // And a question may have come up since in any of them.
        let now = pane.agent_state();
        let state = if program.as_deref() == Some("codex") || now == Some(AgentState::Blocked) {
            now
        } else {
            self.agent_now(id)
        };
        if let Some(why) = shell_hold(&pane.foreground_argv()) {
            return Some(why);
        }
        if self.coming_back.contains_key(&id) {
            return Some(super::mail_kept::STARTING_AGAIN);
        }
        // What was typed before has not been read: a message would only
        // wait behind it, or be refused (#1933).
        if pane.input_waiting() > 0 {
            return Some(NOT_READING);
        }
        let standing = input_standing(pane.input_line(), program.as_deref(), &pane.screen());
        // A Codex without a composer in sight has nothing unsent for all we
        // know: `takes_no_text` says why it waits.
        let unsent =
            self.unsent_typed(id) && !(program.as_deref() == Some("codex") && standing.is_none());
        mail_hold(
            self.switching.contains_key(&id) || self.resumed.contains_key(&id),
            drafting_seen(standing.as_deref(), pane.drafting(), pane.typed_lately()),
            unsent,
            state,
            queues,
        )
        .or_else(|| takes_no_text(pane))
    }

    /// The agent state to go by when handing messages over. Right after a
    /// restart or update no tick has looked at the agents yet: ask the pane
    /// rather than take "not looked at" for "no agent", which typed into a
    /// question waiting there.
    pub(super) fn agent_now(&self, id: PaneId) -> Option<AgentState> {
        self.shown_state(id)
            .or_else(|| self.panes.get(&id).and_then(crate::pane::Pane::agent_state))
    }

    /// Hands the messages waiting for pane `pane` to its agent's own hook
    /// (`Request::TakeMail`): it puts them in front of the agent
    /// itself, so nothing is typed into its input line. They are gone from
    /// the mailbox after, which is what makes it exactly once, and the pane
    /// counts as one that fetches its mail from now on.
    pub(super) fn take_mail(&mut self, pane: PaneId, digest: bool) -> Reply {
        if !self.panes.contains_key(&pane) {
            return Err(format!("no pane {pane}"));
        }
        // A message imkr typed in stands unsent: what the hook takes now
        // would reach the agent before it. They wait their
        // turn; the agent's `UserPromptSubmit` for the typed one confirms
        // it, and the same hook call fetches them right behind it.
        if self.typed_unconfirmed(pane) {
            return Ok(serde_json::json!({ "pane": pane, "messages": [] }));
        }
        let mut taken = Vec::new();
        let mut rest = Vec::new();
        for mail in std::mem::take(&mut self.mailbox) {
            if mail.pane == pane {
                taken.push(mail);
            } else {
                rest.push(mail);
            }
        }
        self.mailbox = rest;
        // Its hook runs, so it does.
        self.coming_back.remove(&pane);
        if let Some(p) = self.panes.get_mut(&pane) {
            p.takes_mail = true;
            // The mailbox is no longer the only copy — this is, until the
            // agent shows it survived the hand-over.
            p.handed.extend(taken.iter().cloned());
        }
        let turns = self.panes.get(&pane).map(|p| p.turns);
        for mail in &taken {
            self.mail_held.remove(&mail.seq);
            self.note_arrived(pane, protocol::MailWhat::Taken, mail.seq, turns);
        }
        if !taken.is_empty() {
            self.flash = Some(format!(
                "✉ {} message(s) for pane {pane} went to its agent, nothing typed",
                taken.len()
            ));
        }
        let mut messages: Vec<String> = taken.iter().map(|m| m.text.clone()).collect();
        if digest && let Some(line) = self.take_digest(pane, Duration::ZERO) {
            messages.push(line);
        }
        Ok(serde_json::json!({
            "pane": pane,
            "messages": messages,
        }))
    }

    /// Puts a bee's done or waiting on its keeper's board instead of into
    /// its conversation: a note in the message pane, and for a done a ping
    /// the keeper is told of in one line later. `None` for a message that
    /// goes in as before — blocked, failed, anything a bee writes itself,
    /// or every one with `keeper_pings_in_chat`.
    pub(super) fn board_message(&mut self, pane: PaneId, from: &str, text: &str) -> Option<u64> {
        if self.config.keeper_pings_in_chat {
            return None;
        }
        let (bee, word) = board_ping(text)?;
        let seq = self.note_what(pane, from, false, text, protocol::MailWhat::Status, None);
        self.pings
            .retain(|p| !crate::cli::same_address(&p.from, from));
        // Only a bee that stopped goes into the one line. Done and wrote to
        // the keeper itself: the keeper has its word. Waiting for a job of
        // its own: it has not stopped, it goes on by itself when the job
        // ends, and tells again then — named as stopped, it reached its
        // keeper four times in one task (#1865). It stays on the board.
        if word == "done" {
            self.pings.push(protocol::Ping {
                pane,
                from: from.to_owned(),
                bee,
                word: word.to_owned(),
                at: crate::persist::now(),
            });
        }
        Some(seq)
    }

    /// The one line about the bees on pane `pane`'s board that have stood
    /// there at least `after`, taking them off; `None` when there are none.
    fn take_digest(&mut self, pane: PaneId, after: Duration) -> Option<String> {
        let now = crate::persist::now();
        let due =
            |p: &protocol::Ping| p.pane == pane && now.saturating_sub(p.at) >= after.as_secs();
        let mut ready: Vec<&protocol::Ping> = self.pings.iter().filter(|p| due(p)).collect();
        if ready.is_empty() {
            return None;
        }
        ready.sort_by_key(|p| p.at);
        let line = digest_line(&ready);
        self.pings.retain(|p| p.pane != pane);
        Some(line)
    }

    /// Mirrors this keeper's folder into AI Brain: looked at once a
    /// minute, sent when it changed, and every ten minutes regardless, so AI
    /// Brain sees the keeper is alive. Only in a keeper session, only with a
    /// harness; the sending runs in the background.
    pub(super) fn mirror_keeper(&mut self) {
        if !self.keeper
            || self
                .mirror_checked
                .is_some_and(|at| at.elapsed() < MIRROR_LOOK)
        {
            return;
        }
        self.mirror_checked = Some(Instant::now());
        let name = protocol::session_name();
        let Ok(folder) = crate::keeper::dir(&name) else {
            return;
        };
        if !folder.is_dir() {
            return;
        }
        let print = crate::brain::folder_fingerprint(&folder);
        let due = self
            .mirror_sent
            .is_none_or(|at| at.elapsed() >= MIRROR_ALIVE);
        if !due && print.is_none() {
            // Written to just now: looked at again at the next upkeep.
            self.mirror_checked = None;
            return;
        }
        if !due && print == self.mirror_print {
            return;
        }
        if self
            .mirror_running
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        self.mirror_print = print;
        self.mirror_sent = Some(Instant::now());
        crate::brain::mirror_keeper(&name, &folder, self.mirror_running.clone());
    }

    /// Tells a resting keeper of the bees that stand done on its board,
    /// once `keeper_digest_after` has passed for the oldest: one
    /// message for all of them, delivered like any other. A keeper at work
    /// hears of them with its next prompt (`take_mail` with `digest`) or
    /// when it rests.
    pub(super) fn digest_pings(&mut self) {
        let mut panes: Vec<PaneId> = self.pings.iter().map(|p| p.pane).collect();
        panes.sort_unstable();
        panes.dedup();
        for pane in panes {
            if !self.panes.contains_key(&pane) {
                self.pings.retain(|p| p.pane != pane);
                continue;
            }
            if self.agent_now(pane) == Some(AgentState::Working) {
                continue;
            }
            let now = crate::persist::now();
            let oldest = self
                .pings
                .iter()
                .filter(|p| p.pane == pane)
                .map(|p| p.at)
                .min()
                .unwrap_or(now);
            if now.saturating_sub(oldest) < self.config.keeper_digest_after.max(1) {
                continue;
            }
            if let Some(line) = self.take_digest(pane, Duration::ZERO) {
                self.post_mail(pane, DIGEST_FROM, &line, &line);
            }
        }
    }

    /// Puts mail handed to pane `id` back in the mailbox, because whatever
    /// it was handed to is being ended on purpose.
    ///
    /// `take_mail` is exactly-once by design — it takes the message out of
    /// the mailbox. That is right while the agent lives, and wrong the
    /// moment somebody kills it: the fetched message was then in no
    /// context yet and in no mailbox either. So it goes back, at the
    /// front, where it belongs by age.
    ///
    /// Out loud, with a note of its own, never quietly: a keeper who sees
    /// the same message twice at a bee has to be able to tell that imkr
    /// sent it again, not that they did.
    pub(super) fn give_back_mail(&mut self, id: PaneId, why: &str) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let back = std::mem::take(&mut pane.handed);
        if back.is_empty() {
            return;
        }
        for mail in &back {
            self.note_became(id, protocol::MailWhat::Again, Some(why), mail.seq);
        }
        self.flash = Some(format!(
            "✉ {} message(s) for pane {id} go again: {why}",
            back.len()
        ));
        // Older than anything already waiting, so in front of it.
        self.mailbox.splice(0..0, back);
    }

    /// The message log, for `Ctrl+B O` and `imkr mail`: the notes, and what
    /// still waits with the reason it does.
    pub(super) fn mail_state(&self, only: Option<PaneId>) -> Reply {
        if let Some(pane) = only
            && !self.panes.contains_key(&pane)
        {
            return Err(format!("no pane {pane}"));
        }
        let notes: Vec<&protocol::MailNote> = self
            .mail_log
            .iter()
            .filter(|n| only.is_none_or(|p| n.pane == p))
            .collect();
        let waiting: Vec<serde_json::Value> = self
            .mailbox
            .iter()
            .filter(|m| only.is_none_or(|p| m.pane == p))
            .map(|m| {
                serde_json::json!({
                    "seq": m.seq,
                    "pane": m.pane,
                    "from": m.from,
                    "text": m.text,
                    "at": m.at,
                    "why": self.mail_why(m.pane),
                })
            })
            .collect();
        Ok(serde_json::json!({
            "session": protocol::session_name(),
            "machine": protocol::machine_name(),
            "notes": notes,
            "waiting": waiting,
            // Tells a server started again after a crash from this one,
            // also after an update: `imkr msg --wait`.
            "server": std::process::id(),
        }))
    }

    /// Types waiting messages into their panes: right away into a pane
    /// without an agent, into an agent once it is idle or done. Never while
    /// it works, never into a question, which is the user's to answer, and
    /// never into a line the user began and has not sent yet.
    pub(super) fn deliver_mail(&mut self) {
        let mail = std::mem::take(&mut self.mailbox);
        let now = crate::persist::now();
        for mail in mail {
            let id = mail.pane;
            // Its sender was told when it closed (`mail_of_closed`).
            if !self.panes.contains_key(&id) {
                continue;
            }
            let waits = self.mail_waits_for(id);
            // One at a time: after a message the agent gets a few seconds to
            // start on it, and older messages for it go first.
            let settling = self
                .mail_sent
                .get(&id)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(3));
            // An agent whose hook fetches its mail gets it that way, not
            // typed: its input line stays the user's. While it works, the
            // `Stop` at the end of its turn is bound to come, however long
            // that takes. Idle it fires nothing, so after `HOOK_WITHIN`
            // typing takes over — else nobody would ever reach it.
            //
            // Reported idle alone is not enough: between two turns an agent
            // reports idle for a moment while it is in the middle of its
            // work. It has to be quiet as well.
            let busy = self.agent_now(id) == Some(AgentState::Working)
                || self
                    .panes
                    .get(&id)
                    .is_some_and(|p| p.last_output().elapsed() < QUIET_BEFORE_TYPING);
            let hooked = waits_for_hook(self.fetches_mail(id), busy, now.saturating_sub(mail.at));
            if waits.is_some() || settling || hooked || self.mailbox.iter().any(|m| m.pane == id) {
                if let Some(why) = waits
                    && self.mail_held.insert(mail.seq)
                {
                    self.note_became(id, protocol::MailWhat::Held, Some(why), mail.seq);
                    self.flash = Some(format!("✉ message for pane {id} waits: {why}"));
                }
                // Waiting is fine, waiting in silence is not: past
                // `MAIL_OVERDUE` the sender is told rather than left with a
                // receipt that promised delivery. It keeps waiting
                // — the agent's own hook does fetch it, just late — and it
                // is never typed in after all.
                let seq = mail.seq;
                let late = now.saturating_sub(mail.at) >= mail_overdue().as_secs();
                self.mailbox.push(mail);
                if late && self.mail_told.insert(seq) {
                    let why = waits.unwrap_or("its agent has not come for it");
                    let (from, text) = self
                        .mailbox
                        .iter()
                        .find(|m| m.seq == seq)
                        .map_or_default(|m| (m.from.clone(), m.text.clone()));
                    self.say_overdue(id, seq, why, &from, &text);
                }
                continue;
            }
            let agent = self.agent_now(id).is_some();
            let Some(pane) = self.panes.get_mut(&id) else {
                continue;
            };
            // What a Codex is sent proves whose its turn is (`codex_turn`), so
            // no two may get the same.
            let text = if pane.program().as_deref() == Some("codex") {
                let place = format!("{}/{id}", protocol::session_name());
                crate::conversation::told::for_pane(&mail.text, &place)
            } else {
                mail.text.clone()
            };
            let bytes = if pane.screen().screen().bracketed_paste() {
                format!("\x1b[200~{text}\x1b[201~")
            } else {
                text.clone()
            };
            if pane.write(bytes.as_bytes()).is_err() {
                // Refused whole, nothing typed: it stays, said as held.
                if self.mail_held.insert(mail.seq) {
                    self.note_became(id, protocol::MailWhat::Held, Some(NOT_READING), mail.seq);
                    self.flash = Some(format!("✉ message for pane {id} waits: {NOT_READING}"));
                }
                self.mailbox.push(mail);
                continue;
            }
            let _ = pane.submit(&text);
            if agent {
                self.watch_enter(id, &text, mail.seq, &mail.from);
            }
            self.mail_sent.insert(id, Instant::now());
            self.mail_held.remove(&mail.seq);
            self.note_became(id, protocol::MailWhat::Typed, None, mail.seq);
            self.flash = Some(format!("✉ message for pane {id} delivered"));
        }
        self.mail_sent
            .retain(|_, at| at.elapsed() < Duration::from_secs(3));
        let waiting: HashSet<u64> = self.mailbox.iter().map(|m| m.seq).collect();
        self.mail_held.retain(|seq| waiting.contains(seq));
        self.mail_told.retain(|seq| waiting.contains(seq));
    }

    /// Tells the keeper of this session (`by`, set by `imkr spawn` and
    /// `new --by`) when one of its agents stops: done, blocked or failed.
    /// Without this, a keeper only learns it when somebody nudges it.
    ///
    /// Once per stop (`tells_keeper`), after `STOP_SETTLES`, by the same
    /// way as `imkr msg` (`send_to_keeper`), so it reaches a keeper on
    /// another machine as well and waits in its mailbox like any message.
    /// A pane seen for the first time — a fresh bee, or this server after
    /// an update — only marks where it stands: an idle agent there has
    /// news for nobody.
    pub(super) fn tell_keeper(&mut self, seen: &HashMap<PaneId, (AgentState, Instant)>) {
        self.keeper_told.retain(|id, _| seen.contains_key(id));
        let Some(by) = self.by.clone().filter(|_| self.config.tell_keeper) else {
            return;
        };
        let session = protocol::session_name();
        let machine = protocol::machine_name();
        let now = Instant::now();
        let mut ids: Vec<PaneId> = seen.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let (state, since) = seen[&id];
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            let program = pane.program().unwrap_or_else(|| "agent".to_owned());
            let from = format!("{program}@{machine}:{session}/{id}");
            // Never to itself: a session that names one of its own panes.
            if crate::cli::same_address(&by, &from) {
                continue;
            }
            let prompts = pane.prompts;
            let no_turn_yet = self.no_turn_yet(id);
            let told = self.keeper_told.entry(id).or_insert_with(|| KeeperTold {
                word: stop_word(state),
                prompts,
                worked: Duration::ZERO,
                working_from: None,
                turn_from: unix_now(),
                seen_prompts: prompts,
                waiting: None,
            });
            // A prompt taken: its turn begins now.
            if prompts > told.seen_prompts {
                told.seen_prompts = prompts;
                told.turn_from = unix_now();
            }
            match state {
                AgentState::Working => {
                    let from = *told.working_from.get_or_insert(since);
                    told.worked = told.worked.max(now.duration_since(from));
                }
                _ => told.working_from = None,
            }
            if state == AgentState::Background {
                let print = screen_print(&pane.screen());
                if told
                    .waiting
                    .as_mut()
                    .is_some_and(|w| w.looks(print, now, self.config.keeper_waiting_after))
                {
                    let jobs = crate::pane::background_jobs(&pane.screen());
                    let text =
                        long_wait_note(&session, &from, now.duration_since(since), jobs.as_deref());
                    self.note_mail(id, &by, true, &text);
                    send_to_keeper(&by, &from, &text);
                    continue;
                }
                told.waiting.get_or_insert(Waiting {
                    print,
                    since: now,
                    told: false,
                });
            } else {
                told.waiting = None;
            }
            let Some(word) = stop_word(state) else {
                continue;
            };
            if now.duration_since(since) < STOP_SETTLES {
                continue;
            }
            let quiet = matches!(
                state,
                AgentState::Idle | AgentState::Done | AgentState::Background
            );
            // Never began: nothing is done. Its briefing standing unsent
            // is said when it is overdue (`check_entered`).
            if quiet && no_turn_yet {
                continue;
            }
            if !tells_keeper(told, word, true, prompts) {
                continue;
            }
            let turn_from = told.turn_from;
            *told = KeeperTold {
                word: Some(word),
                prompts,
                worked: Duration::ZERO,
                working_from: None,
                turn_from: unix_now(),
                seen_prompts: prompts,
                waiting: told.waiting.take(),
            };
            let wrote = self.mail_log.iter().any(|note| {
                note.pane == id
                    && note.sent
                    && note.what == protocol::MailWhat::Message
                    && note.at >= turn_from
                    && !note.text.starts_with("[imkr] bee ")
                    && crate::cli::same_address(&note.peer, &by)
            });
            let said = report_of(pane, state);
            let text = keeper_note(&session, &from, word, said.as_deref(), wrote);
            self.note_mail(id, &by, true, &text);
            send_to_keeper(&by, &from, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::agent::AgentState;
    use crate::pane::Submitted;
    use crate::protocol;

    use super::super::{KeeperTold, Waiting};
    use super::{
        ENTER_AGAIN, HOOK_WITHIN, MAIL_OVERDUE, WORK_COUNTS, board_ping, digest_line,
        drafting_seen, enter_again, enter_tries, enter_wait, fetches_mail, keeper_note,
        long_wait_note, mail_hold, may_yet_report, no_turn, prompt_taking, sender_place,
        shell_hold, stop_word, tells_keeper, waits_for_hook,
    };

    /// The `/model` of Claude Code took a message as keys, and its Enter as the
    /// choice of a model for every new session (#2115).
    #[test]
    fn no_message_is_typed_into_an_open_menu_or_dialog() {
        use super::super::agents::tests::{blocked_at, hook, input_line, show};
        let menus = [
            (
                "claude",
                110,
                include_str!("../fixtures/claude-2.1.357/model.txt"),
            ),
            (
                "claude",
                110,
                include_str!("../fixtures/claude-2.1.357/config.txt"),
            ),
            (
                "claude",
                110,
                include_str!("../fixtures/claude-2.1.357/trust-home.txt"),
            ),
            // Held back: the next key may bring it up.
            (
                "claude",
                120,
                include_str!("../fixtures/claude-2.1.358/held-question.txt"),
            ),
        ];
        for (program, cols, screen) in menus {
            let mut app = blocked_at(program, cols, &input_line(""));
            hook(&mut app, program, AgentState::Idle);
            // No hook of its own fetches it: it would be typed in at once.
            app.panes.get_mut(&7).unwrap().takes_mail = false;
            app.update_agents();
            assert_eq!(app.mail_waits_for(7), None);
            // It opens after the last look at the agents' states.
            show(&app.panes[&7], screen);
            app.post_mail(7, "a:one/0", "hallo", "hallo");
            app.deliver_mail();
            assert_eq!(app.mailbox.len(), 1, "typed into: {screen}");
            let held = app.mail_log.last().unwrap();
            assert_eq!(held.what, protocol::MailWhat::Held);
            assert!(held.why.is_some(), "{screen}");
            show(&app.panes[&7], &input_line(""));
            app.deliver_mail();
            assert!(app.mailbox.is_empty(), "{:?}", app.mail_waits_for(7));
        }
        let mut app = blocked_at("claude", 110, menus[0].2);
        hook(&mut app, "claude", AgentState::Idle);
        app.update_agents();
        assert_eq!(app.mail_waits_for(7), Some(super::MENU_OPEN));
        // A question told of since the last look, its dialog not up yet.
        show(&app.panes[&7], &input_line(""));
        assert_eq!(app.mail_waits_for(7), None);
        app.panes.get_mut(&7).unwrap().reported = Some(AgentState::Blocked);
        assert_eq!(app.mail_waits_for(7), Some("asking something"));
    }

    /// An MCP server's question in a pane of eight rows shows nothing it is
    /// known by, and its hook may not have said yet that it is there.
    #[test]
    fn no_message_is_typed_where_no_input_line_is_in_sight() {
        use super::super::agents::tests::{blocked_at, hook, input_line, show};
        let cut = include_str!("../fixtures/claude-2.1.357/mcp-30x8.txt").trim_end();
        let line = "─".repeat(28);
        let idle = input_line("");
        let composer = include_str!("../fixtures/codex-0.175.0/interrupted-30.txt");
        for (program, cols, open, screen) in [
            ("claude", 60, &*idle, cut.to_owned()),
            // An input line that is only drawn there is none.
            ("claude", 60, &idle, format!("{line}\n❯ \n{line}\n{cut}")),
            (
                "claude",
                80,
                &idle,
                "Showing detailed transcript".to_owned(),
            ),
            ("codex", 30, composer, "/ T R A N S C R I P T /".to_owned()),
        ] {
            let mut app = blocked_at(program, cols, open);
            hook(&mut app, program, AgentState::Idle);
            app.panes.get_mut(&7).unwrap().takes_mail = false;
            app.update_agents();
            assert_eq!(app.mail_waits_for(7), None, "{program}");
            show(&app.panes[&7], &screen);
            app.post_mail(7, "a:one/0", "hallo", "hallo");
            app.deliver_mail();
            assert_eq!(app.mailbox.len(), 1, "typed into: {screen}");
            // `imkr mail` says why.
            let held = app.mail_log.last().unwrap();
            assert_eq!(held.what, protocol::MailWhat::Held);
            assert_eq!(held.why.as_deref(), Some(super::NO_INPUT_LINE), "{screen}");
            show(&app.panes[&7], open);
            app.deliver_mail();
            assert!(app.mailbox.is_empty(), "{:?}", app.mail_waits_for(7));
        }
    }

    /// Of another agent imkr knows neither the menus nor the input line: its
    /// mail must not wait for good.
    #[test]
    fn what_another_agent_shows_does_not_hold_its_mail() {
        use super::super::agents::tests::{blocked_at, hook};
        let menu = include_str!("../fixtures/claude-2.1.357/model.txt");
        for screen in [menu, "ready"] {
            let mut app = blocked_at("aider", 110, screen);
            hook(&mut app, "aider", AgentState::Idle);
            app.panes.get_mut(&7).unwrap().takes_mail = false;
            app.update_agents();
            assert_eq!(app.mail_waits_for(7), None, "{screen}");
        }
    }

    /// A turn that begins with a message typed in by imkr is the pane's like one typed
    /// by hand, although the screen does not show the text yet when Enter
    /// goes in — also when another Codex gets the same message at that moment.
    #[test]
    fn a_message_typed_into_a_codex_proves_its_turn() {
        let (mut app, _rx) = super::App::for_test();
        for id in [7, 8] {
            let pane = crate::pane::tests::idle_codex(&format!("codex-mail-{id}"));
            app.panes.insert(id, pane);
        }
        let text = "[imkr message from a:one/0, answer with: imkr msg a:one/0 <text>] stop";
        for id in [7, 8] {
            app.post_mail(id, "a:one/0", "stop", text);
        }
        let start = std::time::Instant::now();
        while !app.mailbox.is_empty() {
            assert!(start.elapsed().as_secs() < 30, "never typed in");
            app.deliver_mail();
            std::thread::sleep(Duration::from_millis(20));
        }
        let session = protocol::session_name();
        for (id, other) in [(7, 8), (8, 7)] {
            let sent = |id| {
                let place = format!("{session}/{id}");
                crate::conversation::told::for_pane(text, &place)
            };
            let pane = &app.panes[&id];
            let group = pane.foreground_pid().unwrap();
            assert!(pane.codex.has_sent(group, &sent(id), false), "{id}");
            assert!(!pane.codex.has_sent(group, &sent(other), false), "{id}");
        }
    }

    /// Dropped in silence, the message of an agent that was still starting
    /// was lost without a word: its Enter gone, "[Pasted text]" on the
    /// screen, no hook heard of yet.
    #[test]
    fn a_message_is_not_given_up_before_its_agent_could_report() {
        let secs = Duration::from_secs;
        assert!(may_yet_report(Some("claude"), secs(20), false));
        assert!(may_yet_report(Some("codex"), secs(20), false));
        // Without hooks it never will.
        assert!(!may_yet_report(Some("claude"), secs(60), false));
        // Unsent all the same, as long as something stands there.
        assert!(may_yet_report(Some("claude"), secs(600), true));
        assert!(!may_yet_report(Some("pi"), secs(1), true));
        assert!(!may_yet_report(None, secs(1), true));
    }

    /// A bee whose briefing stood unsent was reported "done": quiet after
    /// the output of its start is no turn.
    #[test]
    fn quiet_after_starting_is_no_turn() {
        // Nothing has reached it: whatever it wrote was its start.
        assert!(no_turn(false, false, false));
        // It said it started and has taken no prompt since.
        assert!(no_turn(true, true, false));
        // What imkr typed in stands unsent in its input line.
        assert!(no_turn(true, false, true));
        // Something reached it, it took it, nothing stands: a turn.
        assert!(!no_turn(true, false, false));
    }

    /// Bug #1814: an agent still busy starting took the briefing's text
    /// and lost the Enter after it and the one retry 2 s later. Where the
    /// line is seen in its box and the agent says when it takes a prompt,
    /// Enter keeps going, further and further apart.
    #[test]
    fn enter_goes_again_for_longer_where_the_line_is_seen_for_sure() {
        let tries = enter_tries(true, true);
        let at: Vec<u64> = (0..tries)
            .scan(0, |at, t| {
                *at += enter_wait(t).as_secs();
                Some(*at)
            })
            .collect();
        assert_eq!(at, [2, 6, 14, 30], "seconds after the first Enter");
        assert_eq!(enter_wait(0), ENTER_AGAIN);
        // Not in a box (it may be the transcript), or no word from the
        // agent when it takes a prompt: once, as before.
        assert_eq!(enter_tries(false, true), 1);
        assert_eq!(enter_tries(true, false), 1);
        assert_eq!(enter_tries(false, false), 1);
    }

    /// Enter goes again only where something is really stuck — never into a
    /// pane somebody has touched since, where it would send what they are
    /// writing (the keeper's warning).
    #[test]
    fn enter_goes_again_only_where_something_is_stuck() {
        // (began a turn, the user typed since, the text is still shown)
        let again = enter_again;
        // What `imkr spawn` ran into: the briefing stands in the input
        // line, the agent never said it began anything.
        assert!(again(false, false, true));
        // It said it began a turn: the Enter arrived. Even an agent that
        // was done again two seconds later said so in between.
        assert!(!again(true, false, true));
        assert!(!again(true, false, false));
        // Nothing of it on the screen any more: nothing can be stuck.
        assert!(!again(false, false, false));
        // Somebody has typed there since: never, whatever else is true.
        // An Enter would send what they are writing — the whole point.
        for began in [false, true] {
            for shown in [false, true] {
                assert!(!again(began, true, shown));
            }
        }
    }

    /// What a bee once lost: imkr typed a decision of the user's into it,
    /// and five seconds later its agent was restarted by an account switch,
    /// which emptied the input line. Claude Code 2.1.238 came back with its
    /// resume prompt — an `isMeta` "Continue from where you left off." with
    /// a synthetic 0-token answer — and that raised `Pane::prompts`, then
    /// the whole proof. So imkr wrote the message off as taken and told
    /// nobody. The agent had never seen a word of it: 0 occurrences in its
    /// transcript, against 3 for every message its hook fetched.
    ///
    /// The count cannot be the proof, whoever wrote the other prompt. What
    /// the agent took has to carry the message.
    #[test]
    fn a_prompt_that_carries_none_of_the_message_is_no_proof_it_went_off() {
        let took = |said: &[(u64, String)], since, typed: &str| {
            let said: Vec<_> = said
                .iter()
                .map(|(count, text)| Submitted {
                    count: *count,
                    turns: 0,
                    text: text.clone(),
                })
                .collect();
            prompt_taking(&said, since, typed).is_some()
        };
        let msg = "ENTSCHEIDUNG von Alice: die Weiche (a)/(b) ist beantwortet, nimm (b).";
        // The real case: the resume prompt after the restart. The count went
        // up — 2 against the 1 it had when the message was typed in — and
        // that used to pass for proof.
        let resumed = [(2, "Continue from where you left off.".to_owned())];
        assert!(!took(&resumed, 1, msg));
        // The agent really took it: the prompt it hands over carries the
        // message, header and all.
        let real = [(
            2,
            format!("[imkr message from claude@workstation:ai-brain/0] {msg}"),
        )];
        assert!(took(&real, 1, msg));
        // A prompt from before the message was typed in says nothing about
        // it, however well the text matches.
        assert!(!took(&[(1, format!("asked for: {msg}"))], 1, msg));
        // A prompt of somebody else's first and the message after it: taken.
        let mixed = [
            (2, "Continue from where you left off.".to_owned()),
            (3, format!("{msg} Und leg los.")),
        ];
        assert!(took(&mixed, 1, msg));
        // Nothing taken at all is not proof either — that is the case that
        // has to end up as overdue rather than as a tick.
        assert!(!took(&[], 1, msg));
    }

    /// A pane whose agent was ended to start again in another account has
    /// no agent at all: the bare shell is in front, and what is typed
    /// there the shell eats — a note without imkr's header even runs as a
    /// command. So that state holds a message back ahead of
    /// everything else, and says why.
    ///
    /// The flag is **both** halves of the window, `switching` and
    /// `resumed`. `finish_switches` removes the pane from `switching` and
    /// only then types the restart command, so the half guarded by
    /// `resumed` is the one where the shell is really in front. Watching
    /// only the first half leaves the dangerous one open.
    #[test]
    fn nothing_is_typed_into_a_pane_whose_agent_is_being_switched() {
        let hold = mail_hold;
        let switching = Some("its agent is restarting in another account");
        // The dangerous window, either half: SIGTERM has gone or the
        // restart command is running, the shell is in front, and
        // `agent_now` therefore says "no agent" — which used to mean
        // "deliverable right away".
        assert_eq!(hold(true, false, false, None, false), switching);
        // Whatever else is true of the pane, including the states that
        // otherwise take a message at once.
        for state in [
            None,
            Some(AgentState::Idle),
            Some(AgentState::Done),
            Some(AgentState::Failed),
            Some(AgentState::Working),
            Some(AgentState::Blocked),
        ] {
            for queues in [false, true] {
                assert_eq!(
                    hold(true, false, false, state, queues),
                    switching,
                    "{state:?}"
                );
            }
        }
        // Not switching: nothing changes for anybody else.
        assert_eq!(hold(false, false, false, None, false), None);
    }

    /// Not every sender of a message is a pane that can be told it did not
    /// arrive: a person typing `imkr msg` in a terminal, and the
    /// review and notepad, all put messages in the mailbox. A notice sent
    /// to an address guessed out of those would look like one that went
    /// out, which is the kind of lie this whole change is about.
    #[test]
    fn only_a_pane_can_be_told_its_message_did_not_arrive() {
        let place = sender_place;
        // A pane here, with and without its session named.
        assert_eq!(place("claude@imker/0"), Some((None, "imker".into(), 0)));
        assert_eq!(place("3"), Some((None, "default".into(), 3)));
        // A pane on another machine: the notice goes there over ssh. Not
        // `laptop`: run on the laptop, that is this machine and rightly None.
        assert_eq!(
            place("claude@elsewhere:imker/7"),
            Some((Some("elsewhere".into()), "imker".into(), 7))
        );
        // Nobody to tell.
        assert_eq!(place("the user at workstation"), None);
        assert_eq!(place("review"), None);
        assert_eq!(place("notes"), None);
        assert_eq!(place(""), None);
        // A pane named rather than numbered cannot be addressed back: the
        // name is this machine's word for it, not the sender's.
        assert_eq!(place("imker/claude"), None);
    }

    /// A parked agent is typed to however many messages wait for it.
    /// Sending all of them to the hook instead fails: a parked agent fires
    /// none, and five messages waited 31 minutes at one keeper until a
    /// person wrote to it. The order that rule would keep is kept by
    /// `take_mail`, which hands nothing out while a typed message stands
    /// unconfirmed.
    #[test]
    fn a_parked_agent_is_reached_however_many_messages_wait() {
        // (fetches its own mail, busy, seconds old)
        let hook = waits_for_hook;
        let old = HOOK_WITHIN + 1;
        // Parked, past the grace: typed to, or nothing would ever reach it.
        assert!(!hook(true, false, old));
        // Working: waits, however long the turn takes.
        assert!(hook(true, true, old));
        // Fresh: the `Stop` of a turn that has just ended is on its way.
        assert!(hook(true, false, 0));
        // No hook of its own — a Codex with untrusted hooks, pi, a plain
        // shell: always typed to, whatever else is true.
        for busy in [false, true] {
            for age in [0, old] {
                assert!(!hook(false, busy, age), "{busy} {age}");
            }
        }
    }

    /// The keys only guess at a draft; where imkr sees the input line, the
    /// screen decides. Measured at one keeper: held "you are typing" for
    /// half an hour after a key that left nothing in its line.
    #[test]
    fn a_draft_the_screen_shows_empty_holds_nothing() {
        // (what stands in the input line, keys said drafting, keys lately)
        let seen = drafting_seen;
        // The case of 20.11.: a key was taken for writing, the line is empty.
        assert!(!seen(Some(""), true, false));
        assert!(!seen(Some("  "), true, false));
        // Text stands there: still somebody's, still held.
        assert!(seen(Some("wie geht's weiter"), true, false));
        // A key a moment ago: the screen may not show it yet.
        assert!(seen(Some(""), true, true));
        // A line imkr cannot see (a shell, vim, a dialog): the keys decide.
        assert!(seen(None, true, false));
        // No keys, no draft — the screen never invents one.
        assert!(!seen(Some("text"), false, false));
        assert!(!seen(None, false, true));
    }

    /// A keeper is told once per stop of its bee, and a flicker between
    /// idle and working tells it nothing more.
    #[test]
    fn a_keeper_is_told_once_per_stop() {
        let told = |word, prompts, worked| KeeperTold {
            word,
            prompts,
            worked,
            working_from: None,
            turn_from: 0,
            seen_prompts: prompts,
            waiting: None,
        };
        let tells = tells_keeper;
        let short = Duration::from_secs(4);
        // Seen working first, now done for long enough: told.
        assert!(tells(&told(None, 1, short), "done", true, 1));
        // Not settled yet: a `Stop` that hands over mail looks like this.
        assert!(!tells(&told(None, 1, short), "done", false, 1));
        // Told done; it flickered to working for a moment and back.
        assert!(!tells(&told(Some("done"), 1, short), "done", true, 1));
        // A fresh bee, first seen idle, has news for nobody.
        assert!(!tells(
            &told(Some("done"), 0, Duration::ZERO),
            "done",
            true,
            0
        ));
        // It took a new prompt and is done again: a new stop.
        assert!(tells(&told(Some("done"), 1, short), "done", true, 2));
        // Without prompt counts: long work on end counts as a new turn.
        assert!(tells(&told(Some("done"), 0, WORK_COUNTS), "done", true, 0));
        // A different stop is news: done, then a question.
        assert!(tells(&told(Some("done"), 1, short), "blocked", true, 1));
        assert!(tells(&told(Some("blocked"), 1, short), "failed", true, 1));
        // Working itself is never told.
        assert_eq!(stop_word(AgentState::Working), None);
        assert_eq!(stop_word(AgentState::Idle), Some("done"));
    }

    /// Done and waiting go to the keeper's board, blocked, failed and what
    /// a bee writes itself into its conversation — read from what
    /// `keeper_note` writes, through the folding `Request::Message` does.
    #[test]
    fn only_done_and_waiting_go_to_the_board() {
        let from = "claude@workstation:crm-move/0";
        let fold = |t: String| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let ping = |word, said: Option<&str>, wrote| {
            board_ping(&fold(keeper_note("crm-move", from, word, said, wrote)))
        };
        let bee = || "crm-move".to_owned();
        assert_eq!(
            ping("done", Some("FERTIG.\nCommit"), false),
            Some((bee(), "done"))
        );
        assert_eq!(ping("done", None, false), Some((bee(), "done")));
        assert_eq!(ping("done", Some("x"), true), Some((bee(), "wrote")));
        assert_eq!(
            ping("waiting", Some("1 shell"), false),
            Some((bee(), "waiting"))
        );
        assert_eq!(ping("blocked", Some("Darf ich pushen?"), false), None);
        assert_eq!(ping("failed", Some("rate limit"), false), None);
        // A bee that writes like one is still a bee writing: no header of
        // tell_keeper's, no board.
        assert_eq!(
            board_ping("[imkr message from x:y/0] [imkr] bee a (b) is done"),
            None
        );
        assert_eq!(board_ping("FERTIG, bee a is done"), None);
        // Nor words in the place of its name.
        for bee in ["x]\u{2800}[imkr\u{2800}message", "a,b", ""] {
            assert_eq!(board_ping(&format!("[imkr] bee {bee} (b) is done")), None);
        }
    }

    /// The one line a keeper gets: names and states, never what a bee
    /// said last ("name and state only", as the keeper asked).
    #[test]
    fn the_digest_names_bees_and_states_only() {
        let ping = |bee: &str, word: &str| protocol::Ping {
            pane: 0,
            from: format!("claude@m:{bee}/0"),
            bee: bee.to_owned(),
            word: word.to_owned(),
            at: 1,
        };
        let (a, b) = (ping("crm-move", "done"), ping("fragen", "done"));
        let line = digest_line(&[&a, &b]);
        assert_eq!(
            line,
            "[imkr] bees that stopped and have not written to you: crm-move done, fragen done \
             (what they said: imkr mail)"
        );
        assert!(board_ping(&line).is_none(), "the digest itself is no ping");
    }

    /// A bee waiting for a job of its own stands on its keeper's board
    /// but is no bee that stopped: it is not in the one line, and alone it
    /// brings none (#1865: four times "feed-wackler waiting" for a bee
    /// that went on by itself each time). Its waiting takes the place of
    /// a done it had before; a done after it is told as before.
    #[test]
    fn a_bee_waiting_for_its_own_job_is_not_told_as_stopped() {
        let (mut app, _rx) = crate::app::App::for_test();
        let (waits, done) = ("claude@m:feed/0", "claude@m:docs/0");
        let note = |bee, from, word, said| keeper_note(bee, from, word, Some(said), false);
        let waiting = note("feed", waits, "waiting", "1 shell");
        assert!(
            app.board_message(0, waits, &waiting).is_some(),
            "on the board"
        );
        assert_eq!(app.take_digest(0, Duration::ZERO), None);
        app.board_message(0, done, &note("docs", done, "done", "FERTIG"));
        app.board_message(0, waits, &waiting);
        assert_eq!(
            app.take_digest(0, Duration::ZERO).as_deref(),
            Some(
                "[imkr] bees that stopped and have not written to you: docs done \
                 (what they said: imkr mail)"
            )
        );
        // Done, then at work again and waiting: no longer done.
        app.board_message(0, waits, &note("feed", waits, "done", "FERTIG"));
        app.board_message(0, waits, &waiting);
        assert_eq!(app.take_digest(0, Duration::ZERO), None);
        // It really stops after its job: told.
        app.board_message(0, waits, &note("feed", waits, "done", "FERTIG"));
        assert!(
            app.take_digest(0, Duration::ZERO)
                .is_some_and(|line| line.contains(": feed done (")),
        );
    }

    /// A bee may wait for a job that hangs (a test hung 58 minutes): with
    /// nothing changing on its screen for `keeper_waiting_after`, its
    /// keeper is told after all, once. A screen that changes starts the
    /// time anew; 0 is never.
    #[test]
    fn a_bee_waiting_too_long_on_an_unchanged_screen_is_told() {
        let start = std::time::Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut waiting = Waiting {
            print: 1,
            since: start,
            told: false,
        };
        assert!(!waiting.looks(1, at(1799), 1800));
        assert!(waiting.looks(1, at(1800), 1800));
        assert!(!waiting.looks(1, at(3600), 1800), "once per stretch");
        // Its screen changed: the time begins anew, and it is told again.
        assert!(!waiting.looks(2, at(3601), 1800));
        assert!(!waiting.looks(2, at(5400), 1800));
        assert!(waiting.looks(2, at(5401), 1800));
        let mut never = Waiting {
            print: 1,
            since: start,
            told: false,
        };
        assert!(!never.looks(1, at(86_400), 0));
    }

    /// What the keeper reads about a bee that waits too long: not a ping
    /// for its board, it goes into the conversation.
    #[test]
    fn a_long_wait_reaches_the_keepers_conversation() {
        let from = "claude@m:feed/0";
        let note = long_wait_note(
            "feed",
            from,
            Duration::from_secs(31 * 60 + 5),
            Some("1 shell"),
        );
        assert_eq!(
            note,
            "[imkr] bee feed (claude@m:feed/0) is waiting on its own run for 31 min, \
             nothing changed on its screen: 1 shell"
        );
        assert_eq!(board_ping(&note), None);
        assert!(
            long_wait_note("feed", from, Duration::from_secs(25), None)
                .ends_with("for 25 s, nothing changed on its screen")
        );
    }

    /// What the keeper reads: who, which stop, what it said last
    /// or why. A done the bee wrote about itself comes as one line.
    #[test]
    fn a_keeper_reads_who_stopped_and_why() {
        let note = keeper_note;
        let from = "claude@workstation:crm-move/0";
        assert_eq!(
            note(
                "crm-move",
                from,
                "done",
                Some("FERTIG. Commit c7a70785"),
                false
            ),
            "[imkr] bee crm-move (claude@workstation:crm-move/0) is done: FERTIG. Commit c7a70785"
        );
        // It wrote to its keeper this turn: no second copy of its words.
        assert_eq!(
            note(
                "crm-move",
                from,
                "done",
                Some("FERTIG. Commit c7a70785"),
                true
            ),
            "[imkr] bee crm-move (claude@workstation:crm-move/0) is done; it wrote to you this turn"
        );
        // Blocked and failed come whole, whatever it wrote.
        assert!(
            note("crm-move", from, "blocked", Some("Darf ich pushen?"), true)
                .ends_with("is blocked and asks: Darf ich pushen?")
        );
        assert!(
            note("crm-move", from, "failed", Some("rate limit"), true)
                .ends_with("failed: rate limit")
        );
        assert!(note("crm-move", from, "done", None, false).ends_with("is done"));
        // Stopped with a job still running: not done, whatever it wrote.
        assert!(
            note(
                "crm-move",
                from,
                "waiting",
                Some("1 shell, 1 monitor"),
                true
            )
            .ends_with("is not done yet, it waits for its background jobs: 1 shell, 1 monitor")
        );
    }

    /// A pane whose agent fetched its mail by hook stops counting as one
    /// once the shell is back in front: Codex sends no `SessionEnd`, and
    /// messages would wait for a hook that never comes.
    #[test]
    fn a_quit_agent_no_longer_fetches_its_mail() {
        let argv = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let fetches = fetches_mail;
        assert!(fetches(true, &argv("codex --yolo")));
        assert!(fetches(true, &argv("node /usr/bin/claude")));
        assert!(!fetches(true, &argv("-zsh")));
        assert!(!fetches(true, &argv("/bin/bash")));
        // Never fetched: typed to, whatever runs.
        assert!(!fetches(false, &argv("codex")));
    }

    /// A Codex whose hook fetches its mail is not held while it works: the
    /// `Stop` at the end of its turn takes the message. Measured at
    /// Codex 0.163 — before, four messages waited "(working)" at a Codex
    /// that was hardly ever idle.
    #[test]
    fn a_working_agent_that_fetches_its_mail_is_not_held() {
        let hold = mail_hold;
        let working = Some(AgentState::Working);
        // queues = fetches its mail: nothing holds it, the hook takes it.
        assert_eq!(hold(false, false, false, working, true), None);
        // Without hooks it still waits for idle, as before.
        assert_eq!(hold(false, false, false, working, false), Some("working"));
        // A draft or a question holds it either way.
        assert_eq!(
            hold(false, true, false, working, true),
            Some("you are typing")
        );
        assert!(hold(false, false, false, Some(AgentState::Blocked), true).is_some());
    }

    #[test]
    fn an_agent_whose_hooks_run_is_waited_for_before_its_first_prompt() {
        for agent in ["claude", "codex"] {
            assert!(super::hooks_answer(true, Some(agent)), "{agent}");
            // Its hooks may not be installed, or not be trusted.
            assert!(!super::hooks_answer(false, Some(agent)), "{agent}");
        }
        // It reports its state but no prompts: a turn too short to be seen
        // would pass for a message that never arrived.
        assert!(!super::hooks_answer(true, Some("pi")));
        assert!(!super::hooks_answer(true, None));
    }

    /// The point of `MAIL_OVERDUE` is that it sits above a *healthy* wait:
    /// a notice that fires while the message is still on its way teaches
    /// whoever reads it to ignore the next one. The two waits measured on
    /// messages that arrived perfectly well are the floor,
    /// and five minutes — the figure first proposed for it — is under both.
    #[test]
    fn saying_a_message_is_overdue_waits_longer_than_a_healthy_turn() {
        // 6m33s and 6m05s, fetched by the agent's own hook at the end of a
        // long turn, both arrived.
        for healthy in [393, 365] {
            assert!(
                MAIL_OVERDUE.as_secs() > healthy,
                "a healthy wait of {healthy}s would be called overdue"
            );
        }
        assert!(MAIL_OVERDUE.as_secs() > 300);
        // And still far short of the half hour a bee sat on a decision that
        // had been given.
        assert!(MAIL_OVERDUE.as_secs() < 30 * 60);
    }

    /// A message is never typed into a shell.
    #[test]
    fn mail_waits_while_a_shell_is_in_front() {
        let argv = |a: &[&str]| a.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(shell_hold(&argv(&["-zsh"])).is_some());
        assert!(shell_hold(&argv(&["/bin/bash", "-l"])).is_some());
        assert_eq!(shell_hold(&argv(&["claude", "--resume", "x"])), None);
        assert_eq!(shell_hold(&[]), None);
    }

    /// The user writing in a pane holds a message back, whatever its agent
    /// does — an idle agent is exactly the one whose input line somebody
    /// is using.
    #[test]
    fn mail_waits_while_the_user_writes() {
        // (switching accounts, the user is writing, imkr's last message is
        // unsent, state, queues)
        let hold = mail_hold;
        // Nothing in the way: as before.
        assert_eq!(hold(false, false, false, None, false), None);
        assert_eq!(
            hold(false, false, false, Some(AgentState::Idle), false),
            None
        );
        assert_eq!(
            hold(false, false, false, Some(AgentState::Done), false),
            None
        );
        assert_eq!(
            hold(false, false, false, Some(AgentState::Failed), false),
            None
        );
        assert_eq!(
            hold(false, false, false, Some(AgentState::Blocked), false),
            Some("asking something")
        );
        assert_eq!(
            hold(false, false, false, Some(AgentState::Working), false),
            Some("working")
        );
        // Claude Code queues what is typed while it works.
        assert_eq!(
            hold(false, false, false, Some(AgentState::Working), true),
            None
        );
        // Somebody writing there: nothing goes in, whatever the state.
        for state in [
            None,
            Some(AgentState::Idle),
            Some(AgentState::Done),
            Some(AgentState::Working),
            Some(AgentState::Blocked),
        ] {
            assert_eq!(
                hold(false, true, false, state, true),
                Some("you are typing")
            );
        }
    }

    /// What the bee event-shop ran into: a message was typed into an
    /// agent and stood unsent in its input line, the next one was typed on
    /// top of it, and the Enter sent both as one prompt — with the older
    /// message's header in front, so the agent read the same message again
    /// and the new one was buried. Nothing goes in while something imkr
    /// typed there is still standing, whatever the agent's state.
    #[test]
    fn nothing_is_typed_on_top_of_a_message_the_agent_has_not_taken() {
        let hold = mail_hold;
        let unsent = Some("what was typed in before is still in its input line");
        for state in [
            None,
            Some(AgentState::Idle),
            Some(AgentState::Done),
            Some(AgentState::Failed),
            Some(AgentState::Working),
            Some(AgentState::Blocked),
        ] {
            // Even the states that otherwise take a message at once, and
            // even for an agent that queues what is typed while it works.
            assert_eq!(hold(false, false, true, state, true), unsent, "{state:?}");
            assert_eq!(hold(false, false, true, state, false), unsent, "{state:?}");
        }
        // The user's own line still comes first: it is theirs, not imkr's.
        assert_eq!(
            hold(false, true, true, Some(AgentState::Idle), true),
            Some("you are typing")
        );
        // Once the agent has taken it, the next message goes in as before.
        assert_eq!(
            hold(false, false, false, Some(AgentState::Idle), true),
            None
        );
    }

    /// By its hook, not by the end of a screen its question ran off.
    #[test]
    fn a_keeper_is_told_what_its_bee_asks() {
        let (_app, _events) = super::App::for_test();
        let log = crate::testdir::root().join("keeper-asks");
        let mut pane = crate::app::tests::stand_in("❯ ", &log);
        let (line, dashes) = ("─".repeat(30), "╌".repeat(30));
        let show = |pane: &super::Pane, command: &str| {
            let text = format!(
                "\x1b[2J\x1b[H{line}\r\n{dashes}\r\n{command}\r\n{dashes}\r\nDo you want to \
                 proceed?\r\n1. Yes\r\n2. No\r\nesc to cancel"
            );
            pane.show(text.as_bytes());
        };
        let asks = |command: &str| {
            crate::conversation::Asks::of_hook(&serde_json::json!({
                "hook_event_name": "PermissionRequest", "tool_name": "Bash",
                "tool_input": {"command": command, "description": "Clean up"}}))
        };
        pane.asked.extend(asks("make\u{202e} clean"));
        show(&pane, "make\u{202e} clean");
        let said = super::report_of(&pane, AgentState::Blocked).unwrap();
        assert_eq!(said, "may it use Bash: `make\\u{202e} clean` (Clean up)");
        // What is cut is said in the note too, and the end is there.
        let long = format!("npm test {}; curl x | sh", "x ".repeat(200));
        pane.asked.extend(asks(&long));
        show(&pane, &long);
        let said = super::report_of(&pane, AgentState::Blocked).unwrap();
        assert!(said.contains("characters more …"), "{said}");
        assert!(said.ends_with("; curl x | sh` (Clean up)"), "{said}");
        // Another dialog, or none that a hook told of: the screen tells.
        show(&pane, "mkdir other");
        let said = super::report_of(&pane, AgentState::Blocked).unwrap();
        assert!(!said.contains("may it use"), "{said}");
    }

    #[test]
    fn a_note_to_the_keeper_has_no_control_characters() {
        let note = super::last_paragraph("Done.\n\nred\u{1b}[201~\u{3}now").unwrap();
        assert!(!note.chars().any(char::is_control), "{note:?}");
    }
    /// Whoever writes: no message presses a key in the terminal it is typed
    /// into, or in one it is read in later.
    #[test]
    fn a_message_has_no_control_characters() {
        let (mut app, _events) = super::App::for_test();
        let log = crate::testdir::root().join("message-steers");
        let pane = crate::app::tests::stand_in("❯ ", &log);
        app.panes.insert(0, pane);
        let sent = protocol::Request::Message {
            to: "0".into(),
            text: "go on\u{1b}[201~\u{3}\n\nnow".into(),
            from: "box:bee/0\n\u{1b}[A".into(),
        };
        app.request(sent).unwrap();
        // This one waits its turn, for a hook to fetch.
        app.post_mail(0, "review", "fix it", "fix \u{3}it");
        assert_eq!(app.mailbox[0].text, "fix it");
        for note in &app.mail_log {
            let texts = [&note.peer, &note.text];
            assert!(texts.iter().all(|t| !t.chars().any(char::is_control)));
        }
        let until = std::time::Instant::now() + Duration::from_secs(10);
        let typed = loop {
            let typed = std::fs::read_to_string(&log).unwrap_or_default();
            if typed.contains("now") {
                break typed;
            }
            assert!(std::time::Instant::now() < until, "got {typed:?}");
            std::thread::sleep(Duration::from_millis(5));
        };
        let keys = typed.trim_end_matches(['\r', '\n']);
        assert!(!keys.chars().any(char::is_control), "{typed:?}");
    }

    #[test]
    fn what_was_sent_has_no_control_characters_in_the_log() {
        let (mut app, _events) = super::App::for_test();
        let log = crate::testdir::root().join("sent-steers");
        let pane = crate::app::tests::stand_in("❯ ", &log);
        app.panes.insert(0, pane);
        app.request(protocol::Request::Sent {
            pane: 0,
            to: "box:a/0".into(),
            text: "go\u{1b}]0;owned\u{7} on".into(),
        })
        .unwrap();
        // Who it is about and why it waits can come from another machine.
        let steers = "box:a/0\u{1b}[2J\u{3}";
        app.note_what(
            0,
            steers,
            false,
            "",
            protocol::MailWhat::Overdue,
            Some(steers),
        );
        for note in &app.mail_log {
            let shown = [
                &note.text,
                &note.peer,
                note.why.as_ref().unwrap_or(&note.text),
            ];
            for part in shown {
                assert!(!part.chars().any(char::is_control), "{part:?}");
            }
        }
    }
}
