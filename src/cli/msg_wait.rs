//! `imkr msg --wait`: waits until the turn that worked on a message is over
//! and gives back what its agent answered.
//!
//! The turn is told by the agent's own hooks: the server counts the turns
//! an agent ended and notes the count when it took the message
//! (`MailNote::turns`). Watching the agent's state alone missed a turn that
//! was over before anybody looked, and took the end of the turn before for
//! the answer. That way is left for an agent without hooks and for an
//! older server.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::client;
use crate::conversation::Conversation;
use crate::layout::PaneId;
use crate::protocol::Request;

/// The exit code when the agent asks something instead of answering.
pub const ASKS: i32 = 2;

/// How long an answer may take.
const ANSWER_WITHIN: Duration = Duration::from_mins(30);

/// How long another machine may take to pass its answer on: it gives up
/// itself after `ANSWER_WITHIN`, and says why.
pub const ELSEWHERE_WITHIN: Duration = Duration::from_mins(31);

/// How often the session is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(300);

/// How long after a turn's end the state shown may still be from before it:
/// jobs the agent left running show only then.
const SETTLES: Duration = Duration::from_secs(1);

/// How long an agent that works after the turn's end is waited for. Longer
/// means that it took up another message.
const NEXT_TURN: Duration = Duration::from_secs(3);

/// How long an agent may be gone: a switch to another account starts it
/// again.
const GONE: Duration = Duration::from_secs(30);

/// How long a pane the message was typed into may show no agent before it is
/// taken for another program.
const NO_AGENT: Duration = Duration::from_secs(5);

/// How long an agent without hooks may rest after it took the message
/// before its turn counts as over: one shorter than a look is never seen.
const RESTS: Duration = Duration::from_secs(10);

/// How long the server may not answer: `imkr update` puts another in its
/// place.
const AWAY: Duration = Duration::from_secs(5);

/// How long the transcript has to stand still before it is read for a stop
/// by the user: an agent at work goes on writing.
const QUIET: Duration = Duration::from_secs(2);

/// How long the transcript may take to hold the end of the turn.
const WRITTEN_WITHIN: Duration = Duration::from_secs(2);

/// The most of an answer that is passed on, in bytes.
const MAX_ANSWER: usize = 256 * 1024;

/// How waiting for an answer ended; that it failed is an error.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Answered(String),
    /// The agent waits for an answer itself: its question.
    Asks(String),
}

/// How far a message is, by the session's mail.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Way {
    /// Nobody has it yet; the server keeps it and goes on trying.
    Queued,
    /// It was typed in and not taken yet, or there is no agent to say so.
    Typed,
    /// It will not arrive, and why.
    Lost(String),
    /// Its agent has it; with the turns it had ended by then, where the
    /// agent says when they end.
    Arrived(Option<u64>),
}

impl Way {
    /// How far message `seq` is by `mail`, the server's answer to
    /// `Request::Mail`. `None` when it says nothing of it: just sent, or
    /// too long ago for the log.
    ///
    /// The last word counts, as a message can go again. Overdue is no end
    /// while it is queued: it still gets there, and would come twice if it
    /// was sent again.
    fn of(mail: &Value, seq: u64) -> Option<Way> {
        if waiting(mail, seq).is_some() {
            return Some(Way::Queued);
        }
        notes(mail, seq).fold(None, |way, note| match note["what"].as_str() {
            Some("typed") => Some(Way::Typed),
            Some("taken" | "confirmed") => Some(Way::Arrived(note["turns"].as_u64())),
            Some("overdue") => Some(Way::Lost(
                note["why"].as_str().unwrap_or("it is overdue").to_owned(),
            )),
            Some("again" | "held") => Some(Way::Queued),
            _ => way,
        })
    }
}

/// What became of message `seq`, oldest first.
fn notes(mail: &Value, seq: u64) -> impl Iterator<Item = &Value> {
    let notes = mail["notes"].as_array().into_iter().flatten();
    notes.filter(move |note| note["about"].as_u64() == Some(seq))
}

/// Message `seq` in the mailbox, if it is still there.
fn waiting(mail: &Value, seq: u64) -> Option<&Value> {
    let mut waiting = mail["waiting"].as_array().into_iter().flatten();
    waiting.find(|entry| entry["seq"].as_u64() == Some(seq))
}

