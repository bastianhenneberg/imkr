//! Drives the core against a real `imkr remote` as the apps do, for
//! `tests/mobile_api.py`: pairs with the link over TLS, reads the state, types
//! into a pane, reads and watches the pane, stops it with Ctrl-C; a stranger's token and a
//! wrong certificate are refused; a pairing from before TLS moves to it.
//! Prints one JSON line per step for the script to check.
//!
//! Then it listens live and has IMKR (`imkr push test`) send events: one
//! while connected, one while away that comes after, once. Last, a keeper's
//! question arrives live by its number; the core reads it from the board
//! and answers it, once. And it dictates: a second of a tone goes to the
//! machine as a recording, which hands it to the speech-to-text service the
//! script set up, and its text comes back. It marks the session "later
//! at the computer" and puts a note on the notepad of its shell. Last it
//! watches the sessions live, starts a session with a shell in the home (it
//! comes as a change), splits its pane, opens a
//! window, and closes the window, a pane and the session.
//!
//! `cargo run -p imkr-mobile --example e2e -- LINK SESSION PROGRAM TEXT IMKR`:
//! types TEXT into the pane of SESSION that runs PROGRAM.

use imkr_mobile::{
    ClientError, CloseTarget, ImkrClient, Listener, LiveError, LiveEvent, NewSession, NotepadEdit,
    NoticeKind, Paired, PaneKey, PaneSplit, PaneUpdate, PaneWatch, SessionStarts, StateWatch, pair,
    parse_pair_link, upgrade_to_tls,
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [link, session, program, text, imkr] = args.as_slice() else {
        eprintln!("usage: e2e LINK SESSION PROGRAM TEXT IMKR");
        std::process::exit(2);
    };
    // The page's address, in front of the link: where an app paired before TLS talks to.
    let page_at = link
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/'))
        .and_then(|(authority, _)| authority.rsplit_once(':'))
        .map(|(host, port)| (host.to_owned(), port.parse::<u16>().expect("a port")))
        .expect("the page's address");
    let link = parse_pair_link(link).expect("a pairing link");
    let paired = pair(link.clone(), "Pixel e2e").expect("paired");
    println!(
        "{}",
        serde_json::json!({ "step": "paired", "name": paired.name, "machine": paired.machine,
                            "token_len": paired.token.len(), "host": paired.host,
                            "port": paired.port, "fingerprint": paired.fingerprint })
    );
    // The code was good once.
    let again = pair(link, "again");
    println!(
        "{}",
        serde_json::json!({ "step": "pair again", "wrong_code": matches!(again, Err(ClientError::WrongCode { .. })),
                            "error": again.err().map(|e| e.to_string()) })
    );

    let client = ImkrClient::new(paired.clone());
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
                "id": p.id, "program": p.program, "dir": p.dir, "window": p.window,
                "rect": p.rect.map(|r| [r.x, r.y, r.w, r.h]) })).collect::<Vec<_>>()) })
    );
    let pane = found
        .and_then(|s| s.panes.iter().find(|p| p.program == *program))
        .expect("the pane")
        .id;
    client
        .send(None, session, pane, text, true, false)
        .expect("sent");
    println!("{}", serde_json::json!({ "step": "sent", "pane": pane }));

    // Typed, echoed and repeated by `cat`: the pane's text has it twice.
    let mut screen = String::new();
    for _ in 0..30 {
        screen = client.read(None, session, pane, None).expect("read").text;
        if screen.matches(text.as_str()).count() >= 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    println!(
        "{}",
        serde_json::json!({ "step": "read", "screen": screen })
    );
    // Watched live over TLS: the whole screen first, the text typed on it.
    let watch = PaneWatch::new(paired.clone(), None, session, pane, None);
    let watched = match watch.next() {
        Ok(Some(PaneUpdate::Screen { screen })) => screen.text,
        other => format!("{other:?}"),
    };
    watch.stop();
    println!(
        "{}",
        serde_json::json!({ "step": "watch", "screen": watched, "stopped": watch.next() == Ok(None) })
    );
    typed_direct(&client, session, pane);
    cleared(&client, session, pane);
    // The wheel over the pane: `cat` does not take the mouse, so nothing goes in.
    let scrolled = client.scroll(None, session, pane, 3);
    println!(
        "{}",
        serde_json::json!({ "step": "scroll", "ok": scrolled.is_ok(), "scrolled": scrolled.ok() })
    );
    client
        .keys(None, session, pane, vec![PaneKey::CtrlC], false)
        .expect("keys");
    println!("{}", serde_json::json!({ "step": "ctrl-c", "pane": pane }));
    refusals(&paired);
    upgrade(&paired, page_at);
    live(&paired, imkr);
    questions(&paired, imkr, session);
    dictate(&paired);
    later_and_notes(&client, session);
    sessions(&client, &paired);
}

