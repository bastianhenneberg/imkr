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

/// How long a pane may be without an agent before it is taken for one that
/// never had one, a shell.
const NO_AGENT: Duration = Duration::from_secs(5);

/// How long an agent without hooks may rest after it took the message
/// before its turn counts as over: one shorter than a look is never seen.
const RESTS: Duration = Duration::from_secs(10);

/// How long the server may not answer: `imkr update` puts another in its
/// place.
const AWAY: Duration = Duration::from_secs(5);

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

/// How far a message is, by the session's message log.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Way {
    /// It waits, or was typed in and not taken.
    Open,
    /// It has not arrived, and why.
    Overdue(String),
    /// Its agent has it; with the turns it had ended by then, where the
    /// agent says when they end.
    Arrived(Option<u64>),
}

impl Way {
    /// How far message `seq` is by `notes`; the last word counts, as a
    /// message can go again.
    fn of(notes: &[Value], seq: u64) -> Way {
        let about = notes.iter().filter(|n| n["about"].as_u64() == Some(seq));
        about.fold(Way::Open, |way, note| match note["what"].as_str() {
            Some("taken" | "confirmed") => Way::Arrived(note["turns"].as_u64()),
            Some("overdue") => {
                Way::Overdue(note["why"].as_str().unwrap_or("it is overdue").to_owned())
            }
            Some("again") => Way::Open,
            _ => way,
        })
    }
}