/// What one look at the session shows of the message and its agent.
#[derive(Clone, Debug)]
struct Look<'a> {
    way: Way,
    /// How many turns the agent has ended; `None` from an older server.
    turns: Option<u64>,
    /// Which of them ended last in a failure.
    failed_turn: Option<u64>,
    /// The state shown for it, `None` without an agent.
    state: Option<&'a str>,
}

/// What follows from a look.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Wait,
    /// The turn is over.
    Over,
    Asks,
    Failed,
    NotArrived(String),
    /// The agent is gone, with the message.
    Gone,
    /// There is no agent, and the message waits for one.
    Nobody,
    /// It went to a program that is no agent.
    NoAgent,
}

/// What was seen over the looks so far.
#[derive(Default)]
struct Watch {
    /// An agent was there.
    met: bool,
    /// Since when there is none.
    gone: Option<Instant>,
    /// Since when the turn is over.
    over: Option<Instant>,
    /// It left jobs running when the turn ended, and takes it up again
    /// after them.
    jobs: bool,
    /// It worked since the message was sent.
    worked: bool,
    /// Since when it rests with the message.
    rests: Option<Instant>,
}

impl Watch {
    fn step(&mut self, look: &Look, now: Instant) -> Step {
        let lasts = |since: &mut Option<Instant>, long: Duration| {
            now.duration_since(*since.get_or_insert(now)) >= long
        };
        if let Way::Lost(why) = &look.way {
            return Step::NotArrived(why.clone());
        }
        let Some(state) = look.state else {
            return match look.way {
                Way::Queued if lasts(&mut self.gone, GONE) => Step::Nobody,
                Way::Typed if !self.met && lasts(&mut self.gone, NO_AGENT) => Step::NoAgent,
                _ if lasts(&mut self.gone, GONE) => Step::Gone,
                _ => Step::Wait,
            };
        };
        self.met = true;
        self.gone = None;
        match (&look.way, look.turns) {
            // What it does before it has the message is about another.
            (Way::Queued, _) => {
                *self = Watch {
                    met: true,
                    ..Watch::default()
                };
                Step::Wait
            }
            (Way::Arrived(Some(before)), Some(turns)) => {
                if look.failed_turn == Some(before + 1) {
                    return Step::Failed;
                }
                self.by_turns(state, turns > *before, now)
            }
            _ => self.by_state(state, look.way != Way::Typed, now),
        }
    }

    /// The agent says when its turns end; `ended`: the one with the message
    /// has. A question or a failure after it is the next turn's, unless
    /// the agent took this one up again after its jobs.
    fn by_turns(&mut self, state: &str, ended: bool, now: Instant) -> Step {
        match state {
            "blocked" if !ended || self.jobs => return Step::Asks,
            "failed" if !ended || self.jobs => return Step::Failed,
            _ if !ended => return Step::Wait,
            _ => {}
        }
        let over = now.duration_since(*self.over.get_or_insert(now));
        match state {
            "background" => {
                self.jobs = true;
                Step::Wait
            }
            "working" if self.jobs || over < NEXT_TURN => Step::Wait,
            _ if over < SETTLES => Step::Wait,
            _ => Step::Over,
        }
    }

    /// All there is to go by is its state; `arrived`: it has the message.
    fn by_state(&mut self, state: &str, arrived: bool, now: Instant) -> Step {
        match state {
            "working" | "background" => {
                self.worked = true;
                self.rests = None;
                Step::Wait
            }
            "blocked" if self.worked || arrived => Step::Asks,
            "failed" if self.worked => Step::Failed,
            _ if self.worked => Step::Over,
            _ if arrived => {
                let rests = now.duration_since(*self.rests.get_or_insert(now));
                if rests >= RESTS {
                    Step::Over
                } else {
                    Step::Wait
                }
            }
            _ => Step::Wait,
        }
    }
}

