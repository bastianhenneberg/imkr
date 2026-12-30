//! Answering `Request::Conversation`.

use std::thread;

use anyhow::Result;

use super::{App, ClientId, INBOX_LINES};
use crate::agent::{self, AgentState};
use crate::conversation::{Answer, Page, Query, Shown, Source};
use crate::layout::PaneId;
use crate::pane::Pane;
use crate::plain;
use crate::protocol::ServerMsg;

impl App {
    /// Answers connection `id` with the part of the conversation in pane
    /// `pane` that `query` asks for. Its transcript is read on a thread of
    /// its own: a long one would hold up every pane.
    pub(super) fn converse(&self, id: ClientId, pane: PaneId, query: Query) -> Result<()> {
        let Some(stream) = self.conns.get(&id) else {
            return Ok(());
        };
        let mut stream = stream.try_clone()?;
        let Some(asked) = self.panes.get(&pane) else {
            ServerMsg::Reply(Err(format!("no pane {pane}"))).write_to(&mut stream)?;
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
            ServerMsg::Reply(Ok(serde_json::to_value(shown)?)).write_to(&mut stream)?;
            return Ok(());
        };
        let read = asked.conversation.read();
        thread::spawn(move || {
            let reply = read
                .page(&path, &query)
                .and_then(|page| Ok(serde_json::to_value(Shown { page, ..shown })?))
                .map_err(|e| format!("{e:#}"));
            // The one who asked may have gone.
            let _ = ServerMsg::Reply(reply).write_to(&mut stream);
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

/// The last lines of `text` that have any, as `agent::tail` gives them.
fn end_of(text: &str) -> String {
    let text = plain::lines(text);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(INBOX_LINES)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::Asks;
    use crate::protocol::Request;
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
        app.conns.insert(1, there);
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
}