/// A session with a shell in the home, its pane split below and into a
/// new window; then the window, a pane and the session closed. Each step
/// with the panes the state lists for it afterwards.
fn sessions(client: &ImkrClient, paired: &Paired) {
    let listed = |name: &str| -> Option<Vec<(u64, u8)>> {
        let state = client.state().ok()?;
        let found = state.machines[0].sessions.iter().find(|s| s.name == name)?;
        Some(found.panes.iter().map(|p| (p.id, p.window)).collect())
    };
    let folders = client.folders(None, "~");
    println!(
        "{}",
        serde_json::json!({ "step": "folders", "dirs": folders.as_ref().ok(),
            "error": folders.err().map(|e| e.to_string()) })
    );
    // The sessions watched live over TLS: all of them first, then the one
    // started below as a change, without asking again.
    let live = std::sync::Arc::new(StateWatch::new(paired.clone()));
    let first = live.next().expect("the state live").expect("not stopped");
    let names = |state: &imkr_mobile::State| -> Vec<String> {
        state.machines[0]
            .sessions
            .iter()
            .map(|s| s.name.clone())
            .collect()
    };
    let before = names(&first);
    let stopper = live.clone();
    // Should the change never come: not waiting forever.
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(20));
        stopper.stop();
    });
    let started = client
        .start_session(NewSession {
            host: None,
            dir: "~".into(),
            name: Some("corenew".into()),
            starts: SessionStarts::Shell,
            message: None,
        })
        .expect("started");
    println!(
        "{}",
        serde_json::json!({ "step": "start", "session": started.session, "pane": started.pane,
            "asking": started.asking, "panes": listed("corenew") })
    );
    let since = std::time::Instant::now();
    let mut after = Vec::new();
    while let Ok(Some(state)) = live.next() {
        after = names(&state);
        if after.iter().any(|n| n == "corenew") {
            break;
        }
    }
    let seconds = since.elapsed().as_secs_f64();
    live.stop();
    println!(
        "{}",
        serde_json::json!({ "step": "state live", "before": before, "after": after,
            "seconds": seconds, "device": first.device })
    );
    let below = client
        .split(None, "corenew", started.pane, PaneSplit::Below)
        .expect("split");
    let window = client
        .split(None, "corenew", started.pane, PaneSplit::Window)
        .expect("window");
    println!(
        "{}",
        serde_json::json!({ "step": "split", "below": [below.pane, below.window],
            "window": [window.pane, window.window], "panes": listed("corenew") })
    );
    let closed_window = client.shut(
        None,
        "corenew",
        CloseTarget::Window {
            window: window.window,
        },
    );
    let closed_pane = client.shut(None, "corenew", CloseTarget::Pane { pane: below.pane });
    let last = client.shut(None, "corenew", CloseTarget::Pane { pane: started.pane });
    let after = listed("corenew");
    let closed_session = client.shut(None, "corenew", CloseTarget::Session);
    let running = client.state().ok().map(|state| {
        state.machines[0]
            .sessions
            .iter()
            .any(|s| s.name == "corenew")
    });
    println!(
        "{}",
        serde_json::json!({ "step": "close", "window": closed_window.is_ok(),
            "pane": closed_pane.is_ok(), "last": last.err().map(|e| e.to_string()),
            "panes": after, "session": closed_session.is_ok(), "running": running })
    );
}

/// Marks SESSION "later at the computer" from the device and reads the
/// mark back in the state; it stays for the script to see in `imkr ls`.
/// Puts a note on the notepad of SESSION's shell and reads the pad back.
fn later_and_notes(client: &ImkrClient, session: &str) {
    let marked = client.set_later(None, session, true);
    let later = client.state().ok().and_then(|state| {
        state.machines[0]
            .sessions
            .iter()
            .find(|s| s.name == session)
            .and_then(|s| s.later.clone())
    });
    println!(
        "{}",
        serde_json::json!({ "step": "later", "marked": marked.is_ok(),
            "by": later.as_ref().map(|l| l.by.clone()), "at": later.map(|l| l.at) })
    );
    let shell = client.state().ok().and_then(|state| {
        let found = state.machines[0]
            .sessions
            .iter()
            .find(|s| s.name == session)?;
        found.panes.iter().find(|p| p.program == "sh").map(|p| p.id)
    });
    let Some(shell) = shell else {
        println!("{}", serde_json::json!({ "step": "notes", "shell": null }));
        return;
    };
    let added = client.notepad(
        None,
        session,
        shell,
        Some(NotepadEdit::Add {
            text: "note from the core".into(),
        }),
    );
    let read = client.notepad(None, session, shell, None);
    let counted = client.state().ok().and_then(|state| {
        let found = state.machines[0]
            .sessions
            .iter()
            .find(|s| s.name == session)?;
        found.panes.iter().find(|p| p.id == shell).map(|p| p.notes)
    });
    println!(
        "{}",
        serde_json::json!({ "step": "notes", "shell": shell, "added": added.is_ok(),
            "notes": read.map(|n| n.into_iter().map(|n| n.text).collect::<Vec<_>>()).ok(),
            "counted": counted })
    );
}