/// Waits for the answer to the message the server at `socket` gave the
/// receipt `reply` for, sent to `pane` at `since` (milliseconds since 1970)
/// or later.
///
/// # Errors
///
/// When there will be none: the message did not arrive, the agent failed,
/// was stopped or ended, or `ANSWER_WITHIN` is over.
pub fn answer(socket: &Path, pane: PaneId, reply: &Value, since: u64) -> Result<Outcome> {
    let seq = reply["seq"].as_u64().unwrap_or_default();
    let mut message = Message {
        delivered: reply["delivered"].as_str().unwrap_or_default(),
        since,
        read: None,
    };
    let mut server = reply["server"].as_u64();
    let start = Instant::now();
    let mut watch = Watch::default();
    let mut way = Way::Typed;
    let mut warned = false;
    while start.elapsed() < ANSWER_WITHIN {
        let (mail, entry) = look(socket, pane)?;
        let answers = mail["server"].as_u64();
        if server.is_some() && answers != server {
            // Its numbers begin anew: only what it sends again is ours.
            if !notes(&mail, seq).any(|note| note["what"] == "again") {
                bail!(
                    "imkr's server there was started again while the agent had the message: its \
                     turn was cut off. `imkr read {pane}` shows it"
                );
            }
            server = answers;
        }
        way = Way::of(&mail, seq).unwrap_or(way);
        if way == Way::Queued && !warned && notes(&mail, seq).any(|n| n["what"] == "overdue") {
            eprintln!(
                "still queued ({}): waiting on, do not send it again",
                why(&mail, seq)
            );
            warned = true;
        }
        let step = watch.step(
            &Look {
                way: way.clone(),
                turns: entry["turns"].as_u64(),
                failed_turn: entry["failed_turn"].as_u64(),
                state: entry["state"].as_str(),
            },
            Instant::now(),
        );
        match step {
            Step::Wait => {
                if matches!(way, Way::Arrived(_)) && message.was_stopped(&entry) {
                    bail!("the user stopped the agent in pane {pane} while it worked on it");
                }
                std::thread::sleep(LOOK_EVERY);
            }
            Step::Over => {
                let text = message.answer(socket, pane, &entry)?;
                return Ok(Outcome::Answered(cleaned(&text)));
            }
            Step::NoAgent => return Ok(Outcome::Answered(cleaned(&screen(socket, pane)?))),
            Step::Asks => {
                let question = entry["tail"].as_str().unwrap_or("it asks something");
                return Ok(Outcome::Asks(cleaned(question)));
            }
            Step::Failed => bail!(
                "the agent in pane {pane} stopped: {}",
                entry["failure"].as_str().unwrap_or("error")
            ),
            Step::NotArrived(why) => bail!("NOT arrived at pane {pane}: {why}"),
            Step::Gone => bail!("the agent in pane {pane} ended without an answer"),
            Step::Nobody => bail!(
                "no agent in pane {pane}: the message waits there for one, do not send it again"
            ),
        }
    }
    let minutes = ANSWER_WITHIN.as_secs() / 60;
    if way == Way::Queued {
        let (mail, _) = look(socket, pane)?;
        bail!(
            "still queued for pane {pane} after {minutes} minutes ({}): it goes there as soon as \
             it can, do not send it again",
            why(&mail, seq)
        );
    }
    bail!("pane {pane} did not finish within {minutes} minutes")
}

/// Why message `seq` waits.
fn why(mail: &Value, seq: u64) -> &str {
    let entry = waiting(mail, seq);
    let why = entry.and_then(|entry| entry["why"].as_str());
    why.unwrap_or("its agent has not come for it")
}

/// What the server says of the mail for `pane`, and what it lists of it.
fn look(socket: &Path, pane: PaneId) -> Result<(Value, Value)> {
    let who = Some(pane.to_string());
    let mail = ask(socket, || Request::Mail { who: who.clone() })?;
    let panes = ask(socket, || Request::List)?;
    let entry = panes
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["pane"].as_u64() == Some(pane as u64))
        .with_context(|| format!("pane {pane} was closed"))?;
    Ok((mail, entry.clone()))
}

/// The server's answer, waited for while it is being replaced. What it
/// refuses, as the pane is closed, holds at once.
fn ask(socket: &Path, request: impl Fn() -> Request) -> Result<Value> {
    let start = Instant::now();
    loop {
        match client::request_at(socket, request()) {
            Err(e) if !unanswered(&e) => return Err(e),
            Err(_) if start.elapsed() < AWAY => std::thread::sleep(LOOK_EVERY),
            answer => {
                return answer.context(
                    "imkr's server there went away while waiting; what had not arrived goes to \
                     the agent once it is started again",
                );
            }
        }
    }
}

