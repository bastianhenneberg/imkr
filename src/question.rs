//! The question board of a session: what its keeper still has to
//! ask the user, numbered F1, F2 … per session, each with where it comes
//! from, a recommendation and, once answered, the answer word for word.
//!
//! A file per session, `<state>/questions/<session>.json`, written under a
//! lock, so the board does not depend on the agent the keeper runs —
//! Claude, Codex or one on Ollama write it the same way, with `imkr
//! question`. The sidebar shows how many are open (`?N` at the session),
//! and they open in a dialog over the window (`imkr question dialog`, Ctrl+B
//! K), so they are not lost up in its conversation, between pings and
//! answers. One board per session, never per window or pane: the panes
//! only show it (`imkr question pane`, `imkr question ls --follow`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::plain;

/// Where a question stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Open,
    Answered,
    /// Taken over by another question, or no longer needed.
    Superseded,
}

/// One question to the user.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Question {
    /// The number after the F: never given twice in a session.
    pub id: u32,
    /// The question, in a sentence.
    pub text: String,
    /// Where it comes from: a bee, a task, a bug.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// What the keeper recommends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommend: Option<String>,
    #[serde(default)]
    pub state: State,
    /// The user's answer, word for word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// Where the answer was given when the keeper did not write it in
    /// itself: the paired phone's name, or `terminal on MACHINE` for the
    /// dialog over the keeper's window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<String>,
    /// Seconds since 1970.
    pub at: u64,
    /// When it was answered or superseded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<u64>,
    /// The question that took this one over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<u32>,
    /// Other questions this one is about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<u32>,
}

/// All questions of a session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Board {
    /// The number the next question gets.
    #[serde(default)]
    pub next: u32,
    #[serde(default)]
    pub questions: Vec<Question>,
}

impl Board {
    /// The open questions, oldest first.
    pub fn open(&self) -> impl Iterator<Item = &Question> {
        self.questions.iter().filter(|q| q.state == State::Open)
    }

    /// The answered questions, the latest answer first.
    pub fn answered(&self) -> Vec<&Question> {
        let mut answered: Vec<&Question> = self
            .questions
            .iter()
            .filter(|q| q.state == State::Answered)
            .collect();
        answered.sort_by_key(|q| std::cmp::Reverse((q.closed_at.unwrap_or(0), q.id)));
        answered
    }

    /// Adds a question and returns its number.
    pub fn add(&mut self, mut question: Question) -> u32 {
        let id = self
            .next
            .max(self.questions.iter().map(|q| q.id).max().unwrap_or(0) + 1)
            .max(1);
        self.next = id + 1;
        question.id = id;
        question.text = plain::lines(&question.text);
        question.from = question.from.map(|from| plain::line(&from));
        question.recommend = question.recommend.map(|text| plain::lines(&text));
        question.state = State::Open;
        self.questions.push(question);
        id
    }

    fn get(&mut self, id: u32) -> Result<&mut Question> {
        self.questions
            .iter_mut()
            .find(|q| q.id == id)
            .with_context(|| format!("there is no F{id}"))
    }

    /// Notes the user's `answer` to question `id`, word for word. An
    /// answered question can be answered again: the user corrected it.
    pub fn answer(&mut self, id: u32, answer: &str, at: u64) -> Result<()> {
        if answer.trim().is_empty() {
            bail!("an answer needs its text");
        }
        let q = self.get(id)?;
        q.state = State::Answered;
        q.answer = Some(plain::lines(answer));
        q.answered_by = None;
        q.closed_at = Some(at);
        q.by = None;
        Ok(())
    }

    /// Answers question `id` only while it is open: an answer typed in a
    /// dialog or on the phone must not overwrite one given meanwhile
    /// elsewhere, unseen. `by` names where it was given, if not here.
    pub fn answer_open(&mut self, id: u32, answer: &str, at: u64, by: Option<&str>) -> Result<()> {
        match self.get(id)?.state {
            State::Open => {
                self.answer(id, answer, at)?;
                self.get(id)?.answered_by = by.map(plain::line);
                Ok(())
            }
            State::Answered => bail!("F{id} was answered meanwhile"),
            State::Superseded => bail!("F{id} was taken off the board meanwhile"),
        }
    }

    /// Takes question `id` off the board without an answer, taken over by
    /// question `by` if there is one.
    pub fn drop(&mut self, id: u32, by: Option<u32>, at: u64) -> Result<()> {
        if by == Some(id) {
            bail!("F{id} cannot take itself over");
        }
        if let Some(by) = by {
            self.get(by)?;
        }
        let q = self.get(id)?;
        q.state = State::Superseded;
        q.closed_at = Some(at);
        q.by = by;
        Ok(())
    }
}

/// `F12`, `f12` or `12`.
pub fn parse_id(word: &str) -> Result<u32> {
    let digits = word
        .strip_prefix('F')
        .or_else(|| word.strip_prefix('f'))
        .unwrap_or(word);
    digits
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .with_context(|| format!("{word:?} is no question number, like F3"))
}

/// The board file of `session`.
pub fn path(session: &str) -> Result<PathBuf> {
    Ok(path_in(&crate::persist::state_dir()?, session))
}

/// The board file of `session` in the state dir `dir`.
pub fn path_in(dir: &Path, session: &str) -> PathBuf {
    dir.join("questions").join(format!("{session}.json"))
}

