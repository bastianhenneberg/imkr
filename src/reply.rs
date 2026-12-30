//! The keeper's answers to the user's questions: the user asks
//! the keeper something in the conversation ("can Volker export now?"),
//! the keeper answers there and puts the gist here too, A1, A2 … per
//! session, so it does not scroll away. The bottom pane of the keeper's
//! window shows them, the latest first (`imkr answer ls --follow`); Tab
//! there switches to the user's answers to the keeper's questions.
//!
//! A file per session, `<state>/answers/<session>.json`, under a lock, of
//! its own and not in the question board: an older imkr writing the board
//! would drop a field it does not know.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::heard::Exchange;
use crate::plain;

/// One answer of the keeper.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    /// The number after the A: never given twice in a session.
    pub id: u32,
    /// The user's question, cut short in the keeper's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// The keeper's answer, its gist.
    pub text: String,
    /// Seconds since 1970.
    pub at: u64,
    /// Taken from the conversation (`heard`): the message it answers, so
    /// it is kept once. `None` for one the keeper put here itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Taken back: mistyped or no longer true. Kept, like every question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_at: Option<u64>,
}

/// All answers of a session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Replies {
    /// The number the next answer gets.
    #[serde(default)]
    pub next: u32,
    #[serde(default)]
    pub replies: Vec<Reply>,
}

impl Replies {
    /// Adds an answer and returns its number.
    pub fn add(&mut self, mut reply: Reply) -> u32 {
        let id = self
            .next
            .max(self.replies.iter().map(|r| r.id).max().unwrap_or(0) + 1)
            .max(1);
        self.next = id + 1;
        reply.id = id;
        reply.question = reply.question.map(|text| plain::line(&text));
        reply.text = plain::lines(&reply.text);
        reply.dropped_at = None;
        self.replies.push(reply);
        id
    }

    /// Takes answer `id` back.
    pub fn drop(&mut self, id: u32, at: u64) -> Result<()> {
        let reply = self
            .replies
            .iter_mut()
            .find(|r| r.id == id)
            .with_context(|| format!("there is no A{id}"))?;
        reply.dropped_at = Some(at);
        Ok(())
    }

    /// Whether `exchange` is here already, word for word.
    fn has(&self, exchange: &Exchange) -> bool {
        self.replies
            .iter()
            .any(|r| r.key.as_ref() == Some(&exchange.key) && r.text == exchange.answer)
    }

    /// Keeps `exchange`: a new answer, or the longer text of one whose
    /// turn went on.
    pub fn keep(&mut self, exchange: Exchange) {
        let known = |r: &&mut Reply| r.key.as_ref() == Some(&exchange.key);
        if let Some(reply) = self.replies.iter_mut().find(known) {
            reply.question = Some(exchange.question);
            reply.text = exchange.answer;
            reply.at = exchange.at;
            return;
        }
        self.add(Reply {
            question: Some(exchange.question),
            text: exchange.answer,
            at: exchange.at,
            key: Some(exchange.key),
            ..Reply::default()
        });
    }

    /// The answers that stand, the latest first; with `all` the dropped
    /// ones too.
    pub fn shown(&self, all: bool) -> Vec<&Reply> {
        let mut shown: Vec<&Reply> = self
            .replies
            .iter()
            .filter(|r| all || r.dropped_at.is_none())
            .collect();
        shown.sort_by_key(|r| std::cmp::Reverse((r.at, r.id)));
        shown
    }
}

/// `A7`, `a7` or `7`.
pub fn parse_id(word: &str) -> Result<u32> {
    let digits = word
        .strip_prefix('A')
        .or_else(|| word.strip_prefix('a'))
        .unwrap_or(word);
    digits
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .with_context(|| format!("{word:?} is no answer number, like A3"))
}

/// The answers file of `session`.
pub fn path(session: &str) -> Result<PathBuf> {
    Ok(path_in(&crate::persist::state_dir()?, session))
}

/// The answers file of `session` in the state dir `dir`.
pub fn path_in(dir: &Path, session: &str) -> PathBuf {
    dir.join("answers").join(format!("{session}.json"))
}

/// The answers in `file`; none when there is no file yet.
pub fn read(file: &Path) -> Result<Replies> {
    crate::question::load(file, "answer list")
}

fn change<T>(file: &Path, f: impl FnOnce(&mut Replies) -> Result<T>) -> Result<T> {
    crate::question::locked(file, "answer list", f)
}

