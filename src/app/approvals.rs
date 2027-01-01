//! What agents ask the user's leave for, each held by its own waiting hook.
//!
//! Claude Code runs its `PermissionRequest` hook while the dialog is up and
//! takes the first answer, the hook's or the one typed in the terminal. The
//! hook keeps its connection open until somebody answers; that connection is
//! the request. Several can be open in one pane (two subagents), so nothing
//! here speaks of "the" request of a pane: every answer names the one it was
//! shown, and none is ever guessed.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{App, ClientId};
use crate::conversation::{self, Asks};
use crate::layout::PaneId;
use crate::pane::Pane;
use crate::protocol::{self, MailWhat};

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
    /// Its own dialog was in sight.
    pub seen: bool,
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

/// An answer that went to a hook. Sent is not taken: the terminal may have
/// been faster, and then Claude Code ignores it.
struct Sent {
    id: String,
    pane: PaneId,
    asks: Asks,
    by: String,
    at: Instant,
    /// The agent's transcript, and its length before the answer went.
    transcript: PathBuf,
    from: u64,
    /// Its length when it was last read.
    read: u64,
}

/// The request that stands in the inbox of one terminal, all of it.
pub(super) struct ShownLeave {
    pane: PaneId,
    id: String,
    /// What its dialog said beside the command (`conversation::beside`).
    beside: Vec<String>,
    there: There,
}

/// How far a terminal is with what it was drawn.
#[derive(Clone, Copy)]
enum There {
    /// Drawn for it, with no mark behind it yet.
    Drawn,
    /// This mark went out behind it.
    Marked(u32),
    /// The terminal confirmed the mark then: there to read since.
    Since(Instant),
}

impl super::Client {
    /// Whether imkr learns what stands in this terminal: its client says so.
    /// Only the client knows. `ssh_client` does not tell: with `--host` it is
    /// the way to this machine, and the client is where its terminal is.
    fn proves_what_it_shows(&self) -> bool {
        self.caps.marks && self.caps.in_sight
    }

    /// Sends a mark behind a request it was just drawn.
    pub(super) fn mark_leave(&mut self) -> std::io::Result<()> {
        if let Some(shown) = &mut self.leave
            && let There::Drawn = shown.there
        {
            let mark = self.pace.sent(0, Instant::now());
            shown.there = There::Marked(mark);
            self.outbox.push_control(&protocol::ServerMsg::Mark(mark))?;
        }
        Ok(())
    }

    /// Notes that the request stands there, once its mark is confirmed.
    pub(super) fn note_leave_there(&mut self) {
        if let Some(shown) = &mut self.leave
            && let There::Marked(mark) = shown.there
            && !self.pace.waits_for(mark)
        {
            shown.there = There::Since(Instant::now());
        }
    }
}

