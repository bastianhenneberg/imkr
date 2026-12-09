//! Drives the core against a real `imkr web` as the apps do, for
//! `tests/mobile_api.py`: pairs with the link, reads the state, types into a
//! pane. Prints one JSON line per step for the script to check.
//!
//! `cargo run -p imkr-mobile --example e2e -- LINK SESSION PROGRAM TEXT`: types
//! TEXT into the pane of SESSION that runs PROGRAM.

use imkr_mobile::{ClientError, ImkrClient, pair, parse_pair_link};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [link, session, program, text] = args.as_slice() else {
        eprintln!("usage: e2e LINK SESSION PROGRAM TEXT");
        std::process::exit(2);
    };
    let link = parse_pair_link(link).expect("a pairing link");
    let paired = pair(link.clone(), "Pixel e2e").expect("paired");
    println!(
        "{}",
        serde_json::json!({ "step": "paired", "name": paired.name, "machine": paired.machine,
                            "token_len": paired.token.len() })
    );
    // The code was good once.
    let again = pair(link, "again");
    println!(
        "{}",
        serde_json::json!({ "step": "pair again", "wrong_code": matches!(again, Err(ClientError::WrongCode { .. })),
                            "error": again.err().map(|e| e.to_string()) })
    );

    let client = ImkrClient::new(paired.host.clone(), paired.port, paired.token.clone());
    let state = client.state().expect("state");
    let found = state.sessions.iter().find(|s| s.name == *session);
    println!(
        "{}",
        serde_json::json!({ "step": "state", "machine": state.machine, "version": state.version,
            "sessions": state.sessions.iter().map(|s| &s.name).collect::<Vec<_>>(),
            "panes": found.map(|s| s.panes.iter().map(|p| serde_json::json!({
                "id": p.id, "program": p.program, "dir": p.dir })).collect::<Vec<_>>()) })
    );
    let pane = found
        .and_then(|s| s.panes.iter().find(|p| p.program == *program))
        .expect("the pane")
        .id;
    client.send(None, session, pane, text, true).expect("sent");
    println!("{}", serde_json::json!({ "step": "sent", "pane": pane }));

    let stranger = ImkrClient::new(paired.host, paired.port, "00".repeat(32));
    let refused = stranger.state();
    println!(
        "{}",
        serde_json::json!({ "step": "stranger", "not_paired": matches!(refused, Err(ClientError::NotPaired)) })
    );
}
