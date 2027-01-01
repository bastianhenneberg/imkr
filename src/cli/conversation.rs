//! `imkr conversation`: what an agent and its user said, from the agent's
//! transcript.

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use super::pane::pane_here;
use super::{parse_address, take_flag, take_value, wants_help};
use crate::conversation::{
    AskKind, Asks, By, Call, CallState, Entry, NoteKind, Place, Query, Shown, Source, What,
};
use crate::protocol;

const USAGE: &str = "usage: imkr conversation ADDRESS [--json] [--follow] [--last N] \
                     [--since CURSOR | --before ORDER | --entry ORDER]";

/// How long a follower goes on asking when its question got no answer: a
/// session that is updated drops the one it was just asked.
const PATIENCE: Duration = Duration::from_secs(15);

/// How many lines of a text are printed; `--entry` and `--json` have all.
const LINES: usize = 30;

/// `imkr conversation ADDRESS`: its latest part, or the one asked for;
/// with `--follow` also what comes next.
pub fn conversation(args: &[String]) -> Result<()> {
    if wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let json = take_flag(&mut rest, "--json");
    let follow = take_flag(&mut rest, "--follow") || take_flag(&mut rest, "-f");
    let mut number = |name: &str| -> Result<Option<u64>> {
        take_value(&mut rest, name)?
            .map(|n| n.parse().with_context(|| format!("{name} takes a number")))
            .transpose()
    };
    let (last, before, entry) = (number("--last")?, number("--before")?, number("--entry")?);
    let mut query = Query {
        since: take_value(&mut rest, "--since")?,
        before,
        entry,
        limit: last.map(usize::try_from).transpose()?,
    };
    let [address] = rest.as_slice() else {
        bail!(USAGE);
    };
    if address.starts_with('-') || (follow && (before.is_some() || entry.is_some())) {
        bail!(USAGE);
    }
    let place = place_of(address)?;
    let lines = if entry.is_some() { usize::MAX } else { LINES };
    let mut out = std::io::stdout().lock();
    let mut before = None;
    loop {
        let shown = match before {
            None => place.ask(&query)?,
            Some(_) => ask_on(&place, &query)?,
        };
        if json {
            // Without news a follower prints nothing.
            if shown.is_news(before.as_ref()) {
                writeln!(out, "{}", serde_json::to_string(&shown)?)?;
            }
        } else {
            for line in news(before.as_ref(), &shown, lines) {
                writeln!(out, "{line}")?;
            }
        }
        if !follow || out.flush().is_err() {
            return Ok(());
        }
        query.since.clone_from(&shown.page.cursor);
        query.limit = None;
        if !shown.page.more {
            std::thread::sleep(place.pause());
        }
        before = Some(shown);
    }
}

/// Asks a place that answered before, again when the connection failed: a
/// follower outlasts an update of the server. What it is told, that the
/// pane is gone, holds at once.
fn ask_on(place: &Place, query: &Query) -> Result<Shown> {
    let began = Instant::now();
    loop {
        match place.ask(query) {
            Err(e) if place.may_answer_yet(&e) && began.elapsed() < PATIENCE => {
                std::thread::sleep(place.pause());
            }
            answer => return answer,
        }
    }
}

/// The pane `address` names.
fn place_of(address: &str) -> Result<Place> {
    let (machine, session, who) = parse_address(address)?;
    if let Some(machine) = machine {
        return Ok(Place::There {
            machine,
            session: session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned()),
            who,
        });
    }
    let (socket, pane) = pane_here(address, session.as_deref(), &who)?;
    Ok(Place::Here(socket, pane))
}

/// The lines to print for `shown`, when `before` was printed last.
fn news(before: Option<&Shown>, shown: &Shown, lines: usize) -> Vec<String> {
    let mut found = Vec::new();
    if shown.begins_anew(before) {
        found.push(head(shown));
    }
    for entry in &shown.page.entries {
        found.extend(entry_lines(entry, lines));
    }
    if shown.source == Source::Screen
        && let Some(answer) = &shown.page.answer
        && before.and_then(|b| b.page.answer.as_ref()) != Some(answer)
    {
        found.push("no transcript, the last words on its screen:".to_owned());
        found.extend(texts("", &answer.text, lines));
    }
    if let Some(asks) = shown
        .asks
        .as_ref()
        .filter(|a| before.and_then(|b| b.asks.as_ref()) != Some(a))
    {
        found.extend(asks_lines(asks));
    }
    found
}