/// Keeps in `file` what the keeper said to the user in the conversation
/// `transcript`. Nothing is written when nothing is new: this runs at
/// the end of every turn, most of them a bee's.
pub fn keep_heard(file: &Path, transcript: &Path) -> Result<()> {
    let heard = crate::heard::read(transcript);
    let kept = read(file)?;
    if heard.iter().all(|exchange| kept.has(exchange)) {
        return Ok(());
    }
    change(file, |replies| {
        for exchange in heard {
            replies.keep(exchange);
        }
        Ok(())
    })
}

/// What the keeper reads when the user answers `reply` with `text`: which
/// answer it is about, by number and the question's beginning.
pub fn follow_up_note(reply: &Reply, text: &str) -> String {
    let about = match &reply.question {
        Some(question) => format!(" (\"{}\")", crate::question::one_line(question, 80)),
        None => String::new(),
    };
    format!("About your answer A{}{about}: {text}", reply.id)
}

/// The user on `device` answers the keeper's answer `id` in `file` with
/// `text`: `tell` hands the keeper the note.
pub fn follow_up(
    file: &Path,
    id: u32,
    text: &str,
    tell: impl FnOnce(String) -> Result<()>,
) -> Result<()> {
    let text = text.trim();
    if text.is_empty() {
        bail!("a reply needs its text");
    }
    let replies = read(file)?;
    let reply = replies
        .replies
        .iter()
        .find(|r| r.id == id)
        .with_context(|| format!("there is no A{id}"))?;
    tell(follow_up_note(reply, text))
}

/// The heading over `n` answers of the keeper in `session`, `last` of
/// them shown (all with `None`).
pub fn head(n: usize, session: &str, last: Option<usize>) -> String {
    use crate::question::LAST_ANSWERS;
    match (n, last) {
        (0, _) => format!("keeper answers of {session}: none yet"),
        (n, Some(last)) if n > last => {
            format!("keeper answers of {session}: {n}, last {last} · a: all")
        }
        (n, Some(_)) => format!("keeper answers of {session}: {n}"),
        (n, None) => format!("keeper answers of {session}: {n}, all · a: last {LAST_ANSWERS}"),
    }
}

/// The lines that show the answers `width` wide, the latest first:
/// number, time and the question on one line, then the answer whole.
pub fn lines(replies: &Replies, session: &str, width: usize) -> Vec<String> {
    use crate::question::{one_line, wrap};
    let width = width.max(20);
    let shown = replies.shown(false);
    let mut out = wrap(&head(shown.len(), session, None), width, "");
    for reply in shown {
        let mut head = format!("A{}", reply.id);
        if let Some(at) = crate::protocol::chrono_like(reply.at) {
            let _ = write!(head, " {at}");
        }
        let room = width.saturating_sub(head.chars().count() + 1);
        match &reply.question {
            Some(q) if room >= 8 => out.push(format!("{head} {}", one_line(q, room))),
            _ => out.push(head),
        }
        out.extend(wrap(&format!("→ {}", reply.text), width, "  "));
    }
    out
}

const USAGE: &str = "usage: imkr answer add --q QUESTION [--stdin | ANSWER]
       imkr answer add --stdin        first line the question, the rest the answer
       imkr answer drop A7
       imkr answer reply A7 [--by WHERE] [--stdin | TEXT]   tells the keeper
       imkr answer show A7            whole, in a dialog on a terminal
       imkr answer ls [--all] [--json] [--follow]
  the keeper's answers to the user's questions, A1, A2 … per session (alias
  antwort); the bottom pane of the keeper's window shows them, Tab there the
  user's answers to the keeper's questions; -s picks another session";

