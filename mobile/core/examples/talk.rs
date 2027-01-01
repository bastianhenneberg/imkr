//! Drives the core's conversation watch against a real `imkr remote`, for
//! `tests/conversation_device.py`: pairs with the link, and after each line
//! on stdin prints what it knows of the conversation in a pane, as one
//! line of JSON. `talk`: as it is now; `older`: gets
//! what came before; `entry N`: one entry whole; `lost`: another watch, as
//! after the app was away; `type WORD`, `enter`: types it, as the app does in
//! the conversation.
//!
//! `cargo run -p imkr-mobile --example talk -- LINK SESSION PANE`

use std::io::BufRead;
use std::sync::{Arc, Mutex, PoisonError};

use imkr_mobile::{
    ClientError, ImkrClient, Paired, PaneKey, Talk, TalkUpdate, TalkWatch, TalkWhat, TalkWhole,
    pair, parse_pair_link,
};
use serde_json::{Value, json};

fn told(talk: &Talk) -> Value {
    let rows: Vec<Value> = talk
        .rows
        .iter()
        .map(|row| {
            let (kind, text) = match &row.what {
                TalkWhat::Prompt { text, .. } => ("prompt", text.clone()),
                TalkWhat::Said { blocks, .. } => ("said", format!("{blocks:?}")),
                TalkWhat::Thought { text } => ("thought", text.clone()),
                TalkWhat::Note { text, .. } => ("note", text.clone()),
                TalkWhat::Steps { steps, .. } => ("steps", format!("{steps:?}")),
            };
            json!({ "kind": kind, "text": text, "order": row.order })
        })
        .collect();
    json!({
        "number": talk.number, "rows": rows, "older": talk.older, "off_screen": talk.off_screen,
        "state": format!("{:?}", talk.state),
        "asks": talk.asks.as_ref().map(|asks| json!({ "tool": asks.tool, "input": asks.input })),
    })
}

fn typed(answer: Result<(), ClientError>) -> Value {
    answer.map_or_else(
        |error| json!({ "error": error.to_string() }),
        |()| json!("typed"),
    )
}

/// Keeps the latest of what a watch tells in `latest`, in a thread.
fn follow(paired: &Paired, session: &str, pane: u64, latest: &Arc<Mutex<Value>>) -> Arc<TalkWatch> {
    let watch = Arc::new(TalkWatch::new(paired.clone(), None, session, pane));
    let (watching, latest) = (Arc::clone(&watch), Arc::clone(latest));
    std::thread::spawn(move || {
        loop {
            let now = match watching.next() {
                Ok(Some(TalkUpdate::Now { talk })) => told(&talk),
                Ok(Some(TalkUpdate::Problem { detail })) => json!({ "problem": detail }),
                Ok(None) => return,
                Err(error) => {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    json!({ "error": error.to_string() })
                }
            };
            *latest.lock().unwrap_or_else(PoisonError::into_inner) = now;
        }
    });
    watch
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [link, session, pane] = args.as_slice() else {
        eprintln!("usage: talk LINK SESSION PANE");
        std::process::exit(2);
    };
    let pane: u64 = pane.parse().expect("a pane number");
    let paired =
        pair(parse_pair_link(link).expect("a pairing link"), "Pixel talk").expect("paired");
    let client = ImkrClient::new(paired.clone());
    let mut latest = Arc::new(Mutex::new(Value::Null));
    let mut watch = follow(&paired, session, pane, &latest);
    for asked in std::io::stdin().lock().lines() {
        let asked = asked.expect("a line");
        let words: Vec<&str> = asked.split(' ').collect();
        let answer = match words.as_slice() {
            ["older"] => match watch.older() {
                Ok(talk) => told(&talk),
                Err(error) => json!({ "error": error.to_string() }),
            },
            ["entry", order] => {
                let order = order.parse().expect("a number");
                match client.talk_entry(None, session, pane, order) {
                    Ok(TalkWhole::Step { input, result, .. }) => {
                        json!({ "input": input, "result": result })
                    }
                    Ok(TalkWhole::Row { parts }) => {
                        let parts: Vec<_> = parts.iter().map(|part| &part.what).collect();
                        json!({ "row": format!("{parts:?}") })
                    }
                    Err(error) => json!({ "error": error.to_string() }),
                }
            }
            ["type", word] => typed(client.send(None, session, pane, word, false, true)),
            ["enter"] => typed(client.keys(None, session, pane, vec![PaneKey::Enter], true)),
            ["lost"] => {
                watch.stop();
                latest = Arc::default();
                watch = follow(&paired, session, pane, &latest);
                json!("again")
            }
            _ => latest
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        };
        println!("{answer}");
    }
    watch.stop();
}