/// Whether `e` is a connection that failed: broken off, or none at all, as
/// between a crash and the start after it.
fn unanswered(e: &anyhow::Error) -> bool {
    client::cut_off(e) || e.is::<std::io::Error>()
}

/// The message waited for, to find it in the conversation of its agent.
struct Message<'a> {
    /// As the agent was given it.
    delivered: &'a str,
    /// When it was sent, or a little before; milliseconds since 1970.
    since: u64,
    /// How long the transcript was when it was looked at last, since when,
    /// and whether it has been read since.
    read: Option<(u64, Instant, bool)>,
}

impl Message<'_> {
    /// Whether the user stopped the turn (Esc), which no hook tells. The
    /// transcript of the agent listed as `entry` says it; it is read once
    /// each time it has been `QUIET`, as it can be long.
    fn was_stopped(&mut self, entry: &Value) -> bool {
        let Some(path) = entry["transcript"].as_str().map(Path::new) else {
            return false;
        };
        let Ok(length) = std::fs::metadata(path).map(|meta| meta.len()) else {
            return false;
        };
        let now = Instant::now();
        let (since, read) = match self.read {
            Some((seen, since, read)) if seen == length => (since, read),
            _ => (now, false),
        };
        let due = !read && now.duration_since(since) >= QUIET;
        self.read = Some((length, since, read || due));
        due && Conversation::open(path).is_ok_and(|told| told.stopped(self.delivered, self.since))
    }

    /// What the agent of `pane`, listed as `entry`, answered: from its
    /// conversation, or what its screen shows where there is none.
    ///
    /// The agent says that its turn is over before the last line is
    /// written: the closing words are waited for, and the latest ones taken
    /// if they do not come.
    ///
    /// # Errors
    ///
    /// When its conversation has no answer: what the screen shows then
    /// is about something else.
    fn answer(&self, socket: &Path, pane: PaneId, entry: &Value) -> Result<String> {
        let start = Instant::now();
        let path = entry["transcript"].as_str().map(Path::new);
        while let Some(Ok(told)) = path.map(Conversation::open) {
            if told.stopped(self.delivered, self.since) {
                bail!("the user stopped the agent in pane {pane} while it worked on it");
            }
            let found = told.answer_to(self.delivered, self.since);
            let late = start.elapsed() >= WRITTEN_WITHIN;
            match found {
                Some(answer) if answer.done || late => return Ok(answer.text),
                None if late => bail!(
                    "the agent in pane {pane} ended its turn, but its conversation has no answer \
                     to the message. `imkr read {pane}` shows its screen"
                ),
                _ => std::thread::sleep(LOOK_EVERY),
            }
        }
        eprintln!("from its screen: imkr cannot read its conversation");
        let read = read(socket, pane)?;
        Ok(read["said"]
            .as_str()
            .or(read["text"].as_str())
            .unwrap_or_default()
            .to_owned())
    }
}

/// The end of the screen of `pane`.
fn screen(socket: &Path, pane: PaneId) -> Result<String> {
    let read = read(socket, pane)?;
    Ok(read["text"].as_str().unwrap_or_default().to_owned())
}

fn read(socket: &Path, pane: PaneId) -> Result<Value> {
    ask(socket, || Request::Read {
        pane,
        lines: Some(40),
        styled: false,
        as_shown: false,
    })
}