/// How many questions of `session` are open; 0 without a board.
pub fn open_count(session: &str) -> usize {
    path(session)
        .ok()
        .and_then(|file| read(&file).ok())
        .map_or(0, |board| board.open().count())
}

/// The board in `file`; empty when there is none yet. A file that cannot
/// be read is an error, not an empty board: writing over it would lose
/// every question in it.
pub fn read(file: &Path) -> Result<Board> {
    load(file, "question board")
}

/// Changes the board in `file` under its lock and writes it back whole,
/// so two keepers' commands at once lose nothing.
pub fn change<T>(file: &Path, f: impl FnOnce(&mut Board) -> Result<T>) -> Result<T> {
    locked(file, "question board", f)
}

/// What a JSON file of a session holds (`what` names it in errors); the
/// default when there is none yet.
pub fn load<B: serde::de::DeserializeOwned + Default>(file: &Path, what: &str) -> Result<B> {
    match std::fs::read_to_string(file) {
        Ok(text) => {
            serde_json::from_str(&text).with_context(|| format!("{} is no {what}", file.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(B::default()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// Changes what `file` holds under a lock beside it and writes it back
/// whole, through a temporary file.
pub fn locked<B, T>(file: &Path, what: &str, f: impl FnOnce(&mut B) -> Result<T>) -> Result<T>
where
    B: serde::de::DeserializeOwned + Serialize + Default,
{
    let dir = file.parent().context("a board needs a folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let lock_path = file.with_extension("lock");
    let _lock = crate::platform::lock_file(&lock_path, true)
        .with_context(|| format!("cannot lock {}", lock_path.display()))?;
    let mut board: B = load(file, what)?;
    let out = f(&mut board)?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&board)? + "\n")
        .with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, file).with_context(|| format!("cannot write {}", file.display()))?;
    Ok(out)
}

/// The lines that show `board` in a pane `width` wide: the open questions
/// with origin, recommendation and references, or all with `all`.
pub fn lines(board: &Board, session: &str, width: usize, all: bool) -> Vec<String> {
    let width = width.max(20);
    let open = board.open().count();
    let head = match open {
        0 => format!("questions of {session}: none open"),
        n => format!("questions of {session}: {n} open"),
    };
    let mut out = wrap(&head, width, "");
    for q in &board.questions {
        if !all && q.state != State::Open {
            continue;
        }
        out.push(String::new());
        let mut head = format!("F{}", q.id);
        match q.state {
            State::Open => {}
            State::Answered => head.push_str(" ✓"),
            State::Superseded => head.push_str(" ✗"),
        }
        if let Some(from) = &q.from {
            let _ = write!(head, " · {from}");
        }
        if let Some(at) = crate::protocol::chrono_like(q.at) {
            let _ = write!(head, " · {at}");
        }
        out.extend(wrap(&head, width, ""));
        out.extend(wrap(&q.text, width, "  "));
        if let Some(recommend) = &q.recommend {
            out.extend(wrap(&format!("→ {recommend}"), width, "  "));
        }
        if !q.refs.is_empty() {
            let refs: Vec<String> = q.refs.iter().map(|r| format!("F{r}")).collect();
            out.extend(wrap(&format!("see {}", refs.join(", ")), width, "  "));
        }
        if let Some(answer) = &q.answer {
            let by = q
                .answered_by
                .as_ref()
                .map_or_else(String::new, |by| format!(" (from {by})"));
            out.extend(wrap(&format!("answer{by}: {answer}"), width, "  "));
        }
        if let Some(by) = q.by {
            out.extend(wrap(&format!("taken over by F{by}"), width, "  "));
        }
    }
    out
}

/// How many answers the answers pane shows until `a` shows them all.
pub const LAST_ANSWERS: usize = 10;

/// The lines that show the answered questions of `board` in a pane
/// `width` wide, the latest first, two or three rows each so that a
/// narrow pane still shows several: number, time and the question cut to
/// one line, then the answer word for word. With `last`, only that many.
pub fn answer_lines(
    board: &Board,
    session: &str,
    width: usize,
    last: Option<usize>,
) -> Vec<String> {
    let width = width.max(20);
    let answered = board.answered();
    let mut out = wrap(&answers_head(answered.len(), session, last), width, "");
    for q in answered.into_iter().take(last.unwrap_or(usize::MAX)) {
        let mut head = format!("F{}", q.id);
        if let Some(at) = q.closed_at.and_then(crate::protocol::chrono_like) {
            let _ = write!(head, " {at}");
        }
        let room = width.saturating_sub(head.chars().count() + 1);
        if room >= 8 {
            out.push(format!("{head} {}", one_line(&q.text, room)));
        } else {
            out.push(head);
        }
        if let Some(answer) = &q.answer {
            out.extend(wrap(&format!("→ {answer}"), width, "  "));
        }
    }
    out
}

/// The heading over `n` answered questions of `session`, `last` of them
/// shown (all with `None`).
pub fn answers_head(n: usize, session: &str, last: Option<usize>) -> String {
    match (n, last) {
        (0, _) => format!("answers of {session}: none yet"),
        (n, Some(last)) if n > last => format!("answers of {session}: {n}, last {last} · a: all"),
        (n, Some(_)) => format!("answers of {session}: {n}"),
        (n, None) => format!("answers of {session}: {n}, all · a: last {LAST_ANSWERS}"),
    }
}

/// `text` on one line of at most `room` characters, cut with `…`.
pub fn one_line(text: &str, room: usize) -> String {
    let words = plain::line(text);
    if words.chars().count() <= room {
        return words;
    }
    let cut: String = words.chars().take(room.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// How many columns of a terminal `text` takes.
pub fn columns(text: &str) -> usize {
    ratatui::text::Span::raw(text).width()
}

/// Where in `word` the part ends that fits `room` columns.
fn fits_until(word: &str, room: usize) -> usize {
    let mut used = 0;
    let past = word.char_indices().find(|(at, c)| {
        used += columns(&word[*at..*at + c.len_utf8()]);
        used > room
    });
    past.map_or(word.len(), |(at, _)| at)
}

/// `text` cut into parts of at most `room` columns, nothing left out; one
/// that is empty for an empty `text`.
pub fn chunks(text: &str, room: usize) -> impl Iterator<Item = &str> {
    let mut left = Some(text);
    std::iter::from_fn(move || {
        let text = left?;
        // A character wider than the room has a part of its own.
        let first = text.chars().next().map_or(0, char::len_utf8);
        let (part, rest) = text.split_at(fits_until(text, room).max(first));
        left = Some(rest).filter(|rest| !rest.is_empty());
        Some(part)
    })
}

/// `text` broken into lines of at most `width` columns, each starting
/// with `indent`; a word longer than a line is cut.
pub fn wrap(text: &str, width: usize, indent: &str) -> Vec<String> {
    let room = width.saturating_sub(columns(indent)).max(8);
    let mut lines = Vec::new();
    let mut line = String::new();
    // Also a board from before texts were cleaned when they came in.
    for word in plain::lines(text).split_whitespace() {
        let mut word = word;
        while columns(word) > room {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let (head, rest) = word.split_at(fits_until(word, room));
            lines.push(head.to_owned());
            word = rest;
        }
        let len = columns(&line);
        if len > 0 && len + 1 + columns(word) > room {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines.into_iter().map(|l| format!("{indent}{l}")).collect()
}

const USAGE: &str =
    "usage: imkr question add [--from WHERE] [--recommend TEXT] [--ref F3]… [--stdin | TEXT]
       imkr question answer F12 [--open] [--by DEVICE] [--stdin | ANSWER]
       imkr question drop F12 [--by F14]
       imkr question show F12          whole, in a dialog to answer it on a terminal
       imkr question ls [--all] [--json] [--follow]
       imkr question ls --answers [--last N] [--json] [--follow]
       imkr question dialog [SESSION]  questions and answers to read and answer, Esc closes
       imkr question pane
  the questions this session's keeper still has to ask; -s picks another session";

/// `imkr question …` (alias `frage`).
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
            let from = crate::cli::take_value(&mut rest, "--from")?;
            let recommend = crate::cli::take_value(&mut rest, "--recommend")?;
            let mut refs = Vec::new();
            while let Some(r) = crate::cli::take_value(&mut rest, "--ref")? {
                refs.push(parse_id(&r)?);
            }
            let text = text_of(&mut rest)?;
            let said = text.clone();
            let id = change(&file, |board| {
                for r in &refs {
                    board.get(*r)?;
                }
                Ok(board.add(Question {
                    text,
                    from,
                    recommend,
                    refs,
                    at: now,
                    ..Question::default()
                }))
            })?;
            println!("F{id}");
            tell_desktop(&session, id, &said);
            announce(&session, id);
        }
        "answer" | "answered" | "beantwortet" => {
            if rest.is_empty() {
                bail!(USAGE);
            }
            let id = parse_id(&rest.remove(0))?;
            let open = crate::cli::take_flag(&mut rest, "--open");
            let by = crate::cli::take_value(&mut rest, "--by")?;
            if by.is_some() {
                crate::cli::refuse_as_the_user("--by")?;
            }
            // Through the gate never without: the keeper hears whose it is.
            let by = match by {
                None if crate::cli::gated_name().is_none() => None,
                by => Some(crate::cli::said_on(by)?),
            };
            let answer = text_of(&mut rest)?;
            match by {
                // From a phone, through `imkr remote` on another machine:
                // the keeper here learns of it.
                Some(by) => {
                    answer_and_tell(&file, id, &answer, now, &by, |note| {
                        tell_keeper(&session, note);
                    })?;
                }
                None if open => change(&file, |board| board.answer_open(id, &answer, now, None))?,
                None => change(&file, |board| board.answer(id, &answer, now))?,
            }
            println!("F{id} answered");
        }
        "drop" | "superseded" | "ueberholt" => {
            let by = crate::cli::take_value(&mut rest, "--by")?
                .map(|b| parse_id(&b))
                .transpose()?;
            let [id] = rest.as_slice() else {
                bail!(USAGE);
            };
            let id = parse_id(id)?;
            change(&file, |board| board.drop(id, by, now))?;
            match by {
                Some(by) => println!("F{id} taken over by F{by}"),
                None => println!("F{id} dropped"),
            }
        }
        "ls" | "list" => {
            let all = crate::cli::take_flag(&mut rest, "--all");
            let answers = crate::cli::take_flag(&mut rest, "--answers");
            let json = crate::cli::take_flag(&mut rest, "--json");
            let follow = crate::cli::take_flag(&mut rest, "--follow")
                || crate::cli::take_flag(&mut rest, "-f");
            let last = crate::cli::take_value(&mut rest, "--last")?
                .map(|n| {
                    n.parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .with_context(|| format!("--last wants a count, not {n:?}"))
                })
                .transpose()?;
            if !rest.is_empty() || (last.is_some() && !answers) {
                bail!(USAGE);
            }
            if follow {
                let view = if answers {
                    crate::board::View::Answers {
                        tab: crate::board::Tab::Yours,
                        last: last.unwrap_or(LAST_ANSWERS),
                    }
                } else {
                    crate::board::View::Questions { all }
                };
                return crate::board::follow(&session, view, false);
            }
            let board = read(&file)?;
            if answers {
                if json {
                    let shown: Vec<&Question> = board
                        .answered()
                        .into_iter()
                        .take(last.unwrap_or(usize::MAX))
                        .collect();
                    println!("{}", serde_json::to_string_pretty(&shown)?);
                } else {
                    for line in answer_lines(&board, &session, 100, last) {
                        println!("{line}");
                    }
                }
            } else if json {
                let shown: Vec<&Question> = board
                    .questions
                    .iter()
                    .filter(|q| all || q.state == State::Open)
                    .collect();
                println!("{}", serde_json::to_string_pretty(&shown)?);
            } else {
                for line in lines(&board, &session, 100, all) {
                    println!("{line}");
                }
            }
        }
        "show" | "open" | "zeigen" => {
            let [id] = rest.as_slice() else {
                bail!(USAGE);
            };
            crate::dialog::show(&session, crate::board::Item::Question(parse_id(id)?))?;
        }
        // The list a click on `?N` in the sidebar opens over the window;
        // SESSION names whose, when not this one's.
        "dialog" => {
            let of = match rest.as_slice() {
                [] => session,
                [name] if crate::protocol::valid_session_name(name) => name.clone(),
                _ => bail!(USAGE),
            };
            return crate::board::follow(&of, crate::board::View::Questions { all: false }, true);
        }
        "pane" => open_pane(&session)?,
        _ => bail!(USAGE),
    }
    Ok(())
}

/// Where an answer was given that the keeper did not write itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// In the dialog over the keeper's window, on this machine.
    Dialog(String),
    /// On a paired device, by its name.
    Device(String),
    /// On another machine, let in through the gate, by the name known here.
    Machine(String),
}

impl Origin {
    /// The dialog on this machine; of another one that shows it through the
    /// gate, an error if that one speaks for no user.
    pub fn here() -> Result<Origin> {
        Ok(match crate::cli::gated_name() {
            Some(name) => Origin::Machine(name?),
            None => Origin::Dialog(crate::protocol::machine_name()),
        })
    }

    /// The user there, as the sender of a message. A machine never reads like
    /// a device: each calls itself what it likes.
    pub fn user(&self) -> String {
        match self {
            Origin::Dialog(machine) | Origin::Machine(machine) => format!("the user at {machine}"),
            Origin::Device(name) => crate::heard::user_on(name),
        }
    }

    fn said(&self) -> String {
        match self {
            Origin::Dialog(machine) => format!("dialog in the terminal on {machine}"),
            Origin::Device(name) => format!("paired device {name}"),
            Origin::Machine(_) => self.user(),
        }
    }
}

/// The line the keeper gets when question `id` was answered from
/// `origin`: where from, the answer word for word, and where to check it.
pub fn keeper_note(id: u32, origin: &Origin, answer: &str) -> String {
    format!(
        "F{id} answered ({}): {answer}\n(The board is the source: imkr question ls --answers)",
        origin.said()
    )
}

/// Answers open question `id` in the board `file` from `origin` and,
/// only once the answer is written under the lock, hands the keeper's
/// line to `tell`. A refused answer (given meanwhile, no such question)
/// tells nothing.
pub fn answer_and_tell(
    file: &Path,
    id: u32,
    answer: &str,
    at: u64,
    origin: &Origin,
    tell: impl FnOnce(String),
) -> Result<()> {
    let by = match origin {
        Origin::Dialog(machine) => format!("terminal on {machine}"),
        Origin::Device(name) => name.clone(),
        Origin::Machine(_) => origin.user(),
    };
    change(file, |board| board.answer_open(id, answer, at, Some(&by)))?;
    tell(keeper_note(id, origin, answer));
    Ok(())
}

/// The keeper's agent among the panes `imkr list --json` gives: the one
/// agent in the window of a question board pane (`imkr question pane`),
/// else of the message pane (`imkr keeper` makes it), else the one agent
/// of the whole session —
/// one the server shows a state of, or whose program is an agent
/// (`extra_agents` included). Never a guess between two.
pub fn keeper_agent(panes: &[serde_json::Value]) -> Option<crate::layout::PaneId> {
    let anchor = ["questions", "mail"]
        .iter()
        .find_map(|name| panes.iter().find(|p| p["name"].as_str() == Some(name)));
    let mut agents = panes.iter().filter(|p| {
        anchor.is_none_or(|a| p["workspace"] == a["workspace"])
            && (!p["state"].is_null() || p["program"].as_str().is_some_and(crate::agent::is_agent))
            && p["floating"].as_bool() != Some(true)
    });
    let agent = agents.next()?;
    if agents.next().is_some() {
        return None;
    }
    agent["pane"]
        .as_u64()
        .and_then(|p| crate::layout::PaneId::try_from(p).ok())
}

/// Sends `note` to the keeper's agent of `session` as a message from the
/// board. Said on stderr when there is none: the answer is on the board
/// all the same.
pub fn tell_keeper(session: &str, note: String) {
    let from = format!("{}:{session}/questions", crate::protocol::machine_name());
    if let Err(e) = send_to_keeper(session, note, from) {
        eprintln!("the keeper was not told: {e:#}");
    }
}

/// Sends `note` to the keeper's agent of `session` as a message of `from`.
pub fn send_to_keeper(session: &str, note: String, from: String) -> Result<()> {
    use crate::protocol::Request;
    let (config, _) = crate::config::Config::load();
    crate::agent::configure(&config.extra_agents, &config.question_phrases);
    let socket = crate::protocol::session_socket(session)?;
    let panes = crate::client::request_at(&socket, Request::List)?;
    let list = panes.as_array().cloned().unwrap_or_default();
    let agent = keeper_agent(&list).context("no single keeper agent in the session")?;
    crate::client::request_at(
        &socket,
        Request::Message {
            to: agent.to_string(),
            text: note,
            from,
        },
    )?;
    Ok(())
}

/// Tells the user at this machine that session `session` asks question
/// `id`: a notification the way the settings say (none with
/// `notifications = "off"`) and a line in the session, through its
/// server. Without the board panes nothing else would show it but the
/// `?N` in the sidebar. A session without a server tells nobody.
fn tell_desktop(session: &str, id: u32, text: &str) {
    let Ok(socket) = crate::protocol::session_socket(session) else {
        return;
    };
    if !socket.exists() {
        return;
    }
    let told = crate::client::request_at(
        &socket,
        crate::protocol::Request::Notify {
            text: format!("{} · Ctrl+B K answers", one_line(text, 160)),
            title: Some(format!("{session} asks F{id}")),
            pane: None,
        },
    );
    if let Err(e) = told {
        eprintln!("no notification about F{id}: {e:#}");
    }
}

/// Tells the paired phones, live and pushed, that the keeper of
/// `session` asks question `id`, as an agent's notifications reach them;
/// and ntfy or the webhook when `[push] on` lists `question`. Only the
/// number goes out: the app fetches the text over its own connection.
fn announce(session: &str, id: u32) {
    let (config, _) = crate::config::Config::load();
    let devices = crate::remote::push_targets("question");
    let live = crate::live::wanted();
    if devices.is_empty() && !live && !config.push.wants("question") {
        return;
    }
    let event = crate::push::Event {
        kind: "question".into(),
        machine: crate::protocol::machine_name(),
        session: session.to_owned(),
        agent: "keeper".into(),
        text: format!("asks F{id}"),
        link: config.push.link.clone().unwrap_or_default(),
        question: Some(id),
        ..crate::push::Event::default()
    };
    crate::push::send_now(&config.push, event, devices, live);
}

/// The text of a question or answer: the words left, or stdin with
/// `--stdin`.
fn text_of(rest: &mut Vec<String>) -> Result<String> {
    let stdin = crate::cli::take_flag(rest, "--stdin");
    if let Some(option) = rest.iter().find(|w| w.starts_with("--")) {
        bail!("unknown option {option}\n{USAGE}");
    }
    let text = if stdin {
        if !rest.is_empty() {
            bail!("--stdin or text, not both");
        }
        std::io::read_to_string(std::io::stdin())?
    } else {
        rest.join(" ")
    };
    let text = text.trim().to_owned();
    if text.is_empty() {
        bail!("no text\n{USAGE}");
    }
    Ok(text)
}

/// The share of the right column the question board leaves the message
/// pane under it.
const BOARD_SHARE: f32 = 0.55;

/// The share of the board's place the open questions keep above the
/// answers.
const QUESTIONS_SHARE: f32 = 0.6;

/// `imkr question pane`: puts the board of this session above its message
/// pane (the pane named `mail`, as `imkr keeper` makes it), else beside the
/// focused pane, and the answers under it. A session that has the board
/// already keeps it; its answers pane is opened anew, since one started
/// by an older imkr knows neither the keeper's answers nor Tab — it only
/// shows, nothing is lost.
pub fn open_pane(session: &str) -> Result<()> {
    use crate::protocol::Request;
    let socket = crate::protocol::session_socket(session)?;
    let panes = crate::client::request_at(&socket, Request::List)?;
    let list = panes.as_array().cloned().unwrap_or_default();
    let named = |name: &str| {
        list.iter()
            .find(|p| p["name"].as_str() == Some(name))
            .and_then(|p| p["pane"].as_u64())
            .and_then(|p| crate::layout::PaneId::try_from(p).ok())
    };
    let back = list
        .iter()
        .find(|p| p["focused"].as_bool() == Some(true))
        .and_then(|p| p["pane"].as_u64())
        .and_then(|p| crate::layout::PaneId::try_from(p).ok());
    match (named("questions"), named("answers")) {
        (Some(questions), old) => {
            if let Some(old) = old {
                crate::client::request_at(&socket, Request::Kill { pane: old })?;
            }
            answers_pane(&socket, questions)?;
            match old {
                Some(_) => println!("answers pane opened anew under the questions"),
                None => println!("answers pane added under the questions"),
            }
        }
        (None, _) => {
            board_pane(&socket, named("mail"))?;
        }
    }
    if let Some(back) = back {
        let _ = crate::client::request_at(&socket, Request::Reveal { pane: back });
    }
    Ok(())
}

/// Opens the board pane in the session at `socket`: above pane `mail`
/// when there is one (it is focused first, the board goes on top), else
/// beside the focused pane; and the answers pane under it. Returns the
/// board's pane.
pub fn board_pane(socket: &Path, mail: Option<crate::layout::PaneId>) -> Result<u64> {
    let pane = follow_pane(
        socket,
        mail,
        &["question", "ls"],
        if mail.is_some() { BOARD_SHARE } else { 0.7 },
        mail.is_some(),
        "questions",
    )?;
    answers_pane(socket, pane.try_into()?)?;
    Ok(pane)
}

/// Opens the answers pane under the board pane `questions`: the keeper's
/// answers, Tab the user's.
fn answers_pane(socket: &Path, questions: crate::layout::PaneId) -> Result<u64> {
    follow_pane(
        socket,
        Some(questions),
        &["answer", "ls"],
        QUESTIONS_SHARE,
        false,
        "answers",
    )
}

/// A pane running `imkr ARGS --follow`, named `name`: split off
/// `beside` (focused first) along a column when `above` or under it, else
/// off the focused pane.
fn follow_pane(
    socket: &Path,
    beside: Option<crate::layout::PaneId>,
    args: &[&str],
    ratio: f32,
    above: bool,
    name: &str,
) -> Result<u64> {
    use crate::protocol::Request;
    let imkr = crate::protocol::own_exe()
        .map_or_else(|_| "imkr".to_owned(), |exe| exe.display().to_string());
    if let Some(beside) = beside {
        crate::client::request_at(socket, Request::Reveal { pane: beside })?;
    }
    let mut command = vec![imkr];
    command.extend(args.iter().map(|a| (*a).to_owned()));
    command.push("--follow".to_owned());
    let reply = crate::client::request_at(
        socket,
        Request::New {
            command,
            float: false,
            workspace: None,
            cwd: None,
            fresh: false,
            by: None,
            ratio: Some(ratio),
            above,
            below: !above && beside.is_some(),
        },
    )?;
    let pane = reply["pane"]
        .as_u64()
        .with_context(|| format!("no pane for the {name}"))?;
    let _ = crate::client::request_at(
        socket,
        Request::Rename {
            target: crate::protocol::RenameTarget::Pane(pane.try_into()?),
            name: Some(name.to_owned()),
        },
    );
    Ok(pane)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_count_on_and_are_never_given_twice() {
        let mut board = Board::default();
        let q = |text: &str| Question {
            text: text.to_owned(),
            ..Question::default()
        };
        assert_eq!(board.add(q("a")), 1);
        assert_eq!(board.add(q("b")), 2);
        board.drop(2, None, 5).unwrap();
        board.questions.retain(|q| q.id != 2);
        assert_eq!(board.add(q("c")), 3, "a removed number stays used");
    }

    #[test]
    fn answer_and_drop_take_a_question_off_the_open_ones() {
        let mut board = Board::default();
        for text in ["one", "two", "three"] {
            board.add(Question {
                text: text.to_owned(),
                ..Question::default()
            });
        }
        board.answer(1, "Ja, so machen.", 10).unwrap();
        board.drop(2, Some(3), 11).unwrap();
        let open: Vec<u32> = board.open().map(|q| q.id).collect();
        assert_eq!(open, vec![3]);
        assert_eq!(board.questions[0].answer.as_deref(), Some("Ja, so machen."));
        assert_eq!(board.questions[1].by, Some(3));
        assert!(board.answer(9, "x", 1).is_err());
        assert!(board.answer(3, "  ", 1).is_err());
        assert!(board.drop(3, Some(3), 1).is_err());
        assert!(board.drop(3, Some(8), 1).is_err());
    }

    #[test]
    fn a_dialog_answers_only_an_open_question() {
        let mut board = Board::default();
        for text in ["one", "two"] {
            board.add(Question {
                text: text.to_owned(),
                ..Question::default()
            });
        }
        board.answer(1, "given in the terminal", 5).unwrap();
        board.drop(2, None, 6).unwrap();
        let late = board
            .answer_open(1, "typed on the phone", 7, Some("pixel"))
            .unwrap_err();
        assert_eq!(late.to_string(), "F1 was answered meanwhile");
        assert!(board.answer_open(2, "x", 7, None).is_err());
        assert_eq!(
            board.questions[0].answer.as_deref(),
            Some("given in the terminal")
        );
        assert_eq!(board.questions[1].state, State::Superseded);
        let id = board.add(Question {
            text: "three".to_owned(),
            ..Question::default()
        });
        board.answer_open(id, "ja", 8, Some("pixel")).unwrap();
        assert_eq!(board.questions[2].state, State::Answered);
        assert_eq!(board.questions[2].answered_by.as_deref(), Some("pixel"));
        board.answer(id, "doch nein", 9).unwrap();
        assert_eq!(
            board.questions[2].answered_by, None,
            "corrected here, the phone is no longer where it comes from"
        );
    }

    #[test]
    fn the_keeper_is_told_once_and_only_of_an_answer_that_landed() {
        let dir = crate::testdir::root().join(format!("imkr-tell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("keeper.json");
        change(&file, |b| {
            Ok(b.add(Question {
                text: "Push?".to_owned(),
                ..Question::default()
            }))
        })
        .unwrap();
        let phone = Origin::Device("Xiaomi 15 Ultra-2".to_owned());
        let mut told = Vec::new();
        answer_and_tell(&file, 1, "Ja,\n\"aber\" erst morgen.", 5, &phone, |n| {
            told.push(n);
        })
        .unwrap();
        assert_eq!(
            told,
            [
                "F1 answered (paired device Xiaomi 15 Ultra-2): Ja,\n\"aber\" erst morgen.\n\
              (The board is the source: imkr question ls --answers)"
            ]
        );
        let board = read(&file).unwrap();
        assert_eq!(
            board.questions[0].answer.as_deref(),
            Some("Ja,\n\"aber\" erst morgen.")
        );
        // Refused, as answered meanwhile or unknown: nothing goes out.
        let dialog = Origin::Dialog("codingmachine".to_owned());
        assert!(
            answer_and_tell(&file, 1, "nein", 6, &dialog, |n| {
                told.push(n);
            })
            .is_err()
        );
        assert!(
            answer_and_tell(&file, 9, "nein", 6, &dialog, |n| {
                told.push(n);
            })
            .is_err()
        );
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(
            read(&file).unwrap().questions[0].answer.as_deref(),
            Some("Ja,\n\"aber\" erst morgen.")
        );
        assert!(
            keeper_note(2, &dialog, "ok")
                .starts_with("F2 answered (dialog in the terminal on codingmachine): ok")
        );
        // Kept with the answer: where and when, on the phone as here.
        change(&file, |b| {
            Ok(b.add(Question {
                text: "Merge?".to_owned(),
                ..Question::default()
            }))
        })
        .unwrap();
        answer_and_tell(&file, 2, "nein", 7, &dialog, |_| {}).unwrap();
        let q = read(&file).unwrap().questions[1].clone();
        assert_eq!(q.answered_by.as_deref(), Some("terminal on codingmachine"));
        assert_eq!(q.closed_at, Some(7));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_keeper_agent_is_the_one_agent_beside_the_board_or_the_mail() {
        let pane = |pane: u64, name: Option<&str>, state: Option<&str>, workspace: u64| {
            serde_json::json!({ "pane": pane, "name": name, "state": state,
                                "workspace": workspace, "floating": false })
        };
        let window = vec![
            pane(0, None, Some("idle"), 1),
            pane(1, Some("mail"), None, 1),
            pane(2, Some("questions"), None, 1),
            pane(3, Some("answers"), None, 1),
            pane(4, None, Some("working"), 2),
        ];
        assert_eq!(keeper_agent(&window), Some(0));
        let mut two = window.clone();
        two.push(pane(5, None, Some("idle"), 1));
        assert_eq!(keeper_agent(&two), None, "never a guess between two agents");
        // Without the board panes (the default): beside the message pane.
        let no_board: Vec<_> = window
            .iter()
            .filter(|p| p["name"] != "questions" && p["name"] != "answers")
            .cloned()
            .collect();
        assert_eq!(keeper_agent(&no_board), Some(0));
        // Without either: the one agent of the session, or none.
        assert_eq!(keeper_agent(&window[..1]), Some(0));
        let bare = vec![window[0].clone(), window[4].clone()];
        assert_eq!(
            keeper_agent(&bare),
            None,
            "two agents, no window to tell them apart"
        );
        // Claude Code before the server saw its state: its program says it.
        let mut fresh = window.clone();
        fresh[0] = serde_json::json!({ "pane": 0, "program": "claude", "state": null,
                                       "workspace": 1, "floating": false });
        assert_eq!(keeper_agent(&fresh), Some(0));
    }

    #[test]
    fn question_numbers_are_read_with_or_without_the_f() {
        assert_eq!(parse_id("F12").unwrap(), 12);
        assert_eq!(parse_id("f3").unwrap(), 3);
        assert_eq!(parse_id("7").unwrap(), 7);
        assert!(parse_id("F0").is_err());
        assert!(parse_id("Fx").is_err());
    }

    #[test]
    fn the_pane_shows_only_open_questions_wrapped_to_its_width() {
        let mut board = Board::default();
        board.add(Question {
            text: "Soll die Biene den alten Zweig loeschen oder behalten?".to_owned(),
            from: Some("bee kunden-x".to_owned()),
            recommend: Some("behalten".to_owned()),
            ..Question::default()
        });
        let second = board.add(Question {
            text: "Schon beantwortet".to_owned(),
            ..Question::default()
        });
        board.answer(second, "ja", 1).unwrap();
        board.add(Question {
            text: "Dritte".to_owned(),
            refs: vec![1],
            ..Question::default()
        });
        let shown = lines(&board, "keeper", 24, false);
        assert_eq!(shown[..2], ["questions of keeper: 2", "open"]);
        assert!(shown.iter().all(|l| l.chars().count() <= 24), "{shown:?}");
        let text = shown.join("\n");
        assert!(text.contains("F1 · bee kunden-x"), "{text}");
        assert!(text.contains("→ behalten"), "{text}");
        assert!(text.contains("see F1"), "{text}");
        assert!(!text.contains("F2"), "answered ones stay off: {text}");
        let everything = lines(&board, "keeper", 80, true).join("\n");
        assert!(everything.contains("F2 ✓"), "{everything}");
        assert!(everything.contains("answer: ja"), "{everything}");
    }

    fn answered_board(n: u32) -> Board {
        let mut board = Board::default();
        for i in 1..=n {
            board.add(Question {
                text: format!("Frage {i}: soll die Biene den alten Zweig loeschen oder behalten?"),
                ..Question::default()
            });
        }
        board
    }

    #[test]
    fn the_answers_pane_shows_the_latest_answer_first_and_only_the_last_few() {
        let mut board = answered_board(14);
        // Answered out of order: the time of the answer decides, not the number.
        for (id, at) in [(3, 300), (1, 100), (2, 200)] {
            board.answer(id, &format!("Antwort {id}"), at).unwrap();
        }
        for id in 4..=13 {
            board
                .answer(id, &format!("Antwort {id}"), 1000 + u64::from(id))
                .unwrap();
        }
        board.drop(14, None, 5000).unwrap();
        let order: Vec<u32> = board.answered().iter().map(|q| q.id).collect();
        assert_eq!(order, vec![13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1]);

        let shown = answer_lines(&board, "keeper", 40, Some(LAST_ANSWERS));
        let text = shown.join("\n");
        assert!(text.starts_with("answers of keeper: 13, last 10"), "{text}");
        assert!(text.contains("a: all"), "{text}");
        assert!(text.contains("F13"), "{text}");
        assert!(text.contains("F4"), "{text}");
        assert!(!text.contains("F3"), "only the last ten: {text}");
        assert!(!text.contains("F14"), "a dropped one has no answer: {text}");
        assert!(shown.iter().all(|l| l.chars().count() <= 40), "{shown:?}");
        let first = shown.iter().position(|l| l.starts_with("F13 ")).unwrap();
        assert_eq!(shown[first].chars().count(), 40, "{shown:?}");
        assert!(shown[first].ends_with('…'), "question cut to one line");
        assert!(shown[first].contains("Frage 13: soll"), "{shown:?}");
        assert_eq!(shown[first + 1], "  → Antwort 13");
        assert!(
            shown[first + 2].starts_with("F12 "),
            "no blank rows between: {shown:?}"
        );

        let all = answer_lines(&board, "keeper", 40, None).join("\n");
        assert!(all.contains("\nF1 "), "{all}");
        assert!(all.contains("a: last 10"), "{all}");
    }

    #[test]
    fn an_answer_is_shown_word_for_word_however_long() {
        let mut board = answered_board(1);
        let answer = "Ja, aber erst nach dem Release am Freitag, und den Zweig vorher sichern.";
        board.answer(1, answer, 10).unwrap();
        let shown = answer_lines(&board, "keeper", 30, Some(10));
        let start = shown.iter().position(|l| l.starts_with("  → ")).unwrap();
        let joined = shown[start..]
            .iter()
            .map(|l| l.trim())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined, format!("→ {answer}"));
        assert_eq!(
            answer_lines(&Board::default(), "keeper", 30, Some(10)),
            ["answers of keeper: none yet"]
        );
    }

    #[test]
    fn a_board_survives_being_changed_under_its_lock() {
        let dir = crate::testdir::root().join(format!("imkr-questions-{}", std::process::id()));
        let file = dir.join("s.json");
        let _ = std::fs::remove_dir_all(&dir);
        let id = change(&file, |b| {
            Ok(b.add(Question {
                text: "a".to_owned(),
                ..Question::default()
            }))
        })
        .unwrap();
        change(&file, |b| b.answer(id, "yes", 2)).unwrap();
        let board = read(&file).unwrap();
        assert_eq!(board.questions[0].state, State::Answered);
        std::fs::write(&file, "not json").unwrap();
        assert!(
            change(&file, |b| Ok(b.next)).is_err(),
            "a broken file is not overwritten with an empty board"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #2064: what an agent asks is printed for the user.
    #[test]
    fn a_board_steers_no_terminal() {
        let text = "Go on?\u{1b}]0;OWNED\u{7}\u{9b}2J\n- yes".to_owned();
        let raw = Question {
            text: text.clone(),
            from: Some("bee\u{1b}[1A\nF9 a".into()),
            recommend: Some(text.clone()),
            ..Question::default()
        };
        let mut board = Board::default();
        let id = board.add(raw.clone());
        board
            .answer_open(id, &text, 1, Some("pi\u{1b}xel"))
            .unwrap();
        let q = &board.questions[0];
        assert_eq!(q.text, "Go on?]0;OWNED2J\n- yes");
        assert_eq!(q.from.as_deref(), Some("bee[1A F9 a"));
        assert_eq!(q.recommend, Some(q.text.clone()));
        assert_eq!(q.answer, Some(q.text.clone()));
        assert_eq!(q.answered_by.as_deref(), Some("pixel"));
        // A board written before that.
        let old = Board {
            questions: vec![Question {
                answer: Some(text),
                state: State::Answered,
                closed_at: Some(1),
                ..raw
            }],
            ..Board::default()
        };
        for line in lines(&old, "s", 80, true)
            .into_iter()
            .chain(answer_lines(&old, "s", 80, None))
        {
            assert!(!line.contains(char::is_control), "{line:?}");
        }
    }
}
