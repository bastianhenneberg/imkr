//! Answering `Request::Conversation`.

use std::thread;

use anyhow::Result;

use super::{App, ClientId, INBOX_LINES};
use crate::agent::{self, AgentState};
use crate::conversation::{Answer, Page, Query, Shown, Source};
use crate::layout::PaneId;
use crate::pane::Pane;
use crate::plain;

impl App {
    /// Answers connection `id` with the part of the conversation in pane
    /// `pane` that `query` asks for. Its transcript is read on a thread of
    /// its own: a long one would hold up every pane.
    pub(super) fn converse(&self, id: ClientId, pane: PaneId, query: Query) -> Result<()> {
        let Some(conn) = self.conns.get(&id) else {
            return Ok(());
        };
        let Some(asked) = self.panes.get(&pane) else {
            conn.answer(Err(format!("no pane {pane}")))?;
            return Ok(());
        };
        let state = self.shown_state(pane);
        let mut shown = Shown {
            pane,
            agent: asked.program().filter(|_| state.is_some()),
            state: state.map(|state| state.name().to_owned()),
            source: Source::Transcript,
            meta: asked.meta().cloned(),
            asks: asked
                .asks
                .clone()
                .filter(|_| state == Some(AgentState::Blocked)),
            page: Page::default(),
        };
        let Some(path) = asked.transcript.clone() else {
            shown.source = Source::Screen;
            shown.page.fresh = true;
            shown.page.answer = answer_on_screen(asked, state);
            conn.answer(Ok(serde_json::to_value(shown)?))?;
            return Ok(());
        };
        let read = asked.conversation.read();
        let conn = conn.try_clone()?;
        thread::spawn(move || {
            let reply = read
                .page(&path, &query)
                .and_then(|page| Ok(serde_json::to_value(Shown { page, ..shown })?))
                .map_err(|e| format!("{e:#}"));
            // The one who asked may have gone.
            let _ = conn.answer(reply);
        });
        Ok(())
    }
}

/// What an agent without a transcript shows as its last words.
fn answer_on_screen(pane: &Pane, state: Option<AgentState>) -> Option<Answer> {
    let text = crate::pane::last_said(&pane.screen())?;
    Some(Answer {
        entry: String::new(),
        turn: String::new(),
        at: 0,
        text,
        cut: 0,
        done: state != Some(AgentState::Working),
    })
}

/// The words that ended the turn of an agent in `state`, from its
/// transcript: whole, also when its pane is too narrow for them or shows
/// something else. `None` for one that is not through: a blocked one's
/// screen has its question, and the options to answer it with.
pub(super) fn closing_words(pane: &Pane, state: AgentState) -> Option<String> {
    let through = matches!(
        state,
        AgentState::Done | AgentState::Idle | AgentState::Background
    );
    let answer = through.then(|| pane.conversation.closing()).flatten()?;
    Some(answer.text)
}

/// The last lines of what the agent in `pane` said when it is through, else
/// of its screen.
pub(super) fn last_lines(pane: &Pane, state: Option<AgentState>) -> String {
    match state.and_then(|state| closing_words(pane, state)) {
        Some(words) => end_of(&words),
        None => agent::tail(pane.screen().screen(), INBOX_LINES),
    }
}

/// How long the last lines may be together, in characters: every list of
/// panes carries them. More than the inbox has room for.
const LAST_LINES: usize = 2000;

