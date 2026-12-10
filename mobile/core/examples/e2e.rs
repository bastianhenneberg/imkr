//! Drives the core against a real `imkr remote` as the apps do, for
//! `tests/mobile_api.py`: pairs with the link, reads the state, types into a
//! pane, reads the pane, stops it with Ctrl-C. Prints one JSON line per step
//! for the script to check.
//!
//! `cargo run -p imkr-mobile --example e2e -- LINK SESSION PROGRAM TEXT`: types
//! TEXT into the pane of SESSION that runs PROGRAM.

use imkr_mobile::{ClientError, ImkrClient, PaneKey, pair, parse_pair_link};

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
    let here = &state.machines[0];
    let found = here.sessions.iter().find(|s| s.name == *session);
    println!(
        "{}",
        serde_json::json!({ "step": "state", "machine": state.machine, "version": state.version,
            "device": state.device,
            "sessions": here.sessions.iter().map(|s| &s.name).collect::<Vec<_>>(),
            "machines": state.machines.iter().map(|m| serde_json::json!({
                "name": m.name, "problem": m.problem })).collect::<Vec<_>>(),
            "panes": found.map(|s| s.panes.iter().map(|p| serde_json::json!({
                "id": p.id, "program": p.program, "dir": p.dir })).collect::<Vec<_>>()) })
    );
    let pane = found
        .and_then(|s| s.panes.iter().find(|p| p.program == *program))
        .expect("the pane")
        .id;
    client.send(None, session, pane, text, true).expect("sent");
    println!("{}", serde_json::json!({ "step": "sent", "pane": pane }));

    // Typed, echoed and repeated by `cat`: the pane's text has it twice.
    let mut screen = String::new();
    for _ in 0..30 {
        screen = client.read(None, session, pane).expect("read");
        if screen.matches(text.as_str()).count() >= 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    println!(
        "{}",
        serde_json::json!({ "step": "read", "screen": screen })
    );
    client
        .keys(None, session, pane, vec![PaneKey::CtrlC])
        .expect("keys");
    println!("{}", serde_json::json!({ "step": "ctrl-c", "pane": pane }));

    let stranger = ImkrClient::new(paired.host, paired.port, "00".repeat(32));
    let refused = stranger.state();
    println!(
        "{}",
        serde_json::json!({ "step": "stranger", "not_paired": matches!(refused, Err(ClientError::NotPaired)) })
    );
}