/// `text` as it may go to a terminal: another agent wrote it, so nothing in
/// it steers the terminal, and no more than `MAX_ANSWER` of it. A tab stays,
/// unlike in `plain::lines`: a script may read a table.
fn cleaned(text: &str) -> String {
    let mut clean: String = text
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
        .collect();
    if clean.len() > MAX_ANSWER {
        clean.truncate(clean.floor_char_boundary(MAX_ANSWER));
        clean.push_str("… [cut off]");
    }
    clean.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Goes through `looks`, each at its millisecond, and says what the
    /// last one led to; all before it have to wait.
    fn watched(looks: &[(u64, Way, Option<u64>, Option<&str>)]) -> Step {
        failing(looks, None)
    }

    /// `watched`, with the agent's turn number `failed` ended in a failure.
    fn failing(looks: &[(u64, Way, Option<u64>, Option<&str>)], failed: Option<u64>) -> Step {
        let start = Instant::now();
        let mut watch = Watch::default();
        let mut step = Step::Wait;
        for (at, way, turns, state) in looks {
            assert_eq!(step, Step::Wait, "over before {at} ms");
            let look = Look {
                way: way.clone(),
                turns: *turns,
                failed_turn: failed.filter(|failed| turns.is_some_and(|turns| turns >= *failed)),
                state: *state,
            };
            step = watch.step(&look, start + Duration::from_millis(*at));
        }
        step
    }

    const HAS_IT: Way = Way::Arrived(Some(3));

    #[test]
    fn a_turn_that_was_over_before_anybody_looked_is_seen() {
        let step = watched(&[
            (0, HAS_IT, Some(4), Some("done")),
            (1000, HAS_IT, Some(4), Some("done")),
        ]);
        assert_eq!(step, Step::Over);
    }

    #[test]
    fn the_end_of_the_turn_before_is_no_answer() {
        let step = watched(&[
            (0, Way::Queued, Some(2), Some("working")),
            // That turn ends, and its hook fetches the message with it: the
            // agent goes on without a word, shown as done.
            (300, HAS_IT, Some(3), Some("done")),
            (60_000, HAS_IT, Some(3), Some("done")),
            (90_000, HAS_IT, Some(4), Some("done")),
            (91_000, HAS_IT, Some(4), Some("done")),
        ]);
        assert_eq!(step, Step::Over);
    }

    #[test]
    fn an_agent_with_jobs_left_is_waited_for_until_it_took_up_its_turn_again() {
        let step = watched(&[
            (0, HAS_IT, Some(4), Some("done")),
            (300, HAS_IT, Some(4), Some("background")),
            (60_000, HAS_IT, Some(4), Some("working")),
            (90_000, HAS_IT, Some(5), Some("done")),
        ]);
        assert_eq!(step, Step::Over);
    }

    #[test]
    fn an_agent_that_goes_on_with_another_message_has_answered() {
        let step = watched(&[
            (0, HAS_IT, Some(4), Some("working")),
            (3000, HAS_IT, Some(4), Some("working")),
        ]);
        assert_eq!(step, Step::Over);
    }

    #[test]
    fn a_question_a_failure_and_a_lost_message_end_the_wait() {
        let working = (0, HAS_IT, Some(3), Some("working"));
        let then = |way, state| watched(&[working.clone(), (300, way, Some(3), state)]);
        assert_eq!(then(HAS_IT, Some("blocked")), Step::Asks);
        assert_eq!(then(HAS_IT, Some("failed")), Step::Failed);
        let late = Way::Lost("lost".into());
        assert_eq!(then(late, Some("idle")), Step::NotArrived("lost".into()));
        // A question from before the message is not about it.
        let asked = [(0, Way::Queued, Some(3), Some("blocked"))];
        assert_eq!(watched(&asked), Step::Wait);
    }

    #[test]
    fn what_comes_in_the_next_turn_is_not_about_this_message() {
        let next = |state, turns| {
            [
                (0, HAS_IT, Some(3), Some("working")),
                (300, HAS_IT, Some(turns), Some(state)),
                (1300, HAS_IT, Some(turns), Some(state)),
            ]
        };
        assert_eq!(watched(&next("blocked", 4)), Step::Over);
        assert_eq!(watched(&next("failed", 4)), Step::Over);
        assert_eq!(failing(&next("failed", 5), Some(5)), Step::Over);
        // Its own failure is, also when the next turn has begun.
        for state in ["failed", "working"] {
            assert_eq!(failing(&next(state, 4)[..2], Some(4)), Step::Failed);
        }
        // Taken up again after its jobs, it is still this message's turn.
        let jobs = (300, HAS_IT, Some(4), Some("background"));
        let asks = (9000, HAS_IT, Some(4), Some("blocked"));
        assert_eq!(watched(&[jobs, asks]), Step::Asks);
    }

    #[test]
    fn a_message_still_waiting_is_not_answered_by_a_shell() {
        let shell = |at| (at, Way::Queued, Some(0), None);
        assert_eq!(watched(&[shell(0), shell(29_000)]), Step::Wait);
        assert_eq!(watched(&[shell(0), shell(30_000)]), Step::Nobody);
    }

    #[test]
    fn an_agent_may_be_gone_for_a_moment_only() {
        let there = (0, HAS_IT, Some(3), Some("working"));
        let gone = |at| (at, HAS_IT, Some(3), None);
        assert_eq!(
            watched(&[there.clone(), gone(1000), gone(30_000)]),
            Step::Wait
        );
        assert_eq!(watched(&[there, gone(1000), gone(31_000)]), Step::Gone);
        // Another program took it: nothing to wait for.
        let program = |at| (at, Way::Typed, Some(0), None);
        assert_eq!(watched(&[program(0), program(5000)]), Step::NoAgent);
    }

    #[test]
    fn without_hooks_the_state_has_to_do() {
        let look = |at, way, state| (at, way, None, Some(state));
        let has_it = Way::Arrived(None);
        let worked = [
            look(0, Way::Typed, "idle"),
            look(300, Way::Typed, "working"),
            look(600, Way::Typed, "idle"),
        ];
        assert_eq!(watched(&worked), Step::Over);
        // It worked on something else, the message was still to come.
        let before = [
            look(0, Way::Queued, "working"),
            look(300, Way::Queued, "idle"),
            look(600, Way::Typed, "idle"),
        ];
        assert_eq!(watched(&before), Step::Wait);
        // Its turn was too short to be seen.
        let fast = [
            look(0, has_it.clone(), "idle"),
            look(9000, has_it.clone(), "idle"),
        ];
        assert_eq!(watched(&fast), Step::Wait);
        let rested = [
            look(0, has_it.clone(), "idle"),
            look(10_000, has_it, "idle"),
        ];
        assert_eq!(watched(&rested), Step::Over);
    }

    #[test]
    fn the_last_word_on_a_message_counts() {
        let note = |what: &str| json!({"about": 7, "what": what, "turns": 2, "why": "late"});
        let way = |notes: &[Value]| Way::of(&json!({"notes": notes, "waiting": []}), 7);
        let other = json!({"about": 8, "what": "overdue"});
        assert_eq!(way(&[note("typed"), other]), Some(Way::Typed));
        assert_eq!(
            way(&[note("typed"), note("confirmed")]),
            Some(Way::Arrived(Some(2)))
        );
        // Its agent ended before it acted on it.
        assert_eq!(way(&[note("taken"), note("again")]), Some(Way::Queued));
        assert_eq!(way(&[note("overdue")]), Some(Way::Lost("late".into())));
        assert_eq!(
            way(&[note("overdue"), note("taken")]),
            Some(Way::Arrived(Some(2)))
        );
        // The log has moved on: what was known before holds.
        assert_eq!(way(&[]), None);
    }

    #[test]
    fn overdue_is_no_end_while_it_is_queued() {
        let mail = json!({
            "notes": [{"about": 7, "what": "overdue", "why": "its agent has not come for it"}],
            "waiting": [{"seq": 7, "why": "you are typing"}],
        });
        assert_eq!(Way::of(&mail, 7), Some(Way::Queued));
        assert_eq!(why(&mail, 7), "you are typing");
    }

    #[test]
    fn a_clear_answer_is_not_asked_for_again() {
        use crate::protocol::{ClientMsg, ServerMsg};
        let socket = crate::testdir::root().join("wait-refused.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || {
            // Dropped once, as by a server that is replaced.
            drop(listener.accept().unwrap());
            for asked in listener.incoming() {
                let mut asked = asked.unwrap();
                ClientMsg::read_from(&mut asked).unwrap();
                let closed = ServerMsg::Reply(Err("no pane 3".into()));
                closed.write_to(&mut asked).unwrap();
            }
        });
        let start = Instant::now();
        let error = ask(&socket, || Request::List).unwrap_err();
        assert_eq!(format!("{error:#}"), "no pane 3");
        assert!(start.elapsed() < AWAY);
        // Nobody there may be the moment before it is started again.
        let nobody = socket.with_extension("none");
        assert!(unanswered(
            &client::request_at(&nobody, Request::List).unwrap_err()
        ));
    }

    #[test]
    fn an_answer_cannot_steer_the_terminal() {
        assert_eq!(cleaned("a\x1b[2J\tb\r\nc\u{9b}1m\n\n"), "a[2J\tb\nc1m");
        let long = cleaned(&"ä".repeat(MAX_ANSWER));
        assert!(long.len() < MAX_ANSWER + 32 && long.ends_with("[cut off]"));
    }
}