/// Asks whether the machine dictates, then sends it a second of a square
/// wave near 440 Hz at 16 kHz, as the app records it, over TLS.
fn dictate(paired: &Paired) {
    let client = ImkrClient::new(paired.clone());
    let pcm: Vec<u8> = (0..16_000)
        .flat_map(|i| {
            let sample: i16 = if (i / 18) % 2 == 0 { 8000 } else { -8000 };
            sample.to_le_bytes()
        })
        .collect();
    let on = client.dictation();
    let text = client.dictate(pcm, 16_000);
    println!(
        "{}",
        serde_json::json!({ "step": "dictate", "on": on.ok(), "text": text.as_ref().ok(),
                            "error": text.err().map(|e| e.to_string()) })
    );
}

/// Listens for questions while IMKR adds one to SESSION's board, reads it
/// with the core and answers it over TLS; a second answer is refused.
fn questions(paired: &Paired, imkr: &str, session: &str) {
    let listener = Listener::new(paired.clone(), vec![NoticeKind::Question], None);
    let connected = listener.next();
    let asked = "Delete the old branch before the release, or keep it until Volker checked?";
    let added = std::process::Command::new(imkr)
        .args(["-s", session, "question", "add", "--from", "bee api-fix"])
        .args(["--recommend", "keep it", asked])
        .output()
        .expect("imkr question add");
    let notice = match listener.next() {
        Ok(LiveEvent::Notified { notice }) => Some(notice),
        _ => None,
    };
    listener.stop();
    let client = ImkrClient::new(paired.clone());
    let id = notice.as_ref().and_then(|n| n.question).unwrap_or(0);
    let board = client.questions(None, session);
    let text = board
        .as_ref()
        .ok()
        .and_then(|b| b.open.iter().find(|q| q.id == id))
        .map(|q| (q.text.clone(), q.recommend.clone()));
    let answer = "Keep it; \"until\" Friday,\nthen delete it.";
    let answered = client.answer_question(None, session, id, answer);
    let again = client.answer_question(None, session, id, "No.");
    let after = client.questions(None, session).ok().and_then(|b| {
        b.answered
            .into_iter()
            .find(|q| q.id == id)
            .map(|q| (q.answer, q.answered_by))
    });
    println!(
        "{}",
        serde_json::json!({ "step": "questions",
            "connected": matches!(connected, Ok(LiveEvent::Connected { .. })),
            "added": String::from_utf8_lossy(&added.stdout).trim(),
            "kind_question": notice.as_ref().is_some_and(|n| n.kind == NoticeKind::Question),
            "id": id, "notice_text": notice.map(|n| n.text),
            "text_matches": text.as_ref().is_some_and(|(t, _)| t == asked),
            "recommend": text.and_then(|(_, r)| r),
            "answered": answered.is_ok(),
            "again_refused": matches!(&again, Err(ClientError::Server { status: 409, .. })),
            "answer_kept": after.as_ref().and_then(|a| a.0.clone()) == Some(answer.to_owned()),
            "answered_by": after.and_then(|a| a.1) })
    );
}

