//! What agents ask the user's leave for, each held by its own waiting hook.
//!
//! Claude Code runs its `PermissionRequest` hook while the dialog is up and
//! takes the first answer, the hook's or the one typed in the terminal. The
//! hook keeps its connection open until somebody answers; that connection is
//! the request. Several can be open in one pane (two subagents), so nothing
//! here speaks of "the" request of a pane: every answer names the one it was
//! shown, and none is ever guessed.

use std::time::{Duration, Instant};

use super::{App, ClientId};
use crate::conversation::{self, Asks};
use crate::layout::PaneId;
use crate::pane::Pane;
use crate::protocol;

/// A request somebody may still answer.
pub(super) struct Approval {
    /// Drawn at random for each: two that ask the same are two.
    pub id: String,
    pub pane: PaneId,
    /// The waiting hook.
    pub conn: ClientId,
    pub asks: Asks,
    /// When its command would be ended, in milliseconds.
    pub timeout: Option<u64>,
    pub came: Instant,
    /// When a dialog was last in sight in its pane, at first when it came.
    pub sight: Instant,
}

/// Why an answer does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// Answered, given up, or never there.
    Gone,
    /// Something went into its pane since: it is being answered there.
    InTheTerminal,
    /// Its dialog is not the one on the screen, or not for sure.
    NotInSight,
}

#[derive(Default)]
pub(super) struct Approvals {
    open: Vec<Approval>,
}

/// The tool that can be allowed here. Of it alone the dialog proves what it
/// asks (`conversation::shown`); a changed file, a page to fetch and the
/// tools of an MCP server do not yet, they are answered in the terminal.
const TOOL: &str = "Bash";

/// Whether a yes or no given here can answer `asks`: a command of which
/// nothing was cut off.
fn by_button(asks: &Asks) -> bool {
    asks.tool == TOOL && asks.command().is_some() && asks.cut == 0
}

impl Approvals {
    pub fn add(&mut self, asked: Approval) {
        self.open.push(asked);
    }

    pub fn all(&self) -> impl Iterator<Item = &Approval> {
        self.open.iter()
    }

    /// Those open in `pane`, the oldest first.
    pub fn of(&self, pane: PaneId) -> impl Iterator<Item = &Approval> {
        self.open.iter().filter(move |a| a.pane == pane)
    }

    /// The one in `pane` whose dialog `shown` is (`conversation::shown`).
    /// None of two that ask the same: which it is nobody can tell.
    fn in_dialog(&self, pane: PaneId, shown: Option<&Asks>) -> Option<&Approval> {
        let shown = shown?;
        let mut same = self.of(pane).filter(|a| a.asks.uses_the_same(shown));
        same.next().filter(|_| same.next().is_none())
    }

    /// Takes the request `id` of `pane` out to answer it, once: the hook
    /// that waits for it. `touched` is when something last went into that
    /// pane (`Pane::touched`), `shown` what its dialog asks.
    pub fn take(
        &mut self,
        pane: PaneId,
        id: &str,
        touched: Option<Instant>,
        shown: Option<&Asks>,
    ) -> Result<ClientId, Refused> {
        let at = self
            .open
            .iter()
            .position(|a| a.pane == pane && a.id == id)
            .ok_or(Refused::Gone)?;
        let asked = &self.open[at];
        if touched.is_some_and(|touched| touched >= asked.came) {
            return Err(Refused::InTheTerminal);
        }
        if self.in_dialog(pane, shown).is_none_or(|a| a.id != id) {
            return Err(Refused::NotInSight);
        }
        Ok(self.open.remove(at).conn)
    }

    /// Gives up every request `over` says so of; their hooks, to let go.
    pub fn give_up(&mut self, over: impl Fn(&Approval) -> bool) -> Vec<ClientId> {
        self.open
            .extract_if(.., |a| over(a))
            .map(|a| a.conn)
            .collect()
    }

    /// The connection is gone, and its request with it: answered in the
    /// terminal, ended with Esc, or the agent is no more.
    pub fn hung_up(&mut self, conn: ClientId) {
        self.open.retain(|a| a.conn != conn);
    }
}