/// `claude · working · opus 5.5 · 300k`
fn head(shown: &Shown) -> String {
    let meta = shown.meta.as_ref().map(crate::agent::Meta::label);
    let parts = [
        Some(shown.agent.clone().unwrap_or_else(|| "no agent".into())),
        shown.state.clone(),
        meta,
    ];
    clean(&parts.into_iter().flatten().collect::<Vec<_>>().join(" · "))
}

fn entry_lines(entry: &Entry, lines: usize) -> Vec<String> {
    let time = protocol::chrono_like(entry.at / 1000).unwrap_or_default();
    if entry.gone {
        // What finer entries tell better was never news.
        return match &entry.what {
            What::Call(_) => Vec::new(),
            _ => vec![format!("{time} ↶ taken back")],
        };
    }
    match &entry.what {
        What::Prompt {
            by, address, text, ..
        } => {
            let who = match by {
                By::User => "the user",
                By::Agent => address.as_deref().unwrap_or("an agent"),
                By::Job => "a background job",
                By::Imkr => "imkr",
                By::Harness => "the agent's program",
                By::Unknown => "someone",
            };
            let head = format!("{time} ▸ {}:", clean(who));
            [vec![head], texts("  ", text, lines)].concat()
        }
        What::Said { text, .. } => [vec![format!("{time} ●")], texts("  ", text, lines)].concat(),
        What::Thought { text, .. } if text.is_empty() => Vec::new(),
        What::Thought { text, .. } => {
            [vec![format!("{time} ◦ thought")], texts("  ", text, lines)].concat()
        }
        What::Call(call) => call_lines(&time, call, lines),
        What::Note { note, text } => {
            let what = match note {
                NoteKind::Compacted => "the conversation was summed up",
                NoteKind::Interrupted => "interrupted",
                NoteKind::Error => "error",
                NoteKind::Command => "printed",
                NoteKind::Unknown => "note",
            };
            // A summary is long, and for the agent.
            let text = if *note == NoteKind::Compacted {
                ""
            } else {
                text
            };
            [vec![format!("{time} — {what}")], texts("  ", text, lines)].concat()
        }
        What::Unknown => vec![format!("{time} ? only a newer imkr can show this")],
    }
}

fn call_lines(time: &str, call: &Call, lines: usize) -> Vec<String> {
    let mark = match call.state {
        CallState::Running => '…',
        CallState::Done => '✓',
        CallState::Failed => '✗',
        CallState::Refused => '⊘',
        CallState::Stopped => '■',
        CallState::Unknown => '?',
    };
    let mut found = vec![clean(&format!(
        "{time} {mark} {} {}",
        call.tool, call.title
    ))];
    for file in &call.files {
        let changed = format!("  {} +{} −{}", file.path, file.added, file.removed);
        found.push(clean(&changed));
    }
    // Everything of a call only for the one asked for.
    if lines == usize::MAX {
        for text in [&call.input, &call.result] {
            found.extend(texts("  ", text, lines));
        }
        for file in &call.files {
            found.extend(texts("  ", &file.patch, lines));
        }
    }
    found
}

fn asks_lines(asks: &Asks) -> Vec<String> {
    let mut found = vec![match asks.kind {
        AskKind::Permission => clean(&format!("? may it use {} {}", asks.tool, asks.title)),
        AskKind::Question | AskKind::Unknown => "? it asks:".to_owned(),
        AskKind::Plan => "? is this plan good:".to_owned(),
    }];
    found.extend(texts("  ", &asks.input, LINES));
    for question in &asks.questions {
        found.extend(texts("  ", &question.text, LINES));
        for (n, option) in question.options.iter().enumerate() {
            found.push(clean(&format!(
                "  {}. {} {}",
                n + 1,
                option.label,
                option.text
            )));
        }
    }
    found
}

/// The first `most` lines of `text`, each after `indent`.
fn texts(indent: &str, text: &str, most: usize) -> Vec<String> {
    let mut lines = text.lines();
    let mut found: Vec<String> = lines
        .by_ref()
        .take(most)
        .map(|line| format!("{indent}{}", clean(line)))
        .collect();
    let left = lines.count();
    if left > 0 {
        found.push(format!("{indent}… {left} more lines"));
    }
    found
}