/// What one look at the session shows of the message and its agent.
#[derive(Clone, Debug)]
struct Look<'a> {
    way: Way,
    /// How many turns the agent has ended; `None` from an older server.
    turns: Option<u64>,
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
    /// The agent is gone.
    Gone,
    /// There never was an agent.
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
        if let Way::Overdue(why) = &look.way {
            return Step::NotArrived(why.clone());
        }
        let Some(state) = look.state else {
            return match self.met {
                true if lasts(&mut self.gone, GONE) => Step::Gone,
                false if lasts(&mut self.gone, NO_AGENT) => Step::NoAgent,
                _ => Step::Wait,
            };
        };
        self.met = true;
        self.gone = None;
        match (&look.way, look.turns) {
            (Way::Arrived(Some(before)), Some(turns)) => self.by_turns(state, turns > *before, now),
            _ => self.by_state(state, look.way != Way::Open, now),
        }
    }

    /// The agent says when its turns end; `ended`: the one with the message
    /// has.
    fn by_turns(&mut self, state: &str, ended: bool, now: Instant) -> Step {
        match state {
            "blocked" => return Step::Asks,
            "failed" => return Step::Failed,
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
/// When there will be none: the message did not arrive, the agent failed or
/// ended, or `ANSWER_WITHIN` is over.
pub fn answer(socket: &Path, pane: PaneId, reply: &Value, since: u64) -> Result<Outcome> {
    let seq = reply["seq"].as_u64().unwrap_or_default();
    let start = Instant::now();
    let mut watch = Watch::default();
    while start.elapsed() < ANSWER_WITHIN {
        let (way, entry) = look(socket, pane, seq)?;
        let step = watch.step(
            &Look {
                way,
                turns: entry["turns"].as_u64(),
                state: entry["state"].as_str(),
            },
            Instant::now(),
        );
        match step {
            Step::Wait => std::thread::sleep(LOOK_EVERY),
            Step::Over => {
                let delivered = reply["delivered"].as_str().unwrap_or_default();
                let text = words(socket, pane, &entry, delivered, since)?;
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
        }
    }
    bail!(
        "pane {pane} did not finish within {} minutes",
        ANSWER_WITHIN.as_secs() / 60
    )
}

/// How far message `seq` is, and what the server lists of `pane`.
fn look(socket: &Path, pane: PaneId, seq: u64) -> Result<(Way, Value)> {
    let who = Some(pane.to_string());
    let mail = ask(socket, || Request::Mail { who: who.clone() })?;
    let panes = ask(socket, || Request::List)?;
    let entry = panes
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["pane"].as_u64() == Some(pane as u64))
        .with_context(|| format!("pane {pane} was closed"))?;
    let notes = mail["notes"].as_array().map_or(&[][..], Vec::as_slice);
    Ok((Way::of(notes, seq), entry.clone()))
}

/// The server's answer, waited for while it is being replaced.
fn ask(socket: &Path, request: impl Fn() -> Request) -> Result<Value> {
    let start = Instant::now();
    loop {
        match client::request_at(socket, request()) {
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

/// What the agent of `pane`, listed as `entry`, said to the message
/// `delivered`: from its conversation, else what its screen shows.
fn words(
    socket: &Path,
    pane: PaneId,
    entry: &Value,
    delivered: &str,
    since: u64,
) -> Result<String> {
    if let Some(transcript) = entry["transcript"].as_str()
        && let Some(answer) = conversation_answer(Path::new(transcript), delivered, since)
    {
        return Ok(answer);
    }
    eprintln!("from its screen: imkr did not find the answer in its conversation");
    let read = read(socket, pane)?;
    Ok(read["said"]
        .as_str()
        .or(read["text"].as_str())
        .unwrap_or_default()
        .to_owned())
}

/// The answer in the conversation at `transcript`. The agent says that its
/// turn is over before the last line is written: the closing words are
/// waited for, and the latest ones taken if they do not come.
fn conversation_answer(transcript: &Path, delivered: &str, since: u64) -> Option<String> {
    let start = Instant::now();
    loop {
        let found = Conversation::open(transcript)
            .ok()
            .and_then(|conversation| conversation.answer_to(delivered, since));
        match found {
            Some(answer) if answer.done => return Some(answer.text),
            found if start.elapsed() >= WRITTEN_WITHIN => return found.map(|answer| answer.text),
            _ => std::thread::sleep(LOOK_EVERY),
        }
    }
}

/// The end of the screen of `pane`.
fn screen(socket: &Path, pane: PaneId) -> Result<String> {
    let read = read(socket, pane)?;
    Ok(read["text"].as_str().unwrap_or_default().to_owned())
}

fn read(socket: &Path, pane: PaneId) -> Result<Value> {
    client::request_at(
        socket,
        Request::Read {
            pane,
            lines: Some(40),
            styled: false,
            as_shown: false,
        },
    )
}

/// `text` as it may go to a terminal: another agent wrote it, so nothing in
/// it steers the terminal, and no more than `MAX_ANSWER` of it.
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
        let start = Instant::now();
        let mut watch = Watch::default();
        let mut step = Step::Wait;
        for (at, way, turns, state) in looks {
            assert_eq!(step, Step::Wait, "over before {at} ms");
            let look = Look {
                way: way.clone(),
                turns: *turns,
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
            (0, Way::Open, Some(2), Some("working")),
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
        let late = Way::Overdue("lost".into());
        assert_eq!(then(late, Some("idle")), Step::NotArrived("lost".into()));
        // A question from before the message is not about it.
        let asked = [(0, Way::Open, Some(3), Some("blocked"))];
        assert_eq!(watched(&asked), Step::Wait);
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
        // A shell: nothing to wait for.
        let shell = |at| (at, Way::Open, Some(0), None);
        assert_eq!(watched(&[shell(0), shell(5000)]), Step::NoAgent);
    }

    #[test]
    fn without_hooks_the_state_has_to_do() {
        let look = |at, way, state| (at, way, None, Some(state));
        let has_it = Way::Arrived(None);
        let worked = [
            look(0, Way::Open, "idle"),
            look(300, Way::Open, "working"),
            look(600, Way::Open, "idle"),
        ];
        assert_eq!(watched(&worked), Step::Over);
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
        let other = json!({"about": 8, "what": "overdue"});
        assert_eq!(Way::of(&[note("typed"), other], 7), Way::Open);
        assert_eq!(
            Way::of(&[note("typed"), note("confirmed")], 7),
            Way::Arrived(Some(2))
        );
        // Its agent ended before it acted on it.
        assert_eq!(Way::of(&[note("taken"), note("again")], 7), Way::Open);
        assert_eq!(Way::of(&[note("overdue")], 7), Way::Overdue("late".into()));
        assert_eq!(
            Way::of(&[note("overdue"), note("taken")], 7),
            Way::Arrived(Some(2))
        );
    }

    #[test]
    fn an_answer_cannot_steer_the_terminal() {
        assert_eq!(cleaned("a\x1b[2J\tb\r\nc\u{9b}1m\n\n"), "a[2J\tb\nc1m");
        let long = cleaned(&"ä".repeat(MAX_ANSWER));
        assert!(long.len() < MAX_ANSWER + 32 && long.ends_with("[cut off]"));
    }
}