/// How long a hook waits for the user. Claude Code ends it after the time
/// `imkr hooks --install` sets, a little later.
pub const WAITS: Duration = Duration::from_secs(590);

/// How long a request stays open with no dialog in sight that could be its
/// own. The hook runs before its dialog is drawn, and a screen is at times
/// seen half drawn; nothing can be answered meanwhile. Claude Code does not
/// tell a hook that its dialog was answered (2.1.357), so this ends it.
const UNSEEN: Duration = Duration::from_secs(10);

impl App {
    /// Holds connection `id`, an agent's hook, until the user answers what it
    /// asks, or lets it go at once where nobody can: its dialog decides.
    pub(super) fn ask_leave(
        &mut self,
        id: ClientId,
        pane: PaneId,
        agent: Option<&str>,
        asks: Asks,
        timeout: Option<u64>,
        subagent: Option<String>,
    ) {
        let elsewhere = !self.panes.contains_key(&pane) || self.foreign_hook(pane, agent).is_some();
        // The dialog of a subagent is not shown while its hook waits, so
        // the terminal would seem to do nothing.
        if elsewhere || subagent.is_some() || !by_button(&asks) {
            return self.let_go(id);
        }
        let Ok(token) = crate::remote::random_bytes() else {
            return self.let_go(id);
        };
        let token = u64::from_be_bytes(token);
        self.approvals.add(Approval {
            id: format!("{token:016x}"),
            pane,
            conn: id,
            asks,
            timeout,
            came: Instant::now(),
            sight: Instant::now(),
        });
    }

    /// The request in `pane` that can be answered now: its dialog, and no
    /// other, is on the screen.
    pub(super) fn leave_asked(&self, pane: PaneId) -> Option<&Approval> {
        let p = self.panes.get(&pane)?;
        let shown = conversation::shown(&p.asked, &p.screen())?;
        let asked = self.approvals.in_dialog(pane, Some(shown))?;
        let touched = p.touched().is_some_and(|at| at >= asked.came);
        (!touched).then_some(asked)
    }

    /// Gives the user's answer to the request `id` of `pane`, and only that.
    pub(super) fn give_leave(
        &mut self,
        pane: PaneId,
        id: &str,
        allow: bool,
        by: &str,
    ) -> protocol::Reply {
        let p = self.panes.get(&pane).ok_or(format!("no pane {pane}"))?;
        let shown = conversation::shown(&p.asked, &p.screen());
        let what = self.approvals.of(pane).find(|a| a.id == id);
        let what = what.map(|a| format!("{}: {}", a.asks.tool, a.asks.input));
        let hook = self
            .approvals
            .take(pane, id, p.touched(), shown)
            .map_err(|why| {
                match why {
                    Refused::Gone => "that request is no longer open, nothing sent",
                    Refused::InTheTerminal => "it is being answered in the terminal, nothing sent",
                    Refused::NotInSight => "its dialog is not on the screen now, nothing sent",
                }
                .to_owned()
            })?;
        let sent = self.conns.get(&hook).is_some_and(|conn| {
            conn.answer(Ok(serde_json::json!({ "allow": allow })))
                .is_ok()
        });
        if !sent {
            return Err("the agent no longer waits, nothing sent".into());
        }
        let verb = if allow { "allowed" } else { "denied" };
        eprintln!(
            "{verb} by {by:?}: request {id} of pane {pane}, {:?}",
            what.unwrap_or_default()
        );
        // Sent is not taken: the terminal may have been faster.
        Ok(serde_json::json!({ "sent": true }))
    }

