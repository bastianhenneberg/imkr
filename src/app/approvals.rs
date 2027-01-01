//! What agents ask the user's leave for, each held by its own waiting hook.
//!
//! Claude Code runs its `PermissionRequest` hook while the dialog is up and
//! takes the first answer, the hook's or the one typed in the terminal. The
//! hook keeps its connection open until somebody answers; that connection is
//! the request. Several can be open in one pane (two subagents), so nothing
//! here speaks of "the" request of a pane: every answer names the one it was
//! shown, and none is ever guessed.

use std::time::{Duration, Instant};

use anyhow::Result;

use super::{App, ClientId};
use crate::agent::AgentState;
use crate::conversation::Asks;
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
    /// Everything that is asked is shown, nothing was cut off.
    pub whole: bool,
    pub came: Instant,
}

/// Why an answer does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// Answered, given up, or never there.
    Gone,
    /// Something went into its pane since: it is being answered there.
    InTheTerminal,
    /// More is asked than was shown, or no plain yes or no.
    NotByButton,
}

#[derive(Default)]
pub(super) struct Approvals {
    open: Vec<Approval>,
}

impl Approval {
    /// Whether a yes or no can answer it: a permission shown whole.
    pub fn by_button(&self) -> bool {
        self.asks.is_permission() && self.whole
    }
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

