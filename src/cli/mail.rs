//! `imkr mail`: the messages that arrived for a pane.

use std::io::Write;

use anyhow::{Context, Result, bail};

use crate::client;
use crate::protocol::{self, Request};

use super::{parse_address, short, take_flag};

/// `imkr mail [--follow] [--json] [ADDRESS]`
///
/// The message pane: what came in for the panes of a session, what
/// still waits and why, and what reached its agent — typed into it, or
/// fetched by its own hook. Without an address every pane of the session,
/// with one only that pane, on another machine too.
pub fn mail(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr mail [--follow] [--json] [ADDRESS]";
    let mut rest = args.to_vec();
    let follow = take_flag(&mut rest, "--follow") || take_flag(&mut rest, "-f");
    let json = take_flag(&mut rest, "--json");
    let address = match rest.as_slice() {
        [] => None,
        [one] if !one.starts_with('-') => Some(one.clone()),
        _ => bail!(USAGE),
    };
    let ask = mail_asker(address.as_deref())?;
    let mut out = std::io::stdout().lock();
    let mut seen = 0u64;
    let mut waiting: Vec<u64> = Vec::new();
    let mut first = true;
    loop {
        let state = ask()?;
        if json {
            writeln!(out, "{state}")?;
        } else {
            for line in mail_lines(&state, &mut seen, &mut waiting, first) {
                writeln!(out, "{}", crate::plain::row(&line))?;
            }
        }
        if out.flush().is_err() || !follow {
            return Ok(());
        }
        first = false;
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// How to ask for the message log of `address`: over the socket here, or
/// through ssh for another machine. Asking twice a second over ssh would
/// be a connection a second, so there it is every three.
fn mail_asker(address: Option<&str>) -> Result<impl Fn() -> Result<serde_json::Value>> {
    let (machine, session, who) = match address {
        Some(address) => {
            let (machine, session, who) = parse_address(address)?;
            (machine, session, Some(who))
        }
        None => (None, None, None),
    };
    let socket = match (&machine, &session) {
        (None, Some(session)) => Some(protocol::session_socket(session)?),
        (None, None) => Some(protocol::socket_path()?),
        _ => None,
    };
    Ok(move || match (&machine, &socket) {
        (Some(machine), _) => {
            let session = session
                .clone()
                .unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned());
            let mut words = vec!["-s", &session, "mail", "--json"];
            if let Some(who) = &who {
                words.push(who);
            }
            let out = client::remote_output(machine, &words, "")?;
            // Three seconds between the ssh calls, not half a one.
            std::thread::sleep(std::time::Duration::from_millis(2500));
            serde_json::from_str(out.trim())
                .with_context(|| format!("{machine} answered {:?}", out.trim()))
        }
        (None, Some(socket)) => client::request_at(socket, Request::Mail { who: who.clone() }),
        (None, None) => bail!("no session to ask"),
    })
}

/// The lines to print for `state`, a `Request::Mail` reply: the notes
/// after `seen`, and what waits whenever that changed.
fn mail_lines(
    state: &serde_json::Value,
    seen: &mut u64,
    waiting: &mut Vec<u64>,
    first: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    if first {
        lines.push(format!(
            "messages of {}:{}",
            state["machine"].as_str().unwrap_or("?"),
            state["session"].as_str().unwrap_or("?")
        ));
    }
    let empty = Vec::new();
    let notes = state["notes"].as_array().unwrap_or(&empty);
    // A server that restarted counts from 1 again: show it all once more
    // rather than nothing ever again.
    if notes.last().and_then(|n| n["seq"].as_u64()).unwrap_or(0) < *seen {
        *seen = 0;
    }
    for note in notes {
        let seq = note["seq"].as_u64().unwrap_or(0);
        if seq <= *seen && !(first && seq == 0) {
            continue;
        }
        *seen = (*seen).max(seq);
        lines.push(mail_line(note));
    }
    let now: Vec<u64> = state["waiting"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .map(|m| m["seq"].as_u64().unwrap_or(0))
        .collect();
    if now != *waiting || first {
        *waiting = now;
        let items = state["waiting"].as_array().unwrap_or(&empty);
        if items.is_empty() {
            lines.push("          nothing waiting".to_owned());
        }
        for item in items {
            lines.push(format!(
                "          ⏳ pane {} waits{}: {}",
                item["pane"].as_u64().unwrap_or(0),
                item["why"]
                    .as_str()
                    .map_or_default(|why| format!(" ({why})")),
                short(without_header(item["text"].as_str().unwrap_or("")), 55),
            ));
        }
    }
    lines
}

/// One line for a note of the message log.
pub(crate) fn mail_line(note: &serde_json::Value) -> String {
    let at = note["at"]
        .as_u64()
        .and_then(protocol::chrono_like)
        .unwrap_or_else(|| "     ".to_owned());
    let pane = note["pane"].as_u64().unwrap_or(0);
    let peer = note["peer"].as_str().unwrap_or("");
    let text = short(note["text"].as_str().unwrap_or(""), 70);
    match note["what"].as_str().unwrap_or("message") {
        "held" => format!(
            "{at}  ⏳ pane {pane} waits: {}",
            note["why"].as_str().unwrap_or("busy")
        ),
        // No tick here: typing it in is not the same as arriving. A
        // message typed into a bee was once thrown away five
        // seconds later with the agent's process — an account switch
        // restarted it and emptied the input line — while the log said it
        // had arrived.
        "typed" => format!("{at}  ⤸ pane {pane}: typed in, not confirmed yet"),
        "taken" => format!("{at}  ✓ pane {pane} got it through its own hook"),
        "confirmed" => format!("{at}  ✓ pane {pane} took it, by its own word"),
        // A bee's done or waiting: on the board, not in the conversation.
        "status" => format!(
            "{at}  ● {}",
            short(without_header(note["text"].as_str().unwrap_or("")), 90)
        ),
        // Two sides of the same notice: the receiving session knows which
        // of its panes did not get it, the sending one which address it
        // tried to reach.
        "overdue" if note["sent"].as_bool() == Some(true) => format!(
            "{at}  ⚠ your message from pane {pane} to {peer} has NOT arrived: {}",
            note["why"].as_str().unwrap_or("it is overdue")
        ),
        "again" => format!(
            "{at}  ↻ pane {pane} gets it again: {}",
            note["why"]
                .as_str()
                .unwrap_or("its agent never acted on it")
        ),
        "overdue" => format!(
            "{at}  ⚠ pane {pane} has NOT got it: {}",
            note["why"].as_str().unwrap_or("it is overdue")
        ),
        // Not messages, keys: who typed into which pane, so
        // "who wrote that in there?" is one call and not four questions.
        "send" => format!("{at}  ⌨ {peer} typed into pane {pane}  {text}"),
        "refused" => format!(
            "{at}  ✋ {peer} was refused at pane {pane}, {}: {text}",
            note["why"]
                .as_str()
                .unwrap_or("its input line was not empty")
        ),
        "leave" => format!(
            "{at}  ⚿ pane {pane}: {}, by {peer}: {text}",
            note["why"].as_str().unwrap_or("answered")
        ),
        "cleared" => format!(
            "{at}  ⌫ {peer} cleared the input line of pane {pane}, nothing sent: {}",
            short(note["why"].as_str().unwrap_or(""), 60)
        ),
        _ if note["sent"].as_bool() == Some(true) => {
            format!("{at}  → {peer} (from pane {pane})  {text}")
        }
        _ => format!("{at}  ← {peer} (for pane {pane})  {text}"),
    }
}

/// The message without the header imkr puts in front of it: who sent it
/// stands in the line already.
fn without_header(text: &str) -> &str {
    text.strip_prefix('[')
        .and_then(|rest| rest.split_once("] "))
        .map_or(text, |(_, rest)| rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The message pane shows every note once, and says anew what waits
    /// whenever that changed.
    #[test]
    fn the_message_pane_shows_each_note_once() {
        let state = |notes: serde_json::Value, waiting: serde_json::Value| {
            serde_json::json!({ "machine": "box", "session": "keeper",
                                "notes": notes, "waiting": waiting })
        };
        let note = |seq: u64, what: &str| {
            serde_json::json!({ "at": 0, "seq": seq, "pane": 0, "peer": "laptop:imker/0",
                                "sent": false, "text": "look at the login bug", "what": what })
        };
        let wait = |seq: u64, why: &str| {
            serde_json::json!({ "seq": seq, "pane": 0, "from": "laptop:imker/0",
                                "text": "look at the login bug", "at": 0, "why": why })
        };
        let (mut seen, mut waiting) = (0, Vec::new());
        // First look: the header, the note, and what waits.
        let lines = mail_lines(
            &state(
                serde_json::json!([note(1, "message")]),
                serde_json::json!([wait(1, "you are typing")]),
            ),
            &mut seen,
            &mut waiting,
            true,
        );
        assert!(lines[0].contains("box:keeper"));
        assert!(lines[1].contains("← laptop:imker/0") && lines[1].contains("for pane 0"));
        assert!(lines[2].contains("⏳ pane 0 waits (you are typing)"));
        assert_eq!(seen, 1);
        // Nothing new: nothing said again.
        let same = state(
            serde_json::json!([note(1, "message")]),
            serde_json::json!([wait(1, "you are typing")]),
        );
        assert_eq!(
            mail_lines(&same, &mut seen, &mut waiting, false),
            Vec::<String>::new()
        );
        // It was handed over: the new note, and nothing waiting any more.
        let after = state(
            serde_json::json!([note(1, "message"), note(2, "taken")]),
            serde_json::json!([]),
        );
        let lines = mail_lines(&after, &mut seen, &mut waiting, false);
        assert!(lines[0].contains("through its own hook"), "{lines:?}");
        assert!(lines[1].contains("nothing waiting"));
        assert_eq!(seen, 2);
        // The server restarted and counts from 1 again: shown once more,
        // rather than never again.
        let restarted = state(
            serde_json::json!([note(1, "message")]),
            serde_json::json!([]),
        );
        assert_ne!(
            mail_lines(&restarted, &mut seen, &mut waiting, false),
            Vec::<String>::new()
        );
    }
}