#[derive(Default)]
pub(super) struct Approvals {
    open: Vec<Approval>,
    sent: Vec<Sent>,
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
    ) -> Result<Approval, Refused> {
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
        Ok(self.open.remove(at))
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

/// How long a request stays open once its dialog is gone. A screen is at
/// times seen half drawn; nothing can be answered meanwhile. Claude Code does
/// not tell a hook that its dialog was answered (2.1.357), so this ends it.
const UNSEEN: Duration = Duration::from_secs(10);

/// How long a request waits for its dialog with none in sight. The hook runs
/// first, by 90 ms at most where it was measured. An agent that draws none
/// does nothing until its hook is let go.
const UNDRAWN: Duration = Duration::from_secs(2);

/// How long a request has to stand in the inbox before a key answers it: one
/// pressed for what stood there before must not allow this.
const LOOKED_AT: Duration = Duration::from_secs(1);

/// How long, and for how much more of its transcript, an agent is waited for
/// to say that it took an answer. A command runs before that is written.
const PROOF_WITHIN: Duration = Duration::from_secs(3600);
const PROOF_IN: u64 = 1024 * 1024;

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
            seen: false,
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

    /// What the dialog in `pane` says beside the command it asks for, if all
    /// of it is on the screen there.
    pub(super) fn beside(&self, pane: PaneId) -> Option<Vec<String>> {
        let asked = self.leave_asked(pane)?;
        conversation::beside(&asked.asks, &self.panes.get(&pane)?.screen())
    }

    /// Before drawing for `client`: what stood in its inbox counts there, not
    /// what stands in another terminal's.
    pub(super) fn take_leave_of(&mut self, client: &mut super::Client) {
        self.inbox_keys = client.proves_what_it_shows();
        self.inbox_leave.replace(client.leave.take());
    }

    /// Notes that the inbox shows `asked` now, all of it, or none: only what
    /// stands there can be answered there. What its dialog says `beside` the
    /// command stands there too: with other words it is a new one to read.
    pub(super) fn show_leave(&self, asked: Option<(&Approval, Vec<String>)>) {
        let mut shown = self.inbox_leave.borrow_mut();
        let before = shown.take();
        *shown = asked.map(|(asked, beside)| {
            let same = before.filter(|b| b.id == asked.id && b.beside == beside);
            same.unwrap_or_else(|| ShownLeave {
                pane: asked.pane,
                id: asked.id.clone(),
                beside,
                there: There::Drawn,
            })
        });
    }

    /// Answers the request that stands in the inbox for the agent in `pane`
    /// selected there; what to tell the user.
    pub(super) fn answer_shown(&mut self, pane: Option<PaneId>, allow: bool) -> String {
        let shown = self.inbox_leave.take();
        let Some(mut shown) = shown.filter(|shown| Some(shown.pane) == pane) else {
            return "no command to allow stands here, nothing sent".into();
        };
        let (pane, id) = (shown.pane, shown.id.clone());
        let read = matches!(shown.there, There::Since(at) if at.elapsed() >= LOOKED_AT);
        if !read {
            // A key held down goes on for what stood there before.
            if let There::Since(at) = &mut shown.there {
                *at = Instant::now();
            }
            self.inbox_leave.replace(Some(shown));
            return "that came up only just now: read it first, nothing sent".into();
        }
        if self.leave_asked(pane).is_some() && self.beside(pane) != Some(shown.beside) {
            return "its dialog says something else now: read it again, nothing sent".into();
        }
        match self.give_leave(pane, &id, allow) {
            Ok(()) => format!("sent: {}", said(allow)),
            Err(why) => why.to_owned(),
        }
    }

    /// Whether an answer went to the agent in `pane` that it has not said
    /// it took.
    pub(super) fn answer_sent(&self, pane: PaneId) -> bool {
        self.approvals.sent.iter().any(|sent| sent.pane == pane)
    }

    /// Gives the user's answer to the request `id` of `pane`, and only that.
    /// There is no way here from the socket: an agent could allow itself
    /// what it asked for.
    fn give_leave(&mut self, pane: PaneId, id: &str, allow: bool) -> Result<(), &'static str> {
        let p = self
            .panes
            .get(&pane)
            .ok_or("its pane is gone, nothing sent")?;
        let shown = conversation::shown(&p.asked, &p.screen());
        let asked = self.approvals.take(pane, id, p.touched(), shown);
        let asked = asked.map_err(|why| match why {
            Refused::Gone => "that request is no longer open, nothing sent",
            Refused::InTheTerminal => "it is being answered in the terminal, nothing sent",
            Refused::NotInSight => "its dialog is not on the screen now, nothing sent",
        })?;
        let transcript = p.transcript.clone().unwrap_or_default();
        let from = std::fs::metadata(&transcript).map_or(0, |file| file.len());
        let sent = self.conns.get(&asked.conn).is_some_and(|conn| {
            conn.answer(Ok(serde_json::json!({ "allow": allow })))
                .is_ok()
        });
        if !sent {
            return Err("the agent no longer waits, nothing sent");
        }
        let host = self.active_caps().and_then(|caps| caps.origin);
        let host = host.map_or_else(protocol::machine_name, |origin| origin.host);
        let sent = Sent {
            id: asked.id,
            pane,
            asks: asked.asks,
            by: format!("the user at {host}"),
            at: Instant::now(),
            transcript,
            from,
            read: from,
        };
        self.note_leave(&sent, &format!("{} sent", said(allow)));
        self.approvals.sent.push(sent);
        Ok(())
    }

    /// Notes for `imkr mail` what became of an answer.
    fn note_leave(&mut self, sent: &Sent, what: &str) {
        let asked = sent.asks.line(super::conversation::ASKED);
        let what = format!("{what}, request {}", sent.id);
        self.note_what(
            sent.pane,
            &sent.by,
            false,
            &asked,
            MailWhat::Leave,
            Some(&what),
        );
    }

    /// Notes which answers their agents say they took.
    fn check_sent(&mut self) {
        for mut sent in std::mem::take(&mut self.approvals.sent) {
            let length = std::fs::metadata(&sent.transcript).map_or(sent.read, |file| file.len());
            if length != sent.read {
                sent.read = length;
                let taken = conversation::taken(&sent.transcript, sent.from, &sent.asks);
                if let Ok(Some(allowed)) = taken {
                    self.note_leave(&sent, if allowed { "allowed" } else { "denied" });
                    continue;
                }
            }
            if self.panes.contains_key(&sent.pane)
                && sent.at.elapsed() < PROOF_WITHIN
                && length.saturating_sub(sent.from) < PROOF_IN
            {
                self.approvals.sent.push(sent);
            }
        }
    }

    /// Lets go the hooks whose request is over: touched in its pane, its
    /// dialog gone, or open too long. The state of the agent does not say so:
    /// it is from a look before, or from before the dialog was drawn.
    pub(super) fn check_approvals(&mut self) {
        self.check_sent();
        for asked in &mut self.approvals.open {
            let p = self.panes.get(&asked.pane);
            // Any dialog: its own may wait behind the one in sight.
            let shown = p.and_then(|p| conversation::shown(&p.asked, &p.screen()).cloned());
            if let Some(shown) = shown {
                asked.sight = Instant::now();
                asked.seen |= shown.uses_the_same(&asked.asks);
            }
        }
        let over: Vec<String> = self
            .approvals
            .all()
            .filter(|a| {
                let touched = self.panes.get(&a.pane).map(Pane::touched);
                touched.is_none_or(|at| at.is_some_and(|at| at >= a.came))
                    || a.sight.elapsed() >= if a.seen { UNSEEN } else { UNDRAWN }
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

fn said(allow: bool) -> &'static str {
    if allow { "allow once" } else { "deny" }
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
                command_at: Some(0),
                ..Asks::default()
            },
            timeout: None,
            came,
            sight: came,
            seen: false,
        }
    }

    fn take(
        open: &mut Approvals,
        pane: PaneId,
        id: &str,
        touched: Option<Instant>,
        shown: Option<&Asks>,
    ) -> Result<ClientId, Refused> {
        open.take(pane, id, touched, shown).map(|asked| asked.conn)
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
            assert_eq!(
                take(&mut open, 3, "two", None, shown),
                Err(Refused::NotInSight)
            );
        }
        assert_eq!(take(&mut open, 3, "two", None, Some(&two)), Ok(12));
        assert_eq!(
            take(&mut open, 3, "two", None, Some(&two)),
            Err(Refused::Gone)
        );
        let left: Vec<_> = open.of(3).map(|a| a.id.as_str()).collect();
        assert_eq!(left, ["one"]);
        let one = touch("one");
        assert_eq!(
            take(&mut open, 4, "one", None, Some(&one)),
            Err(Refused::Gone)
        );
        assert_eq!(take(&mut open, 3, "", None, Some(&one)), Err(Refused::Gone));
        assert_eq!(take(&mut open, 3, "one", None, Some(&one)), Ok(11));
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
                take(&mut open, 3, id, None, Some(&same)),
                Err(Refused::NotInSight)
            );
        }
        open.hung_up(11);
        assert_eq!(take(&mut open, 3, "two", None, Some(&same)), Ok(12));
    }

    #[test]
    fn what_is_typed_in_the_pane_goes_before_a_button() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let mut open = Approvals::default();
        open.add(asked("one", 11, now));
        assert_eq!(
            take(&mut open, 3, "one", Some(later), Some(&touch("one"))),
            Err(Refused::InTheTerminal)
        );
        // Typed before it came: the prompt that led to it.
        open.add(asked("two", 12, later));
        assert_eq!(
            take(&mut open, 3, "two", Some(now), Some(&touch("two"))),
            Ok(12)
        );
    }

    #[test]
    fn a_hook_that_hung_up_or_was_let_go_asks_nothing() {
        let now = Instant::now();
        let mut open = Approvals::default();
        for (id, conn) in [("one", 11), ("two", 12), ("three", 13)] {
            open.add(asked(id, conn, now));
        }
        open.hung_up(12);
        assert_eq!(take(&mut open, 3, "two", None, None), Err(Refused::Gone));
        assert_eq!(open.give_up(|a| a.conn == 13), [13]);
        assert_eq!(take(&mut open, 3, "three", None, None), Err(Refused::Gone));
        assert_eq!(take(&mut open, 3, "one", None, Some(&touch("one"))), Ok(11));
    }

    use std::os::unix::net::UnixStream;

    use ratatui::crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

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
            command_at: Some(0),
            ..Asks::default()
        }
    }

    /// Claude Code's dialog for `command`, all there is on the screen.
    fn draw(app: &App, command: &str) {
        draw_with(app, command, "");
    }

    /// The same with the rows `warning` between the command and the question.
    fn draw_with(app: &App, command: &str, warning: &str) {
        let (line, dashes) = ("─".repeat(40), "╌".repeat(40));
        let text = format!(
            "\x1b[2J\x1b[H{line}\r\n Bash command\r\n{dashes}\r\n {command}\r\n{dashes}\r\n{warning} \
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
        let early = app.give_leave(0, &a, true).unwrap_err();
        assert!(early.contains("not on the screen"), "{early}");
        assert_eq!(app.leave_asked(0).unwrap().id, b);
        app.give_leave(0, &b, true).unwrap();
        assert_eq!(told(&mut second), true);
        app.check_approvals();
        assert!(app.give_leave(0, &b, true).is_err(), "only once");
        draw(&app, "touch a");
        app.give_leave(0, &a, false).unwrap();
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
            assert!(app.leave_asked(0).is_some(), "{way}");
            app.handle(AppEvent::ClientMsg(tap, typed));
            assert!(app.leave_asked(0).is_none(), "{way}");
            let late = app.give_leave(0, &id, true).unwrap_err();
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
        let late = app.give_leave(0, &id, true).unwrap_err();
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
        app.give_leave(0, &id, true).unwrap();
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
        app.give_leave(0, &a, true).unwrap();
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

    /// Draws the inbox with the agent in pane 0 selected; what stands there.
    fn inbox(app: &App, width: u16, height: u16) -> String {
        use ratatui::{Terminal, backend::TestBackend};
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| app.draw_inbox(frame, frame.area(), 0))
            .unwrap();
        terminal.backend().to_string()
    }

    /// The inbox of an app whose agent in pane 0 asks for `command`, looked
    /// at for long enough.
    fn looked_at(name: &str, command: &str) -> (App, UnixStream) {
        let mut app = blocked(name);
        app.ws = crate::workspace::Workspace::new(0);
        let hook = hook(&mut app, command);
        inbox(&app, 110, 40);
        look_on(&app);
        (app, hook)
    }

    /// What a phone types in a conversation is refused while the dialog
    /// stands, and leaves the request to the inbox. What goes in all the same
    /// takes the request back.
    #[test]
    fn a_key_refused_in_a_conversation_leaves_the_request_open() {
        for (no_dialog, stays) in [(true, true), (false, false)] {
            let (mut app, mut hook) = looked_at(&format!("talk-{no_dialog}"), "touch one");
            let typed = app.request(Request::Send {
                pane: 0,
                text: "1".into(),
                enter: false,
                guard: false,
                clear: false,
                no_rights: false,
                no_dialog,
                from: None,
            });
            assert_eq!(typed.is_err(), no_dialog);
            assert_eq!(app.panes[&0].touched().is_none(), stays);
            inbox(&app, 110, 40);
            look_on(&app);
            app.inbox_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL), 0);
            hook.set_read_timeout(Some(Duration::from_millis(300)))
                .unwrap();
            let allowed = matches!(
                ServerMsg::read_from(&mut hook),
                Ok(Some(ServerMsg::Reply(Ok(reply)))) if reply["allow"] == true
            );
            assert_eq!(allowed, stays, "no_dialog {no_dialog}");
        }
    }

    fn look_on(app: &App) {
        if let Some(shown) = app.inbox_leave.borrow_mut().as_mut() {
            shown.there = There::Since(Instant::now().checked_sub(LOOKED_AT).unwrap());
        }
    }

    /// Down and the key at once: another agent is selected, and the command of
    /// the one before still stands there.
    #[test]
    fn a_key_for_the_agent_selected_does_not_answer_another_one() {
        for selected in [Some(1), None] {
            let (mut app, mut hook) = looked_at(&format!("selected-{selected:?}"), "touch one");
            let said = app.answer_shown(selected, true);
            assert!(said.ends_with("nothing sent"), "{said}");
            hook.set_read_timeout(Some(Duration::from_millis(300)))
                .unwrap();
            assert!(ServerMsg::read_from(&mut hook).is_err());
            inbox(&app, 110, 40);
            look_on(&app);
            assert_eq!(app.answer_shown(Some(0), true), "sent: allow once");
        }
    }

    fn press(app: &mut App, key: char) -> String {
        let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::CONTROL);
        app.inbox_key(key, 0);
        let said = app.flash.clone().unwrap_or_default();
        // And the user sees it, with the inbox open.
        app.mode = crate::app::Mode::Inbox(0);
        let bar: String = app.mode_spans().iter().map(|s| &*s.content).collect();
        assert!(bar.contains(&said), "{said}: {bar}");
        said
    }

    fn notes(app: &App) -> Vec<String> {
        let leave = app.mail_log.iter().filter(|n| n.what == MailWhat::Leave);
        let why = |n: &protocol::MailNote| n.why.clone().unwrap_or_default();
        leave
            .map(|n| why(n).split(',').next().unwrap_or_default().to_owned())
            .collect()
    }

    /// From the key to what the agent's transcript says of it.
    #[test]
    fn a_key_in_the_inbox_answers_the_command_that_stands_there() {
        for (key, allow, said, took) in [
            ('y', true, "allow once", "allowed"),
            ('n', false, "deny", "denied"),
        ] {
            let (mut app, mut asks) = looked_at(said, "touch a");
            let path = crate::testdir::root().join(format!("imkr-leave-{key}.jsonl"));
            let call = serde_json::json!({ "message": { "content": [{ "type": "tool_use",
                "id": "t1", "name": "Bash", "input": { "command": "touch a" } }] } });
            std::fs::write(&path, format!("{call}\n")).unwrap();
            app.panes.get_mut(&0).unwrap().transcript = Some(path.clone());
            let drawn = inbox(&app, 110, 40);
            for there in ["│ touch a", "Ctrl+Y allow once · Ctrl+N deny", "2. No"] {
                assert!(drawn.contains(there), "{there}:\n{drawn}");
            }
            assert_eq!(press(&mut app, key), format!("sent: {said}"));
            assert_eq!(told(&mut asks), allow);
            app.check_approvals();
            assert_eq!(notes(&app), [format!("{said} sent")], "not proven yet");
            let note = app.mail_log.last().unwrap();
            assert!(note.text.contains("Bash: `touch a`"), "{}", note.text);
            assert!(note.peer.starts_with("the user at "), "{}", note.peer);
            assert!(inbox(&app, 110, 40).contains("has not said that it took it"));
            assert!(press(&mut app, key).contains("nothing sent"), "only once");

            let noted = serde_json::json!({ "attachment": { "type": "hook_permission_decision",
                "hookEvent": "PermissionRequest", "toolUseID": "t1",
                "decision": if allow { "allow" } else { "deny" } } });
            std::fs::write(&path, format!("{call}\n{noted}\n")).unwrap();
            app.check_approvals();
            app.check_approvals();
            assert_eq!(notes(&app), [format!("{said} sent"), took.to_owned()]);
            std::fs::remove_file(path).unwrap();
        }
    }

    /// The key was meant for what stood there before.
    #[test]
    fn a_key_never_answers_what_only_just_came_up() {
        let (mut app, mut first) = looked_at("swapped", "touch a");
        let mut second = hook(&mut app, "touch b");
        // Drawn since, and before that: the first one's dialog is gone.
        inbox(&app, 110, 40);
        assert!(press(&mut app, 'y').contains("only just now"));
        draw(&app, "touch a");
        inbox(&app, 110, 40);
        look_on(&app);
        draw(&app, "touch b");
        assert!(press(&mut app, 'y').contains("not on the screen"));
        assert_eq!(app.approvals.all().count(), 2);
        inbox(&app, 110, 40);
        look_on(&app);
        assert_eq!(press(&mut app, 'y'), "sent: allow once");
        assert_eq!(told(&mut second), true);
        undraw(&app);
        wait(&mut app, UNSEEN);
        app.check_approvals();
        assert!(told(&mut first).is_null());
    }

    /// Nobody can say yes to what they do not see.
    #[test]
    fn a_command_that_has_no_room_is_not_answered_in_the_inbox() {
        let command = format!("echo {} the-end", "word ".repeat(80));
        let (mut app, _asks) = looked_at("room", &command);
        // (columns, rows): all of it, all but the dialog's options, not all.
        for (width, height, whole, keys) in [
            (110, 40, true, true),
            (110, 16, true, false),
            (60, 14, false, false),
        ] {
            app.panes.get_mut(&0).unwrap().resize(40, 60).unwrap();
            draw(&app, &command);
            let drawn = inbox(&app, width, height);
            look_on(&app);
            assert_eq!(drawn.contains("the-end"), whole, "{width}:\n{drawn}");
            assert_eq!(
                drawn.contains("Ctrl+Y allow once ·"),
                keys,
                "{width}:\n{drawn}"
            );
            assert_eq!(app.inbox_leave.borrow().is_some(), keys, "{width}");
        }
        assert!(press(&mut app, 'y').contains("nothing sent"));
        assert_eq!(app.approvals.all().count(), 1);
        inbox(&app, 30, 40);
        assert!(
            app.inbox_leave.borrow().is_none(),
            "too narrow for the keys"
        );
    }

    /// A dialog no hook waits beside is answered in the terminal alone.
    #[test]
    fn a_dialog_without_a_request_has_no_key() {
        let mut app = blocked("no-hook");
        app.ws = crate::workspace::Workspace::new(0);
        draw(&app, "touch a");
        for known in [false, true] {
            if known {
                app.panes.get_mut(&0).unwrap().note_asked(bash("touch a"));
            }
            let drawn = inbox(&app, 110, 40);
            assert!(
                drawn.contains("touch a") && !drawn.contains("Ctrl+Y allow once ·"),
                "{drawn}"
            );
            assert!(press(&mut app, 'y').contains("nothing sent"));
        }
        assert!(app.panes[&0].touched().is_none());
    }

    /// Whoever reaches the socket could be the agent that asks.
    #[test]
    fn nobody_can_give_leave_over_the_socket() {
        for cmd in ["give-leave", "allow", "leave"] {
            let request = serde_json::json!({ "cmd": cmd, "pane": 0, "id": "a", "allow": true,
                "by": "the user" });
            assert!(serde_json::from_value::<Request>(request).is_err(), "{cmd}");
        }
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

    /// An attached terminal: the marks it got so far, and its other end.
    struct Terminal {
        id: ClientId,
        marks: std::sync::mpsc::Receiver<u32>,
        end: UnixStream,
    }

    /// Attaches a terminal that reads what it is sent, if `reads`.
    fn terminal(app: &mut App, marks: bool, reads: bool) -> Terminal {
        use ratatui::crossterm::event::Event;
        let (end, server) = UnixStream::pair().unwrap();
        let id = app.next_client_id;
        app.connect(server).unwrap();
        let caps = protocol::Caps {
            marks,
            in_sight: marks,
            ..protocol::Caps::default()
        };
        for msg in [
            ClientMsg::Attach { alone: false },
            ClientMsg::Caps(caps),
            ClientMsg::Event(Event::Resize(110, 40)),
        ] {
            app.handle(AppEvent::ClientMsg(id, msg));
        }
        app.mode = crate::app::Mode::Inbox(0);
        let (tell, marks) = std::sync::mpsc::channel();
        let mut read = end.try_clone().unwrap();
        if reads {
            std::thread::spawn(move || {
                while let Ok(Some(msg)) = ServerMsg::read_from(&mut read) {
                    if let ServerMsg::Mark(mark) = msg {
                        let _ = tell.send(mark);
                    }
                }
            });
        }
        Terminal { id, marks, end }
    }

    impl Terminal {
        /// It confirms the next mark.
        fn confirms(&self, app: &mut App) {
            let mark = self.marks.recv_timeout(Duration::from_secs(5)).unwrap();
            app.handle(AppEvent::ClientMsg(self.id, ClientMsg::Marked(mark)));
        }

        /// As if what stands there had stood there for long enough.
        fn looked_on(&self, app: &mut App) {
            let client = app.client_mut(self.id).unwrap();
            if let Some(ShownLeave {
                there: There::Since(since),
                ..
            }) = &mut client.leave
            {
                *since = since.checked_sub(LOOKED_AT).unwrap();
            }
        }

        /// Its user presses Ctrl+Y; what imkr says.
        fn says_yes(&self, app: &mut App) -> String {
            use ratatui::crossterm::event::Event;
            let key = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
            let key = ClientMsg::Event(Event::Key(key));
            app.handle(AppEvent::ClientMsg(self.id, key));
            app.flash.clone().unwrap_or_default()
        }
    }

    /// Another terminal was drawn the new command, this one still shows the
    /// one before.
    #[test]
    fn a_yes_counts_only_from_a_terminal_that_got_the_command() {
        let (mut app, _first) = looked_at("two-terminals", "touch a");
        let slow = terminal(&mut app, true, false);
        let fast = terminal(&mut app, true, true);
        app.render(true);
        fast.confirms(&mut app);
        // Until nothing more goes to the slow one.
        let client = app.client_mut(slow.id).unwrap();
        loop {
            let more = ServerMsg::Output(vec![b' '; 4000]);
            client.send(&more).unwrap();
            let waits = client.outbox.behind() && !client.outbox.drain(Duration::from_millis(300));
            if waits && client.outbox.behind() {
                break;
            }
        }
        let drawn = client.drawn_at;
        let mut second = hook(&mut app, "touch b");
        app.render(true);
        fast.confirms(&mut app);
        for terminal in [&slow, &fast] {
            terminal.looked_on(&mut app);
        }
        let client = app.client_mut(slow.id).unwrap();
        assert_eq!(client.drawn_at, drawn, "it got no frame of it");
        let said = slow.says_yes(&mut app);
        assert!(said.ends_with("nothing sent"), "{said}");
        assert_eq!(fast.says_yes(&mut app), "sent: allow once");
        assert_eq!(told(&mut second), true);
        drop(slow.end);
    }

    /// The second counts from when the terminal had written it, not from when
    /// it was drawn here.
    #[test]
    fn what_a_terminal_has_not_confirmed_is_not_read_there() {
        let (mut app, mut asks) = looked_at("unconfirmed", "touch a");
        let one = terminal(&mut app, true, true);
        app.render(true);
        let mark = one.marks.recv_timeout(Duration::from_secs(5)).unwrap();
        one.looked_on(&mut app);
        assert!(one.says_yes(&mut app).contains("only just now"));
        // Of a server before an update.
        app.handle(AppEvent::ClientMsg(one.id, ClientMsg::Marked(mark ^ 1)));
        one.looked_on(&mut app);
        assert!(one.says_yes(&mut app).contains("only just now"));
        app.handle(AppEvent::ClientMsg(one.id, ClientMsg::Marked(mark)));
        assert!(one.says_yes(&mut app).contains("only just now"));
        one.looked_on(&mut app);
        assert_eq!(one.says_yes(&mut app), "sent: allow once");
        assert_eq!(told(&mut asks), true);
        drop(one.end);
    }

    /// An older client does not confirm what it wrote, and one in an ssh
    /// login or behind a phone does not know whether it arrived. One that came
    /// here over ssh itself (`--host`) does.
    #[test]
    fn a_terminal_that_proves_nothing_has_no_keys() {
        for (marks, in_sight, keys) in [
            (true, true, true),
            (false, true, false),
            (true, false, false),
        ] {
            let (mut app, _asks) = looked_at("no-proof", "touch a");
            let one = terminal(&mut app, marks, true);
            let client = app.client_mut(one.id).unwrap();
            client.caps.in_sight = in_sight;
            client.ssh_client = Some("x".into());
            app.render(true);
            assert_eq!(app.client_mut(one.id).unwrap().leave.is_some(), keys);
            app.inbox_keys = keys;
            assert_eq!(inbox(&app, 110, 40).contains("Ctrl+Y allow once ·"), keys);
            assert_eq!(
                inbox(&app, 110, 40).contains("not from this terminal"),
                !keys
            );
            if !keys {
                assert!(one.says_yes(&mut app).contains("nothing sent"));
            }
            drop(one.end);
        }
    }

    /// Claude Code says so between the command and its options.
    #[test]
    fn a_warning_of_the_dialog_is_read_before_a_yes() {
        let (app, _asks) = looked_at("warning", "touch a");
        draw_with(&app, "touch a", " This command has an invisible space\r\n");
        let mut offered = 0;
        for height in 8..40 {
            let drawn = inbox(&app, 80, height);
            let keys = drawn.contains("Ctrl+Y allow once ·");
            offered += usize::from(keys);
            let told = ["invisible space", "proceed?", "1. Yes", "2. No"];
            assert!(
                !keys || told.iter().all(|row| drawn.contains(row)),
                "{height}:\n{drawn}"
            );
        }
        assert!(offered > 0, "there is room in a high one");
    }

    /// A warning that comes up later has not been read yet.
    #[test]
    fn a_dialog_that_says_something_new_is_read_again() {
        let (mut app, mut asks) = looked_at("new-words", "touch a");
        draw_with(&app, "touch a", " It hides something\r\n");
        inbox(&app, 110, 40);
        assert!(press(&mut app, 'y').contains("only just now"));
        look_on(&app);
        draw_with(&app, "touch a", " It may not be what it seems\r\n");
        assert!(press(&mut app, 'y').contains("read it again"));
        inbox(&app, 110, 40);
        assert!(press(&mut app, 'y').contains("only just now"));
        look_on(&app);
        assert_eq!(press(&mut app, 'y'), "sent: allow once");
        assert_eq!(told(&mut asks), true);
    }

    /// Nobody knows what the rows off the screen say.
    #[test]
    fn a_dialog_taller_than_its_pane_is_answered_there() {
        let (app, _asks) = looked_at("tall", "touch aaaaaaaaaaaaaaaaaaaaaaaaaa");
        let dashes = "╌".repeat(40);
        let end = format!(
            "\x1b[2J\x1b[H touch aaaaaaaaaaaaaaaaaaaaaaaaaa\r\n{dashes}\r\n \
             Do you want to proceed?\r\n ❯ 1. Yes\r\n   2. No\r\n"
        );
        app.panes[&0].show(end.as_bytes());
        assert!(app.leave_asked(0).is_some());
        assert!(!inbox(&app, 110, 40).contains("Ctrl+Y allow once ·"));
        assert!(app.inbox_leave.borrow().is_none());
    }

    /// An agent without a terminal of its own (`claude -p`) draws none, and
    /// does nothing while its hook is held. One whose dialog was there is
    /// not given up that soon.
    #[test]
    fn a_request_that_gets_no_dialog_is_soon_let_go() {
        let mut app = blocked("undrawn");
        let mut drawn = hook(&mut app, "touch a");
        app.check_approvals();
        undraw(&app);
        let mut never = waiting(&mut app, "touch b");
        wait(&mut app, UNDRAWN);
        app.check_approvals();
        assert!(told(&mut never).is_null());
        assert_eq!(app.approvals.of(0).count(), 1);
        wait(&mut app, UNSEEN);
        app.check_approvals();
        assert!(told(&mut drawn).is_null());
    }

    /// A key that repeats was pressed for what stood there before.
    #[test]
    fn a_key_held_down_does_not_answer_the_next_one() {
        let (mut app, _asks) = looked_at("held-key", "touch a");
        let one = terminal(&mut app, true, true);
        app.render(true);
        one.confirms(&mut app);
        one.looked_on(&mut app);
        assert_eq!(one.says_yes(&mut app), "sent: allow once");
        let _second = hook(&mut app, "touch b");
        app.render(true);
        one.confirms(&mut app);
        for _ in 0..40 {
            assert!(one.says_yes(&mut app).contains("only just now"));
            std::thread::sleep(Duration::from_millis(30));
        }
        one.looked_on(&mut app);
        assert_eq!(one.says_yes(&mut app), "sent: allow once");
        drop(one.end);
    }

    /// Its keys are not offered then either.
    #[test]
    fn a_yes_beside_a_typed_answer_does_nothing() {
        let (mut app, _asks) = looked_at("typed-text", "touch a");
        app.inbox_answer = "no, never".into();
        assert!(press(&mut app, 'y').contains("an answer is typed here"));
        assert!(!inbox(&app, 110, 40).contains("Ctrl+Y allow once ·"));
        app.inbox_answer.clear();
        assert!(press(&mut app, 'y').contains("nothing sent"));
        inbox(&app, 110, 40);
        assert!(press(&mut app, 'y').contains("only just now"));
        assert_eq!(app.approvals.all().count(), 1);
    }

    /// It stood there before, but not now: closed since, or under a banner.
    #[test]
    fn only_what_is_in_view_can_be_answered() {
        use crate::app::Mode;
        let (mut app, _asks) = looked_at("in-view", "touch a");
        let one = terminal(&mut app, true, true);
        let read = |app: &mut App| {
            app.banner = None;
            app.mode = Mode::Inbox(0);
            app.render(true);
            one.confirms(app);
            one.looked_on(app);
        };
        read(&mut app);
        app.mode = Mode::Normal;
        app.render(true);
        app.mode = Mode::Inbox(0);
        assert!(
            one.says_yes(&mut app)
                .contains("no command to allow stands here")
        );
        read(&mut app);
        app.banner = Some((
            "one".into(),
            crate::config::BannerAt::default(),
            Instant::now(),
        ));
        app.render(true);
        assert!(
            one.says_yes(&mut app)
                .contains("no command to allow stands here")
        );
        read(&mut app);
        assert_eq!(one.says_yes(&mut app), "sent: allow once");
    }
}