/// `imkr answer …` (alias `antwort`).
pub fn cli(args: &[String]) -> Result<()> {
    let session = crate::protocol::session_name();
    let file = path(&session)?;
    let mut rest = args.to_vec();
    if rest.is_empty() || rest.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let sub = rest.remove(0);
    let now = crate::persist::now();
    match sub.as_str() {
        "add" | "new" | "neu" => {
            let question = crate::cli::take_value(&mut rest, "--q")?
                .or(crate::cli::take_value(&mut rest, "--question")?);
            let stdin = crate::cli::take_flag(&mut rest, "--stdin");
            if let Some(option) = rest.iter().find(|w| w.starts_with("--")) {
                bail!("unknown option {option}\n{USAGE}");
            }
            let input = if stdin {
                if !rest.is_empty() {
                    bail!("--stdin or text, not both");
                }
                std::io::read_to_string(std::io::stdin())?
            } else {
                rest.join(" ")
            };
            let (question, text) = split_input(question, &input, stdin)?;
            let id = change(&file, |replies| {
                Ok(replies.add(Reply {
                    question,
                    text,
                    at: now,
                    ..Reply::default()
                }))
            })?;
            println!("A{id}");
        }
        "drop" | "rm" | "weg" => {
            let [id] = rest.as_slice() else {
                bail!(USAGE);
            };
            let id = parse_id(id)?;
            change(&file, |replies| replies.drop(id, now))?;
            println!("A{id} dropped");
        }
        "reply" | "re" => {
            crate::cli::refuse_as_the_user("`imkr answer reply`")?;
            let by = crate::cli::take_value(&mut rest, "--by")?
                .unwrap_or_else(crate::protocol::machine_name);
            let stdin = crate::cli::take_flag(&mut rest, "--stdin");
            if rest.is_empty() || (stdin && rest.len() > 1) {
                bail!(USAGE);
            }
            let id = parse_id(&rest.remove(0))?;
            let text = if stdin {
                std::io::read_to_string(std::io::stdin())?
            } else {
                rest.join(" ")
            };
            follow_up(&file, id, &text, |note| {
                crate::question::send_to_keeper(&session, note, crate::heard::user_on(&by))
            })?;
            println!("the keeper was told");
        }
        "ls" | "list" => {
            let all = crate::cli::take_flag(&mut rest, "--all");
            let json = crate::cli::take_flag(&mut rest, "--json");
            let follow = crate::cli::take_flag(&mut rest, "--follow")
                || crate::cli::take_flag(&mut rest, "-f");
            if !rest.is_empty() {
                bail!(USAGE);
            }
            if follow {
                return crate::board::follow_answers(&session, crate::board::Tab::Keeper);
            }
            let replies = read(&file)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&replies.shown(all))?);
            } else if all {
                for reply in replies.shown(true) {
                    let gone = if reply.dropped_at.is_some() {
                        " ✗"
                    } else {
                        ""
                    };
                    let at = crate::protocol::chrono_like(reply.at).unwrap_or_default();
                    plain::print_row!(
                        "A{}{gone} {at} {}",
                        reply.id,
                        reply.question.as_deref().unwrap_or("")
                    );
                    println!("  → {}", plain::lines(&reply.text));
                }
            } else {
                for line in lines(&replies, &session, 100) {
                    println!("{line}");
                }
            }
        }
        "show" | "open" | "zeigen" => {
            let [id] = rest.as_slice() else {
                bail!(USAGE);
            };
            crate::dialog::show(&session, crate::board::Item::Answer(parse_id(id)?))?;
        }
        _ => bail!(USAGE),
    }
    Ok(())
}