    /// Lets go the hooks whose request is over: touched in its pane, its
    /// dialog gone, or open too long. The state of the agent does not say so:
    /// it is from a look before, or from before the dialog was drawn.
    pub(super) fn check_approvals(&mut self) {
        for asked in &mut self.approvals.open {
            let p = self.panes.get(&asked.pane);
            // Any dialog: its own may wait behind the one in sight.
            if p.is_some_and(|p| conversation::shown(&p.asked, &p.screen()).is_some()) {
                asked.sight = Instant::now();
            }
        }
        let over: Vec<String> = self
            .approvals
            .all()
            .filter(|a| {
                let touched = self.panes.get(&a.pane).map(Pane::touched);
                touched.is_none_or(|at| at.is_some_and(|at| at >= a.came))
                    || a.sight.elapsed() >= UNSEEN
                    || a.came.elapsed() >= WAITS
            })
            .map(|a| a.id.clone())
            .collect();
        self.end_waits(|a| over.contains(&a.id));
    }

    fn end_waits(&mut self, over: impl Fn(&Approval) -> bool) {
        for hook in self.approvals.give_up(over) {
            self.let_go(hook);
        }
    }

    /// Ends the wait of `hook` without an answer. One that is gone already
    /// needs none.
    fn let_go(&self, hook: ClientId) {
        if let Some(conn) = self.conns.get(&hook) {
            let _ = conn.answer(Ok(serde_json::json!({ "allow": null })));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(id: &str, conn: ClientId, came: Instant) -> Approval {
        Approval {
            id: id.into(),
            pane: 3,
            conn,
            asks: Asks {
                tool: "Bash".into(),
                input: format!("touch {id}"),
                ..Asks::default()
            },
            timeout: None,
            came,
            sight: came,
        }
    }

    fn touch(what: &str) -> Asks {
        asked(what, 0, Instant::now()).asks
    }

    /// Two ask at once: a yes is for the one it names, whichever came first,
    /// while that one's dialog is up, and only once.
    #[test]
    fn an_answer_is_for_the_request_it_names() {
        let now = Instant::now();
        let mut open = Approvals::default();
        open.add(asked("one", 11, now));
        open.add(asked("two", 12, now));
        let two = touch("two");
        for shown in [None, Some(&touch("one")), Some(&touch("three"))] {
            assert_eq!(open.take(3, "two", None, shown), Err(Refused::NotInSight));
        }
        assert_eq!(open.take(3, "two", None, Some(&two)), Ok(12));
        assert_eq!(open.take(3, "two", None, Some(&two)), Err(Refused::Gone));
        let left: Vec<_> = open.of(3).map(|a| a.id.as_str()).collect();
        assert_eq!(left, ["one"]);
        let one = touch("one");
        assert_eq!(open.take(4, "one", None, Some(&one)), Err(Refused::Gone));
        assert_eq!(open.take(3, "", None, Some(&one)), Err(Refused::Gone));
        assert_eq!(open.take(3, "one", None, Some(&one)), Ok(11));
    }

    /// The same command twice: the dialog is one of them, and nobody can say
    /// which.
    #[test]
    fn of_two_that_ask_the_same_neither_can_be_answered() {
        let now = Instant::now();
        let mut open = Approvals::default();
        for (id, conn) in [("one", 11), ("two", 12)] {
            let mut same = asked(id, conn, now);
            same.asks = touch("same");
            open.add(same);
        }
        let same = touch("same");
        for id in ["one", "two"] {
            assert_eq!(
                open.take(3, id, None, Some(&same)),
                Err(Refused::NotInSight)
            );
        }
        open.hung_up(11);
        assert_eq!(open.take(3, "two", None, Some(&same)), Ok(12));
    }

    #[test]
    fn what_is_typed_in_the_pane_goes_before_a_button() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let mut open = Approvals::default();
        open.add(asked("one", 11, now));
        assert_eq!(
            open.take(3, "one", Some(later), Some(&touch("one"))),
            Err(Refused::InTheTerminal)
        );
        // Typed before it came: the prompt that led to it.
        open.add(asked("two", 12, later));
        assert_eq!(open.take(3, "two", Some(now), Some(&touch("two"))), Ok(12));
    }

    #[test]
    fn a_hook_that_hung_up_or_was_let_go_asks_nothing() {
        let now = Instant::now();
        let mut open = Approvals::default();
        for (id, conn) in [("one", 11), ("two", 12), ("three", 13)] {
            open.add(asked(id, conn, now));
        }
        open.hung_up(12);
        assert_eq!(open.take(3, "two", None, None), Err(Refused::Gone));
        assert_eq!(open.give_up(|a| a.conn == 13), [13]);
        assert_eq!(open.take(3, "three", None, None), Err(Refused::Gone));
        assert_eq!(open.take(3, "one", None, Some(&touch("one"))), Ok(11));
    }

    use std::os::unix::net::UnixStream;

    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    use crate::agent::AgentState;
    use crate::app::AppEvent;
    use crate::protocol::{ClientMsg, Request, ServerMsg};

    /// An app with an agent in pane 0 that waits for the user.
    fn blocked(name: &str) -> App {
        let dir = crate::testdir::root().join(format!("imkr-leave-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut app, rx) = App::for_test();
        std::mem::forget(rx);
        let pane = crate::app::tests::stand_in("❯ ", &dir.join("got"));
        app.panes.insert(0, pane);
        let state = (AgentState::Blocked, Instant::now());
        app.agents.insert(0, state);
        app
    }

    fn bash(command: &str) -> Asks {
        Asks {
            tool: "Bash".into(),
            input: command.into(),
            ..Asks::default()
        }
    }

    /// Claude Code's dialog for `command`, all there is on the screen.
    fn draw(app: &App, command: &str) {
        let (line, dashes) = ("─".repeat(40), "╌".repeat(40));
        let text = format!(
            "\x1b[2J\x1b[H{line}\r\n Bash command\r\n{dashes}\r\n {command}\r\n{dashes}\r\n \
             Do you want to proceed?\r\n ❯ 1. Yes\r\n   2. No\r\n"
        );
        app.panes[&0].show(text.as_bytes());
    }

    /// The dialog is gone, the agent goes on.
    fn undraw(app: &App) {
        app.panes[&0].show(b"\x1b[2J\x1b[HWorking\xe2\x80\xa6");
    }

    /// Makes the requests `by` older, as if nothing had changed since.
    fn wait(app: &mut App, by: Duration) {
        for asked in &mut app.approvals.open {
            asked.came = asked.came.checked_sub(by).unwrap();
            asked.sight = asked.sight.checked_sub(by).unwrap();
        }
    }

    /// A hook that asks to run `command`, with its dialog up: its end of the
    /// connection.
    fn hook(app: &mut App, command: &str) -> UnixStream {
        draw(app, command);
        waiting(app, command)
    }

    /// The same before its dialog is drawn.
    fn waiting(app: &mut App, command: &str) -> UnixStream {
        app.panes.get_mut(&0).unwrap().note_asked(bash(command));
        let (hook, server) = UnixStream::pair().unwrap();
        // A test that fails must not wait for ever.
        hook.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let id = app.next_client_id;
        app.connect(server).unwrap();
        let ask = Request::AskLeave {
            pane: 0,
            agent: None,
            asks: bash(command),
            timeout: None,
            subagent: None,
        };
        app.handle(AppEvent::ClientMsg(id, ClientMsg::Request(ask)));
        hook
    }

    fn told(hook: &mut UnixStream) -> serde_json::Value {
        match ServerMsg::read_from(hook) {
            Ok(Some(ServerMsg::Reply(Ok(reply)))) => reply["allow"].clone(),
            other => panic!("no answer: {other:?}"),
        }
    }

    fn id_of(app: &App, command: &str) -> String {
        let mut open = app.approvals.of(0);
        open.find(|a| a.asks.input == command).unwrap().id.clone()
    }

    /// Two ask at once: the yes reaches the hook whose command was shown,
    /// the other one goes on waiting.
    #[test]
    fn a_yes_reaches_only_the_hook_it_was_given_to() {
        let mut app = blocked("two");
        let (mut first, mut second) = (hook(&mut app, "touch a"), hook(&mut app, "touch b"));
        let (a, b) = (id_of(&app, "touch a"), id_of(&app, "touch b"));
        assert!(a != b && a.len() == 16, "{a} {b}");
        let early = app.give_leave(0, &a, true, "test").unwrap_err();
        assert!(early.contains("not on the screen"), "{early}");
        assert_eq!(app.leave_asked(0).unwrap().id, b);
        app.give_leave(0, &b, true, "test").unwrap();
        assert_eq!(told(&mut second), true);
        app.check_approvals();
        assert!(app.give_leave(0, &b, true, "test").is_err(), "only once");
        draw(&app, "touch a");
        app.give_leave(0, &a, false, "test").unwrap();
        assert_eq!(told(&mut first), false);
    }

    /// Whatever way something goes into its pane, it may be the answer: the
    /// hook lets go and says nothing, so the dialog there decides.
    #[test]
    fn what_goes_into_the_pane_lets_the_hook_go_without_an_answer() {
        let request = |request: serde_json::Value| {
            ClientMsg::Request(serde_json::from_value(request).unwrap())
        };
        let mut app = blocked("typed");
        let (_tap, server) = UnixStream::pair().unwrap();
        let tap = app.next_client_id;
        app.connect(server).unwrap();
        app.taps.insert(tap, 0);
        let send = serde_json::json!({ "cmd": "send", "pane": 0, "text": "1", "enter": false });
        let keys =
            serde_json::json!({ "cmd": "keys", "pane": 0, "keys": ["down"], "for_the_user": true });
        let ways: [(&str, ClientMsg); 3] = [
            ("imkr send", request(send)),
            ("keys of the user", request(keys)),
            ("a tap", ClientMsg::Input(b"1".to_vec())),
        ];
        for (way, typed) in ways {
            let mut waits = hook(&mut app, way);
            let id = id_of(&app, way);
            app.handle(AppEvent::ClientMsg(tap, typed));
            let late = app.give_leave(0, &id, true, "test").unwrap_err();
            assert!(late.contains("in the terminal"), "{way}: {late}");
            app.check_approvals();
            assert!(told(&mut waits).is_null(), "{way}");
        }
        let mut waits = hook(&mut app, "submit");
        app.panes.get_mut(&0).unwrap().submit("").unwrap();
        app.check_approvals();
        assert!(told(&mut waits).is_null());
    }

    /// The pointer passes, the terminal answers a query: nobody decided.
    #[test]
    fn what_answers_nothing_leaves_the_request_open() {
        let mut app = blocked("aside");
        let mut waits = hook(&mut app, "touch a");
        app.panes[&0].show(b"\x1b[?1003h\x1b[?1006h");
        let inner = ratatui::layout::Rect::new(0, 0, 60, 12);
        let mouse = |app: &mut App, kind| {
            let event = MouseEvent {
                kind,
                column: 3,
                row: 3,
                modifiers: KeyModifiers::NONE,
            };
            assert!(app.forward_mouse(0, event, inner).unwrap());
            app.check_approvals();
        };
        for kind in [MouseEventKind::Moved, MouseEventKind::ScrollUp] {
            mouse(&mut app, kind);
            assert_eq!(app.approvals.all().count(), 1, "{kind:?}");
        }
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left));
        assert!(told(&mut waits).is_null());
    }

    /// Answered some way imkr does not see: the dialog is gone, and a yes
    /// with it at once. A screen seen half drawn ends nothing.
    #[test]
    fn a_request_ends_when_its_dialog_is_gone() {
        let mut app = blocked("went-on");
        let mut asks = hook(&mut app, "touch a");
        let id = id_of(&app, "touch a");
        app.check_approvals();
        undraw(&app);
        assert!(app.leave_asked(0).is_none());
        let late = app.give_leave(0, &id, true, "test").unwrap_err();
        assert!(late.contains("not on the screen"), "{late}");
        app.check_approvals();
        draw(&app, "touch a");
        wait(&mut app, UNSEEN);
        app.check_approvals();
        assert!(app.leave_asked(0).is_some());
        undraw(&app);
        wait(&mut app, UNSEEN);
        app.check_approvals();
        assert!(told(&mut asks).is_null());
        assert_eq!(app.approvals.all().count(), 0);
    }

    /// Measured: the hook ran up to 90 ms before the dialog was drawn, and
    /// the agent's state was still the one of the look before.
    #[test]
    fn a_request_waits_for_its_dialog_whatever_state_the_agent_is_in() {
        let mut app = blocked("look");
        undraw(&app);
        let mut asks = waiting(&mut app, "touch a");
        for state in [AgentState::Working, AgentState::Idle, AgentState::Blocked] {
            app.agents.insert(0, (state, Instant::now()));
            app.check_approvals();
            assert_eq!(app.approvals.all().count(), 1, "{state:?}");
        }
        app.update_agents();
        assert!(app.leave_asked(0).is_none(), "nothing to say yes to yet");
        draw(&app, "touch a");
        let id = app.leave_asked(0).unwrap().id.clone();
        app.give_leave(0, &id, true, "test").unwrap();
        assert_eq!(told(&mut asks), true);
    }

    /// Of two the second has its dialog only after the first, however long
    /// that one takes.
    #[test]
    fn a_request_behind_another_dialog_goes_on_waiting() {
        let mut app = blocked("behind");
        let (mut first, _second) = (hook(&mut app, "touch a"), waiting(&mut app, "touch b"));
        for _ in 0..3 {
            wait(&mut app, UNSEEN / 2);
            app.check_approvals();
        }
        let a = app.leave_asked(0).unwrap().id.clone();
        app.give_leave(0, &a, true, "test").unwrap();
        assert_eq!(told(&mut first), true);
        draw(&app, "touch b");
        assert_eq!(app.leave_asked(0).unwrap().asks.input, "touch b");
    }

    /// Claude Code would end the hook itself a little later.
    #[test]
    fn no_request_is_open_for_ever() {
        let mut app = blocked("long");
        let mut asks = hook(&mut app, "touch a");
        wait(&mut app, WAITS);
        app.check_approvals();
        assert!(told(&mut asks).is_null());
    }

    /// One whose other end is gone is no reason to keep the others.
    #[test]
    fn every_hook_is_let_go_whatever_became_of_another() {
        let mut app = blocked("broken");
        let gone = hook(&mut app, "touch a");
        let mut asks = hook(&mut app, "touch b");
        gone.shutdown(std::net::Shutdown::Both).unwrap();
        drop(gone);
        app.panes.get_mut(&0).unwrap().write(b"1").unwrap();
        app.check_approvals();
        assert!(told(&mut asks).is_null());
    }

    /// Held is only what can be answered here; for all else its dialog must
    /// not wait for a hook.
    #[test]
    fn who_cannot_be_answered_does_not_wait() {
        let mut app = blocked("nobody");
        let agent = || None::<String>;
        let given = |tool: &str, input: serde_json::Value| {
            let hook = serde_json::json!({ "hook_event_name": "PermissionRequest",
                "tool_name": tool, "tool_input": input });
            Asks::of_hook(&hook).unwrap()
        };
        let long = "echo ".repeat(1000);
        let question = serde_json::json!({ "kind": "question", "tool": "Bash", "input": "a" });
        let cases = [
            ("a pane not here", 9, bash("a"), agent()),
            ("a subagent", 0, bash("a"), Some("Explore".to_owned())),
            (
                "cut",
                0,
                given("Bash", serde_json::json!({ "command": long })),
                agent(),
            ),
            (
                "a file",
                0,
                given("Write", serde_json::json!({ "file_path": "a" })),
                agent(),
            ),
            (
                "MCP",
                0,
                given("mcp__x__run", serde_json::json!({ "command": "a" })),
                agent(),
            ),
            (
                "no command",
                0,
                given("Bash", serde_json::json!({ "x": "a" })),
                agent(),
            ),
            (
                "a question",
                0,
                serde_json::from_value(question).unwrap(),
                agent(),
            ),
        ];
        for (what, pane, asks, subagent) in cases {
            let (mut hook, server) = UnixStream::pair().unwrap();
            hook.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let id = app.next_client_id;
            app.connect(server).unwrap();
            app.ask_leave(id, pane, None, asks, None, subagent);
            assert_eq!(app.approvals.all().count(), 0, "{what}");
            assert!(told(&mut hook).is_null(), "{what}");
        }
    }
}