    /// Takes the request `id` of `pane` out to answer it, once: the hook
    /// that waits for it. `touched` is when something last went into that
    /// pane, see `Pane::touched`.
    pub fn take(
        &mut self,
        pane: PaneId,
        id: &str,
        touched: Option<Instant>,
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
        if !asked.by_button() {
            return Err(Refused::NotByButton);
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

impl App {
    /// Holds connection `id`, an agent's hook, until the user answers what it
    /// asks, or lets it go at once where nobody can: its dialog decides.
    pub(super) fn ask_leave(
        &mut self,
        id: ClientId,
        pane: PaneId,
        agent: Option<&str>,
        asks: Asks,
        whole: bool,
        subagent: Option<String>,
    ) -> Result<()> {
        let elsewhere = !self.panes.contains_key(&pane) || self.foreign_hook(pane, agent).is_some();
        // The dialog of a subagent is not shown while its hook waits, so
        // the terminal would seem to do nothing.
        if elsewhere || subagent.is_some() {
            return self.let_go(&[id]);
        }
        let token = u64::from_be_bytes(crate::remote::random_bytes()?);
        self.approvals.add(Approval {
            id: format!("{token:016x}"),
            pane,
            conn: id,
            asks,
            whole,
            came: Instant::now(),
        });
        Ok(())
    }

    /// Gives the user's answer to the request `id` of `pane`, and only that.
    pub(super) fn give_leave(
        &mut self,
        pane: PaneId,
        id: &str,
        allow: bool,
        by: &str,
    ) -> protocol::Reply {
        let touched = self.panes.get(&pane).and_then(Pane::touched);
        let what = self.approvals.of(pane).find(|a| a.id == id);
        let what = what.map(|a| format!("{}: {}", a.asks.tool, a.asks.input));
        let hook = self.approvals.take(pane, id, touched).map_err(|why| {
            match why {
                Refused::Gone => "that request is no longer open, nothing sent",
                Refused::InTheTerminal => "it is being answered in the terminal, nothing sent",
                Refused::NotByButton => "this one can only be answered in the terminal",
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

    /// Lets go the hooks whose request is over: touched in its pane, no longer
    /// waiting for the user, or open too long.
    pub(super) fn check_approvals(&mut self) {
        let over: Vec<String> = self
            .approvals
            .all()
            .filter(|a| {
                let touched = self.panes.get(&a.pane).map(Pane::touched);
                touched.is_none_or(|at| at.is_some_and(|at| at >= a.came))
                    || self.shown_state(a.pane) != Some(AgentState::Blocked)
                    || a.came.elapsed() >= WAITS
            })
            .map(|a| a.id.clone())
            .collect();
        self.end_waits(|a| over.contains(&a.id));
    }

    fn end_waits(&mut self, over: impl Fn(&Approval) -> bool) {
        let hooks = self.approvals.give_up(over);
        if let Err(e) = self.let_go(&hooks) {
            eprintln!("letting a waiting hook go: {e:#}");
        }
    }

    /// Ends the wait of `hooks` without an answer.
    fn let_go(&self, hooks: &[ClientId]) -> Result<()> {
        for conn in hooks.iter().filter_map(|id| self.conns.get(id)) {
            conn.answer(Ok(serde_json::json!({ "allow": null })))?;
        }
        Ok(())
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
                input: "touch a".into(),
                ..Asks::default()
            },
            whole: true,
            came,
        }
    }

    /// Two subagents ask at once, even for the same: a yes is for the one
    /// it names, whichever came first, and only once.
    #[test]
    fn an_answer_is_for_the_request_it_names() {
        let now = Instant::now();
        let mut open = Approvals::default();
        open.add(asked("one", 11, now));
        open.add(asked("two", 12, now));
        assert_eq!(open.take(3, "two", None), Ok(12));
        assert_eq!(open.take(3, "two", None), Err(Refused::Gone));
        let left: Vec<_> = open.of(3).map(|a| a.id.as_str()).collect();
        assert_eq!(left, ["one"]);
        assert_eq!(open.take(4, "one", None), Err(Refused::Gone));
        assert_eq!(open.take(3, "", None), Err(Refused::Gone));
        assert_eq!(open.take(3, "one", None), Ok(11));
    }

    #[test]
    fn what_is_typed_in_the_pane_goes_before_a_button() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let mut open = Approvals::default();
        open.add(asked("one", 11, now));
        assert_eq!(
            open.take(3, "one", Some(later)),
            Err(Refused::InTheTerminal)
        );
        // Typed before it came: the prompt that led to it.
        open.add(asked("two", 12, later));
        assert_eq!(open.take(3, "two", Some(now)), Ok(12));
    }

    #[test]
    fn no_button_for_what_is_not_shown_whole_or_is_no_yes_or_no() {
        let now = Instant::now();
        let mut open = Approvals::default();
        let mut cut = asked("cut", 11, now);
        cut.whole = false;
        open.add(cut);
        let mut question = asked("question", 12, now);
        question.asks = serde_json::from_value(serde_json::json!({ "kind": "question" })).unwrap();
        assert!(!question.asks.is_permission());
        open.add(question);
        for id in ["cut", "question"] {
            assert_eq!(open.take(3, id, None), Err(Refused::NotByButton));
        }
        assert_eq!(open.of(3).count(), 2, "both still wait in the terminal");
    }

    #[test]
    fn a_hook_that_hung_up_or_was_let_go_asks_nothing() {
        let now = Instant::now();
        let mut open = Approvals::default();
        for (id, conn) in [("one", 11), ("two", 12), ("three", 13)] {
            open.add(asked(id, conn, now));
        }
        open.hung_up(12);
        assert_eq!(open.take(3, "two", None), Err(Refused::Gone));
        assert_eq!(open.give_up(|a| a.conn == 13), [13]);
        assert_eq!(open.take(3, "three", None), Err(Refused::Gone));
        assert_eq!(open.take(3, "one", None), Ok(11));
    }

    use std::os::unix::net::UnixStream;

    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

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

    /// A hook that asks to run `command`: its end of the connection.
    fn hook(app: &mut App, command: &str) -> UnixStream {
        let (hook, server) = UnixStream::pair().unwrap();
        // A test that fails must not wait for ever.
        hook.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let id = app.next_client_id;
        app.connect(server).unwrap();
        let ask = Request::AskLeave {
            pane: 0,
            agent: None,
            asks: Asks {
                tool: "Bash".into(),
                input: command.into(),
                ..Asks::default()
            },
            whole: true,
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
        app.give_leave(0, &b, true, "test").unwrap();
        assert_eq!(told(&mut second), true);
        app.check_approvals();
        assert!(app.give_leave(0, &b, true, "test").is_err(), "only once");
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
        let keys = serde_json::json!({ "cmd": "keys", "pane": 0, "keys": ["down"] });
        let ways: [(&str, ClientMsg); 3] = [
            ("imkr send", request(send)),
            ("imkr send --key", request(keys)),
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

    /// The agent goes on: whatever it asked is decided.
    #[test]
    fn a_request_ends_when_its_agent_no_longer_waits() {
        let mut app = blocked("went-on");
        let mut asks = hook(&mut app, "touch a");
        app.agents.insert(0, (AgentState::Working, Instant::now()));
        app.check_approvals();
        assert!(told(&mut asks).is_null());
        assert_eq!(app.approvals.all().count(), 0);
    }

    /// The states the last look saw are from before the agent asked.
    #[test]
    fn a_request_outlives_the_next_look_at_the_agents() {
        let mut app = blocked("look");
        app.panes.get_mut(&0).unwrap().reported = Some(AgentState::Blocked);
        app.agents.insert(0, (AgentState::Working, Instant::now()));
        let _asks = hook(&mut app, "touch a");
        app.update_agents();
        assert_eq!(app.approvals.all().count(), 1);
    }

    /// Answers are for the hooks of the pane's own agent: a subagent's dialog
    /// is not shown while its hook waits, and a pane that is gone has none.
    #[test]
    fn who_cannot_be_answered_does_not_wait() {
        let mut app = blocked("nobody");
        for (pane, subagent) in [(0, Some("Explore".to_owned())), (9, None)] {
            let (mut hook, server) = UnixStream::pair().unwrap();
            hook.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let id = app.next_client_id;
            app.connect(server).unwrap();
            app.ask_leave(id, pane, None, Asks::default(), true, subagent)
                .unwrap();
            assert!(told(&mut hook).is_null());
        }
        assert_eq!(app.approvals.all().count(), 0);
    }
}