/// The question and the answer from what was given: `--q` names the
/// question and everything else is the answer; without it, stdin's first
/// line is the question and the rest the answer. An answer without a
/// question is fine only when it is all there is.
fn split_input(
    question: Option<String>,
    input: &str,
    stdin: bool,
) -> Result<(Option<String>, String)> {
    let input = input.trim();
    let (question, text) = match question {
        Some(q) => (Some(q.trim().to_owned()), input.to_owned()),
        None if stdin => match input.split_once('\n') {
            Some((q, rest)) if !rest.trim().is_empty() => {
                (Some(q.trim().to_owned()), rest.trim().to_owned())
            }
            _ => (None, input.to_owned()),
        },
        None => (None, input.to_owned()),
    };
    if text.is_empty() {
        bail!("an answer needs its text\n{USAGE}");
    }
    Ok((question.filter(|q| !q.is_empty()), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(question: &str, text: &str, at: u64) -> Reply {
        Reply {
            question: Some(question.to_owned()),
            text: text.to_owned(),
            at,
            ..Reply::default()
        }
    }

    #[test]
    fn numbers_count_on_and_dropped_answers_leave_the_pane_but_stay() {
        let mut replies = Replies::default();
        assert_eq!(replies.add(reply("q1", "a1", 10)), 1);
        assert_eq!(replies.add(reply("q2", "a2", 20)), 2);
        replies.drop(1, 30).unwrap();
        assert_eq!(replies.add(reply("q3", "a3", 40)), 3);
        let shown: Vec<u32> = replies.shown(false).iter().map(|r| r.id).collect();
        assert_eq!(shown, [3, 2]);
        assert_eq!(replies.shown(true).len(), 3);
        assert!(replies.drop(9, 50).is_err());
    }

    #[test]
    fn what_was_heard_is_kept_once_and_grows_with_its_turn() {
        let heard = |key: &str, answer: &str| Exchange {
            key: key.to_owned(),
            question: "q".to_owned(),
            answer: answer.to_owned(),
            asked_at: 1,
            at: 2,
        };
        let mut replies = Replies::default();
        replies.add(reply("by hand", "a", 1));
        replies.keep(heard("m1", "half"));
        assert!(replies.has(&heard("m1", "half")));
        assert!(!replies.has(&heard("m1", "half and more")));
        replies.keep(heard("m1", "half and more"));
        replies.keep(heard("m2", "other"));
        let texts: Vec<_> = replies
            .replies
            .iter()
            .map(|r| (r.id, r.text.as_str()))
            .collect();
        assert_eq!(texts, [(1, "a"), (2, "half and more"), (3, "other")]);
    }

    #[test]
    fn a_follow_up_names_the_answer_and_goes_out_word_for_word() {
        let dir = crate::testdir::root().join("reply-follow");
        let file = path_in(&dir, "keeper");
        change(&file, |r| Ok(r.add(reply("Which map?", "Leaflet.", 1)))).unwrap();
        let mut told = String::new();
        follow_up(&file, 1, " Take \"it\". ", |note| {
            told = note;
            Ok(())
        })
        .unwrap();
        assert_eq!(told, "About your answer A1 (\"Which map?\"): Take \"it\".");
        assert!(follow_up(&file, 2, "x", |_| Ok(())).is_err(), "no A2");
        assert!(follow_up(&file, 1, " ", |_| Ok(())).is_err(), "no words");
    }

    #[test]
    fn stdin_brings_the_question_in_its_first_line_and_quotes_survive() {
        let (q, a) = split_input(
            None,
            "Kann \"Volker\" exportieren?\nJa, seit 's gestern.\n",
            true,
        )
        .unwrap();
        assert_eq!(q.as_deref(), Some("Kann \"Volker\" exportieren?"));
        assert_eq!(a, "Ja, seit 's gestern.");
        let (q, a) = split_input(Some("wie weit?".into()), "zwei\nZeilen", true).unwrap();
        assert_eq!(q.as_deref(), Some("wie weit?"));
        assert_eq!(a, "zwei\nZeilen");
        let (q, a) = split_input(None, "nur eine Zeile", true).unwrap();
        assert_eq!((q, a.as_str()), (None, "nur eine Zeile"));
        assert!(split_input(Some("q".into()), "  ", false).is_err());
    }

    #[test]
    fn the_list_shows_the_latest_first_and_a_long_answer_whole() {
        let mut replies = Replies::default();
        replies.add(reply("Kann Volker jetzt exportieren?", "Ja.", 100));
        replies.add(reply("wie weit sind wir?", &"wort ".repeat(60), 200));
        let lines = lines(&replies, "s", 30);
        assert!(lines[0].starts_with("keeper answers of s: 2"), "{lines:?}");
        let first = lines.iter().position(|l| l.starts_with("A2 ")).unwrap();
        let a1 = lines.iter().position(|l| l.starts_with("A1 ")).unwrap();
        assert!(first < a1, "{lines:?}");
        let words: usize = lines[first + 1..a1]
            .iter()
            .map(|l| l.matches("wort").count())
            .sum();
        assert_eq!(words, 60, "nothing cut: {lines:?}");
        assert!(lines.iter().all(|l| l.chars().count() <= 30), "{lines:?}");
    }

    #[test]
    fn the_head_says_when_only_the_last_are_shown() {
        let mut replies = Replies::default();
        for i in 0..12 {
            replies.add(reply("q", "a", i));
        }
        assert_eq!(
            head(replies.shown(false).len(), "s", Some(10)),
            "keeper answers of s: 12, last 10 · a: all"
        );
        assert_eq!(head(0, "s", Some(10)), "keeper answers of s: none yet");
    }

    #[test]
    fn an_answer_steers_no_terminal() {
        let mut replies = Replies::default();
        replies.add(Reply {
            question: Some("why\u{1b}[2J?\nnow".into()),
            text: "so\u{7}\nthat".into(),
            ..Reply::default()
        });
        let reply = &replies.replies[0];
        assert_eq!(reply.question.as_deref(), Some("why[2J? now"));
        assert_eq!(reply.text, "so\nthat");
    }
}