/// Listens as the apps do, while `imkr push test` sends events.
fn live(paired: &Paired, imkr: &str) {
    let push_test = || {
        let out = std::process::Command::new(imkr)
            .args(["push", "test"])
            .output()
            .expect("imkr push test");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let notified = |listener: &Listener| match listener.next() {
        Ok(LiveEvent::Notified { notice }) => Some((notice.id, notice.kind == NoticeKind::Test)),
        _ => None,
    };
    let waiting = vec![NoticeKind::Waiting];
    let first = Listener::new(paired.clone(), waiting.clone(), None);
    let connected = first.next();
    let said = push_test();
    let got = notified(&first);
    first.stop();
    let stopped = first.next();
    println!(
        "{}",
        serde_json::json!({ "step": "live", "connected": matches!(connected, Ok(LiveEvent::Connected { .. })),
            "push_test": said, "id": got.and_then(|g| g.0), "test": got.is_some_and(|g| g.1),
            "stopped": stopped == Err(LiveError::Stopped) })
    );
    // Away: an event happens. Back with the last id: it comes, once.
    let after = got.and_then(|g| g.0);
    push_test();
    let back = Listener::new(paired.clone(), waiting.clone(), after);
    let at = back.next();
    let missed = notified(&back);
    let again = Listener::new(paired.clone(), waiting, missed.and_then(|m| m.0));
    let again_at = again.next();
    push_test();
    let next = notified(&again);
    // The newer connection of the device ended the older one.
    let older = back.next();
    println!(
        "{}",
        serde_json::json!({ "step": "live back",
            "at": match at { Ok(LiveEvent::Connected { at }) => Some(at), _ => None },
            "missed": missed.and_then(|m| m.0),
            "again_at": match again_at { Ok(LiveEvent::Connected { at }) => Some(at), _ => None },
            "next": next.and_then(|n| n.0),
            "older_lost": matches!(older, Ok(LiveEvent::Lost { .. })) })
    );
}

/// A stranger's token, and the right token with another certificate pinned.
fn refusals(paired: &Paired) {
    let stranger = ImkrClient::new(Paired {
        token: "00".repeat(32),
        ..paired.clone()
    });
    let refused = stranger.state();
    println!(
        "{}",
        serde_json::json!({ "step": "stranger", "not_paired": matches!(refused, Err(ClientError::NotPaired)) })
    );

    // The right token, but another certificate pinned: refused before a byte is sent.
    let other = ImkrClient::new(Paired {
        fingerprint: Some("00".repeat(32)),
        ..paired.clone()
    });
    let refused = other.state();
    println!(
        "{}",
        serde_json::json!({ "step": "wrong certificate",
            "refused": matches!(refused, Err(ClientError::WrongCertificate { .. })),
            "error": refused.err().map(|e| e.to_string()) })
    );
}

/// A phone paired before TLS, as it keeps the pairing: the page's address
/// `page_at`, no fingerprint. It moves to TLS, to the certificate of the link.
fn upgrade(paired: &Paired, page_at: (String, u16)) {
    let before = Paired {
        host: page_at.0,
        port: page_at.1,
        fingerprint: None,
        ..paired.clone()
    };
    let plain = ImkrClient::new(before.clone()).state().map(|s| s.machine);
    let moved = upgrade_to_tls(before)
        .expect("moved")
        .expect("an imkr with TLS");
    let state = ImkrClient::new(moved.clone())
        .state()
        .expect("state over TLS");
    println!(
        "{}",
        serde_json::json!({ "step": "upgrade", "plain_state": plain.ok(),
            "host": moved.host, "port": moved.port, "fingerprint": moved.fingerprint,
            "same_as_link": moved.fingerprint == paired.fingerprint,
            "tls_state": state.machine,
            "again": upgrade_to_tls(moved).expect("nothing to do").is_some() })
    );
}

/// Typed straight in, as the phone's direct mode does: text, a Backspace
/// that takes its last character back, Enter. `cat` repeats the line.
/// Shorter than the pane is wide: at its edge a terminal erases the
/// character before the last (pending wrap), xterm as well.
fn typed_direct(client: &ImkrClient, session: &str, pane: u64) {
    client
        .send(None, session, pane, "bs-ok-x", false, false)
        .expect("typed");
    client
        .keys(
            None,
            session,
            pane,
            vec![PaneKey::Backspace, PaneKey::Enter],
            false,
        )
        .expect("backspace, enter");
    let mut direct = String::new();
    for _ in 0..30 {
        direct = client.read(None, session, pane, None).expect("read").text;
        if direct.lines().filter(|l| l.trim_end() == "bs-ok-").count() >= 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    println!(
        "{}",
        serde_json::json!({ "step": "direct", "screen": direct })
    );
}

/// The key bar's Clear: Ctrl-L reaches the pane as form feed. `cat`'s
/// terminal echoes it as `^L` behind the text typed before it.
fn cleared(client: &ImkrClient, session: &str, pane: u64) {
    client
        .send(None, session, pane, "ff-ok", false, false)
        .expect("typed");
    client
        .keys(
            None,
            session,
            pane,
            vec![PaneKey::CtrlL, PaneKey::Enter],
            false,
        )
        .expect("ctrl-l, enter");
    let mut screen = String::new();
    for _ in 0..30 {
        screen = client.read(None, session, pane, None).expect("read").text;
        if screen.lines().any(|l| l.trim_end() == "ff-ok^L") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    println!(
        "{}",
        serde_json::json!({ "step": "ctrl-l", "screen": screen })
    );
}