/// The last lines of `text` that have any, as `agent::tail` gives them.
fn end_of(text: &str) -> String {
    let text = plain::lines(text);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let last = lines[lines.len().saturating_sub(INBOX_LINES)..].join("\n");
    let over = last.chars().count().saturating_sub(LAST_LINES);
    if over == 0 {
        return last;
    }
    let end: String = last.chars().skip(over + 1).collect();
    format!("…{end}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::Asks;
    use crate::protocol::{Request, ServerMsg};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    /// An app with a stand-in agent in pane 7 that ended a turn, as its
    /// transcript has it but not its screen.
    fn app_with_closed_turn(name: &str) -> App {
        let (mut app, _events) = App::for_test();
        let folder = crate::testdir::root().join(format!("app-conversation-{name}"));
        std::fs::create_dir_all(&folder).unwrap();
        let mut pane = crate::app::tests::stand_in("❯\u{a0}", &folder.join("got"));
        let path = folder.join("transcript.jsonl");
        let rows = [
            r#"{"type":"user","uuid":"a","message":{"content":"Build it"}}"#,
            r#"{"type":"assistant","uuid":"b","parentUuid":"a","message":{"id":"m","stop_reason":"end_turn","content":[{"type":"text","text":"Built.\n\nAll of it."}]}}"#,
        ];
        std::fs::write(&path, rows.join("\n") + "\n").unwrap();
        pane.transcript = Some(path);
        app.panes.insert(7, pane);
        app
    }

    fn wait_until_read(pane: &mut Pane) {
        let until = Instant::now() + Duration::from_secs(10);
        while pane.conversation.closing().is_none() {
            assert!(Instant::now() < until, "never read");
            pane.refresh_meta();
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Asks over a connection of its own, as a client does.
    fn asked(app: &mut App, pane: PaneId) -> Result<Shown, String> {
        let (mut here, there) = UnixStream::pair().unwrap();
        here.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        app.next_client_id = 1;
        app.connect(there).unwrap();
        app.converse(1, pane, Query::default()).unwrap();
        match ServerMsg::read_from(&mut here).unwrap().unwrap() {
            ServerMsg::Reply(reply) => reply.map(|shown| serde_json::from_value(shown).unwrap()),
            _ => panic!("not a reply"),
        }
    }

    #[test]
    fn a_request_is_answered_from_the_transcript_or_else_the_screen() {
        let mut app = app_with_closed_turn("asked");
        let shown = asked(&mut app, 7).unwrap();
        assert_eq!(shown.source, Source::Transcript);
        assert_eq!(shown.page.answer.unwrap().text, "Built.\n\nAll of it.");
        app.panes.get_mut(&7).unwrap().forget_transcript();
        let shown = asked(&mut app, 7).unwrap();
        assert_eq!((shown.source, shown.page.cursor), (Source::Screen, None));
        assert_eq!(asked(&mut app, 8), Err("no pane 8".to_owned()));
    }

    /// Like every other answer (#2054): what is not read waits in the
    /// outbox. Written by the main loop it would hold that up for a second,
    /// after which the socket gives up.
    #[test]
    fn one_that_asks_and_never_reads_does_not_hold_the_server_up() {
        let mut app = app_with_closed_turn("unread");
        app.panes.get_mut(&7).unwrap().forget_transcript();
        let (_here, there) = UnixStream::pair().unwrap();
        app.next_client_id = 1;
        app.connect(there).unwrap();
        // More than a socket holds.
        let longest = (0..3000).map(|_| {
            let asked = Instant::now();
            app.converse(1, 7, Query::default()).unwrap();
            asked.elapsed()
        });
        assert!(longest.max().unwrap() < Duration::from_millis(900));
    }

    #[test]
    fn only_an_agent_that_is_through_is_quoted_from_its_transcript() {
        let mut app = app_with_closed_turn("quoted");
        let pane = app.panes.get_mut(&7).unwrap();
        wait_until_read(pane);
        assert_eq!(
            last_lines(pane, Some(AgentState::Done)),
            "Built.\nAll of it."
        );
        // What it asks now is on its screen; the words are of the turn before.
        for state in [AgentState::Blocked, AgentState::Working, AgentState::Failed] {
            assert_eq!(closing_words(pane, state), None, "{state:?}");
        }
    }

    #[test]
    fn what_an_agent_asks_is_kept_until_it_goes_on() {
        let mut app = app_with_closed_turn("asks");
        let mut report = |state, asks: Option<Asks>| {
            let status = Request::Status {
                pane: 7,
                state: Some(state),
                session: None,
                transcript: None,
                reason: None,
                event: None,
                prompt: None,
                agent: None,
                asks,
                turn: None,
            };
            app.request(status).unwrap();
            app.panes[&7].asks.is_some()
        };
        assert!(report(AgentState::Blocked, Some(Asks::default())));
        // Claude Code tells of the same question a second time, without it.
        assert!(report(AgentState::Blocked, None));
        assert!(!report(AgentState::Working, None));
    }

    #[test]
    fn the_last_lines_have_no_control_characters() {
        let mut app = app_with_closed_turn("steer");
        let path = app.panes[&7].transcript.clone().unwrap();
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("All of it.", "All\\u001b]0;owned\\u0007 of it.");
        std::fs::write(&path, text).unwrap();
        let pane = app.panes.get_mut(&7).unwrap();
        wait_until_read(pane);
        let lines = last_lines(pane, Some(AgentState::Done));
        assert!(
            !lines.chars().any(|c| c != '\n' && c.is_control()),
            "{lines:?}"
        );
    }

    #[test]
    fn a_long_paragraph_is_seen_to_its_end_in_the_inbox() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = app_with_closed_turn("inbox");
        let words = format!("{} THE-END", "word ".repeat(60));
        let pane = app.panes.get_mut(&7).unwrap();
        let path = pane.transcript.clone().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("All of it.", &words)).unwrap();
        wait_until_read(pane);
        app.agents.insert(7, (AgentState::Done, Instant::now()));
        app.ws = crate::workspace::Workspace::new(7);
        for (width, height) in [(110, 40), (60, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| app.draw_inbox(frame, frame.area(), 0))
                .unwrap();
            let drawn = terminal.backend().to_string();
            assert!(drawn.contains("THE-END"), "{width}:\n{drawn}");
        }
    }

    #[test]
    fn the_last_lines_have_an_end() {
        let text = format!("{}\n\n{}THE-END", "a\n".repeat(50), "ä".repeat(40_000));
        let end = end_of(&text);
        assert_eq!(end.chars().count(), LAST_LINES);
        assert!(end.starts_with("…ä") && end.ends_with("THE-END"), "{end}");
        assert_eq!(end_of("one\n\n  two  \n"), "one\n  two  ");
    }

    #[test]
    fn a_wide_paragraph_is_seen_to_its_end_in_the_inbox() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = app_with_closed_turn("wide");
        let words = format!("{} THE-END", "世界和平".repeat(20));
        let pane = app.panes.get_mut(&7).unwrap();
        let path = pane.transcript.clone().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("All of it.", &words)).unwrap();
        wait_until_read(pane);
        app.agents.insert(7, (AgentState::Done, Instant::now()));
        app.ws = crate::workspace::Workspace::new(7);
        let mut terminal = Terminal::new(TestBackend::new(110, 40)).unwrap();
        terminal
            .draw(|frame| app.draw_inbox(frame, frame.area(), 0))
            .unwrap();
        let drawn = terminal.backend().to_string();
        assert!(drawn.contains("THE-END"));
    }
}