/// `line` without what could steer the terminal it is printed on: a
/// transcript holds whatever a program printed.
fn clean(line: &str) -> String {
    crate::plain::lines(line).trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(what: &serde_json::Value) -> Entry {
        let mut entry = json!({"id": "x", "order": 1, "rev": 2, "at": 0});
        let fields = entry.as_object_mut().unwrap();
        fields.extend(what.as_object().unwrap().clone());
        serde_json::from_value(entry).unwrap()
    }

    /// The lines of `what` without their time.
    fn printed(what: &serde_json::Value) -> Vec<String> {
        let mut lines = entry_lines(&entry(what), 2);
        if let Some((_, rest)) = lines.first().and_then(|line| line.split_once(' ')) {
            lines[0] = rest.to_owned();
        }
        lines
    }

    #[test]
    fn entries_are_printed_for_people() {
        let prompt = json!({"kind": "prompt", "by": "agent", "address": "box:a/0", "text": "go"});
        assert_eq!(printed(&prompt), ["▸ box:a/0:", "  go"]);
        let said = json!({"kind": "said", "text": "a\nb\nc\nd"});
        assert_eq!(printed(&said), ["●", "  a", "  b", "  … 2 more lines"]);
        let call = json!({"kind": "call", "tool": "Edit", "title": "/w/a.rs", "state": "done",
            "result": "ok", "files": [{"path": "/w/a.rs", "added": 2, "removed": 1}]});
        assert_eq!(printed(&call), ["✓ Edit /w/a.rs", "  /w/a.rs +2 −1"]);
    }

    #[test]
    fn a_transcript_cannot_steer_the_terminal() {
        let said = json!({"kind": "said", "text": "\u{1b}]52;c;eA==\u{7}red\u{9b}2J"});
        assert_eq!(printed(&said), ["●", "  ]52;c;eA==red2J"]);
    }

    #[test]
    fn a_follower_ends_at_once_when_it_is_told_why() {
        use crate::protocol::{ClientMsg, ServerMsg};
        let socket = crate::testdir::root().join("refused.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut asked, _) = listener.accept().unwrap();
            ClientMsg::read_from(&mut asked).unwrap();
            let gone = ServerMsg::Reply(Err("no pane 3".into()));
            gone.write_to(&mut asked).unwrap();
        });
        let place = Place::Here(socket, 3);
        let ask = || format!("{:#}", ask_on(&place, &Query::default()).unwrap_err());
        let began = Instant::now();
        assert_eq!(ask(), "no pane 3");
        server.join().unwrap();
        // Nobody listens any more: the session has ended.
        assert!(ask().contains("is not running"));
        assert!(began.elapsed() < PATIENCE / 2);
    }

    #[test]
    fn what_another_machine_refuses_is_not_asked_again() {
        let place = Place::There {
            machine: "box".into(),
            session: "api".into(),
            who: "3".into(),
        };
        let refused = crate::client::RemoteRejected("box: no pane 3".into()).into();
        assert!(!place.may_answer_yet(&refused));
        // Nor one that would print without end again.
        let endless = crate::client::PrintedTooMuch("box: it printed more".into()).into();
        assert!(!place.may_answer_yet(&endless));
        assert!(place.may_answer_yet(&anyhow::anyhow!("box: no route to host")));
    }

    #[test]
    fn a_follower_asks_again_when_its_connection_is_dropped() {
        use crate::protocol::{ClientMsg, ServerMsg};
        let socket = crate::testdir::root().join("follow.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            // What a server does that is replaced, before and after it read
            // the question, then the new one.
            drop(listener.accept().unwrap());
            let (mut read, _) = listener.accept().unwrap();
            ClientMsg::read_from(&mut read).unwrap();
            drop(read);
            let (mut asked, _) = listener.accept().unwrap();
            ClientMsg::read_from(&mut asked).unwrap();
            let shown = serde_json::to_value(Shown::default()).unwrap();
            ServerMsg::Reply(Ok(shown)).write_to(&mut asked).unwrap();
        });
        let shown = ask_on(&Place::Here(socket, 1), &Query::default()).unwrap();
        assert_eq!(shown, Shown::default());
        server.join().unwrap();
    }
}
