//! Mail that outlives the server: what `App` writes into the session's
//! `mailstore`, and how it comes back after a crash.

use std::time::{Duration, Instant};

use crate::agent::AgentState;
use crate::keeper;
use crate::layout::PaneId;
use crate::mailstore::{self, Kept, KeptMail, Stage};
use crate::protocol::{self, Mail, MailWhat};

use super::mail::{ENTER_TRIES_SEEN, sender_place};
use super::{App, Entered, input_standing, unix_now};

/// Why mail waits for an agent that was picked up again and has not shown
/// that it is ready.
pub(super) const STARTING_AGAIN: &str = "its agent is starting again";

/// How long an agent has to look ready before mail goes in: one that is
/// still starting draws its input line, takes the text and loses the Enter.
const READY_HOLDS: Duration = Duration::from_millis(700);

/// How long an agent that runs again may take to show it is ready. After
/// that mail goes the usual way: not every agent has an input line imkr
/// can see or says that it is idle.
const READY_WITHIN: Duration = Duration::from_secs(120);

/// How long a server that ends waits for the senders of its mail to be told.
const TOLD_WITHIN: Duration = Duration::from_secs(2);

/// An agent picked up again after a crash, with mail waiting for it.
#[derive(Default)]
pub(super) struct ComingBack {
    /// Since when a program other than the shell is in front.
    runs: Option<Instant>,
    /// Since when it has looked ready.
    ready: Option<Instant>,
}

impl ComingBack {
    /// Whether mail may go to the agent, seen at `now`: `runs` once it is
    /// in front instead of the shell, `ready` once it shows it can take
    /// input (`keeper::ready_now`).
    fn is_back(&mut self, runs: bool, ready: bool, now: Instant) -> bool {
        self.runs = runs.then(|| self.runs.unwrap_or(now));
        self.ready = (runs && ready).then(|| self.ready.unwrap_or(now));
        let lasts = |since: Option<Instant>, long: Duration| {
            since.is_some_and(|since| now.duration_since(since) >= long)
        };
        lasts(self.ready, READY_HOLDS) || lasts(self.runs, READY_WITHIN)
    }
}

impl App {
    /// The mail that has not arrived yet, wherever it is: in the mailbox,
    /// handed to a hook, or typed in and not taken. Oldest first. With it
    /// the pings on a keeper's board.
    fn outstanding_mail(&self) -> Kept {
        let waiting = self.mailbox.iter().map(|m| (m.clone(), Stage::Waiting));
        let handed = self.panes.values().flat_map(|pane| &pane.handed);
        let handed = handed.map(|m| (m.clone(), Stage::Handed));
        let typed = self.typed_mail().map(|e| (e.as_mail(), Stage::Typed));
        let mut mail: Vec<KeptMail> = waiting
            .chain(handed)
            .chain(typed)
            .map(|(mail, stage)| KeptMail {
                note: self.note_of(&mail),
                mail,
                stage,
            })
            .collect();
        mail.sort_by_key(|kept| kept.mail.seq);
        Kept::new(self.mail_seq, mail, self.pings.clone())
    }

    /// The messages typed in whose agent has not taken them; not what
    /// `type_into` typed, which is nobody's message.
    pub(super) fn typed_mail(&self) -> impl Iterator<Item = &Entered> {
        self.entered.iter().filter(|entered| entered.seq != 0)
    }

    /// Writes the outstanding mail down when it changed since the last time.
    ///
    /// # Errors
    ///
    /// When the file cannot be written: the mail is still delivered, but
    /// would not survive a crash.
    pub(super) fn keep_mail(&mut self) -> anyhow::Result<()> {
        let Some(state) = &self.state_path else {
            return Ok(());
        };
        // Its panes are dying with it, or gone: their mail is for the next
        // server.
        if self.mail_final || crate::server::stopped() {
            return Ok(());
        }
        let mail = self.outstanding_mail();
        if self.mail_kept.as_ref() == Some(&mail) {
            return Ok(());
        }
        mailstore::write(state, &self.session_id, &mail)?;
        self.mail_kept = Some(mail);
        Ok(())
    }

    /// `keep_mail` for the event loop, which has nobody to answer to.
    pub(super) fn keep_mail_or_log(&mut self) {
        if let Err(e) = self.keep_mail() {
            let error = format!("could not keep the mail: {e:#}");
            // Tried again all the time, said once.
            if self.mail_unkept.as_ref() != Some(&error) {
                eprintln!("{error}");
                self.mail_unkept = Some(error);
            }
        } else {
            self.mail_unkept = None;
        }
    }

    /// What the log shows of `mail`; its text where the log has moved on.
    fn note_of(&self, mail: &Mail) -> String {
        self.mail_log
            .iter()
            .find(|note| note.seq == mail.seq && note.what == MailWhat::Message)
            .map_or_else(|| mail.text.clone(), |note| note.text.clone())
    }

    /// Brings the mail back that had not arrived when the last server died,
    /// each message said to go again. Only for `restore`: after an update
    /// the mail comes with the handover, and would be there twice.
    ///
    /// Returns what to tell the user.
    pub(super) fn bring_back_mail(&mut self) -> Option<String> {
        let state = self.state_path.clone()?;
        let kept = match mailstore::read(&state, &self.session_id) {
            Ok(kept) => kept?,
            Err(e) => {
                let note = format!("mail from before the restart could not be read: {e:#}");
                eprintln!("{note}");
                return Some(note);
            }
        };
        self.mail_seq = self.mail_seq.max(kept.seq);
        let pings = kept.pings.into_iter();
        self.pings
            .extend(pings.filter(|ping| self.panes.contains_key(&ping.pane)));
        for old in &kept.mail {
            self.mail_log.push(protocol::MailNote {
                at: old.mail.at,
                seq: old.mail.seq,
                pane: old.mail.pane,
                peer: old.mail.from.clone(),
                sent: false,
                text: old.note.clone(),
                what: MailWhat::Message,
                about: None,
                why: None,
                turns: None,
            });
        }
        let count = kept.mail.len();
        for old in kept.mail {
            self.send_again(old);
        }
        if count == 0 {
            return None;
        }
        let messages = if count == 1 { "message" } else { "messages" };
        Some(format!("✉ {count} {messages} had not arrived before it"))
    }

    /// Puts a message from before a crash back into the mailbox, or tells
    /// its sender where its pane did not come back.
    fn send_again(&mut self, KeptMail { mail, stage, .. }: KeptMail) {
        let pane = mail.pane;
        if !self.panes.contains_key(&pane) {
            let why = "imkr's server stopped, and its pane did not come back";
            self.say_overdue(pane, mail.seq, why, &mail.from, &mail.text);
            return;
        }
        self.note_became(pane, MailWhat::Again, Some(stage.why_again()), mail.seq);
        self.coming_back.entry(pane).or_default();
        // Overdue counts from here: the time without a server is no
        // agent's delay.
        self.mailbox.push(Mail {
            at: unix_now(),
            ..mail
        });
    }

    /// Tells the senders of what has not arrived in pane `id`, which closes
    /// for good, `why` it never will. Not where the session ends with the
    /// pane (`finish_mail`): there it can come back.
    pub(super) fn mail_of_closed(&mut self, id: PaneId, why: &str) {
        if self.mail_final {
            return;
        }
        let mut open = self.outstanding_mail().mail;
        open.retain(|kept| kept.mail.pane == id);
        for KeptMail { mail, .. } in &open {
            self.note_became(id, MailWhat::Overdue, Some(why), mail.seq);
            self.tell_sender(id, &mail.from, &mail.text, why);
        }
        self.mailbox.retain(|mail| mail.pane != id);
        self.entered.retain(|entered| entered.pane != id);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.handed.clear();
        }
    }

    /// The session's last panes close: what has not arrived stays written
    /// down as it is now, for when the session is brought back.
    pub(super) fn finish_mail(&mut self) {
        self.keep_mail_or_log();
        self.mail_final = true;
    }

    /// Tells the senders in other sessions of what had not arrived when
    /// this one was ended on purpose. Waits `TOLD_WITHIN` at most, as the
    /// server ends after this.
    pub(super) fn tell_session_closed(&self) {
        let why = "its session was closed; it goes again if that session is brought back";
        let here = protocol::session_name();
        let told: Vec<_> = self
            .mail_kept
            .iter()
            .flat_map(|kept| &kept.mail)
            .map(|kept| &kept.mail)
            .filter(|mail| {
                sender_place(&mail.from)
                    .is_some_and(|(machine, session, _)| machine.is_some() || session != here)
            })
            .filter_map(|mail| self.tell_sender(mail.pane, &mail.from, &mail.text, why))
            .collect();
        let until = Instant::now() + TOLD_WITHIN;
        while told.iter().any(|thread| !thread.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Looks whether the agents picked up again after a crash are ready
    /// for their mail.
    pub(super) fn watch_coming_back(&mut self) {
        let now = Instant::now();
        let mut coming_back = std::mem::take(&mut self.coming_back);
        coming_back.retain(|&id, agent| {
            self.panes.contains_key(&id) && {
                let (runs, ready) = self.runs_and_ready(id);
                !agent.is_back(runs, ready, now)
            }
        });
        self.coming_back = coming_back;
    }

    /// Whether a program other than the shell is in front in pane `id`, and
    /// whether it shows it is ready for input.
    fn runs_and_ready(&self, id: PaneId) -> (bool, bool) {
        let Some(pane) = self.panes.get(&id) else {
            return (false, false);
        };
        let runs = !crate::agent::is_shell(&pane.foreground_argv());
        let program = pane.program();
        let standing = input_standing(pane.input_line(), program.as_deref(), &pane.screen());
        let ready = keeper::ready_now(
            matches!(
                self.agent_now(id),
                Some(AgentState::Idle | AgentState::Done)
            ),
            standing.map(|text| text.trim().is_empty()),
            pane.reported == Some(AgentState::Idle),
        );
        (runs, ready)
    }
}

impl Entered {
    /// A message the server before an update had typed in: watched on, but
    /// Enter does not go again. Whether the user has written in that pane
    /// since is not known here, and an Enter would send their line.
    ///
    /// `speaks`: its agent says which prompts it takes, `prompts`: how many
    /// it has said to this server.
    pub(super) fn handed_over(mail: Mail, speaks: bool, prompts: u64) -> Entered {
        let now = Instant::now();
        let age = Duration::from_secs(unix_now().saturating_sub(mail.at));
        Entered {
            pane: mail.pane,
            at: now,
            since: now.checked_sub(age).unwrap_or(now),
            typed_at: mail.at,
            seq: mail.seq,
            from: mail.from,
            told: false,
            text: mail.text,
            tries: ENTER_TRIES_SEEN,
            prompts,
            began: false,
            speaks,
        }
    }

    /// The message that was typed in, as the mailbox had it.
    pub(super) fn as_mail(&self) -> Mail {
        Mail {
            seq: self.seq,
            pane: self.pane,
            from: self.from.clone(),
            text: self.text.clone(),
            at: self.typed_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{MailNote, Ping, Request};

    /// An app whose pane 0 runs a stand-in agent, with a state file's path
    /// of its own; the panes `also` stand in as well.
    fn app_with_panes(name: &str, also: &[PaneId]) -> App {
        let dir = crate::testdir::root().join(format!("mail-kept-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = after_a_crash(&dir);
        for &id in [0].iter().chain(also) {
            let log = dir.join(format!("got-{id}"));
            app.panes
                .insert(id, crate::app::tests::stand_in("❯ ", &log));
        }
        app
    }

    /// The next server of the session whose files are in `dir`: no panes
    /// yet, and nothing in memory.
    fn after_a_crash(dir: &std::path::Path) -> App {
        let (mut app, rx) = App::for_test();
        std::mem::forget(rx);
        app.state_path = Some(dir.join("work.json"));
        app.session_id = "0123456789ab".into();
        app.ws = crate::workspace::Workspace::new(0);
        app
    }

    fn dir_of(app: &App) -> std::path::PathBuf {
        app.state_path.as_ref().unwrap().parent().unwrap().into()
    }

    /// What is written down of `app`'s session, as text and stage.
    fn written(app: &App) -> Vec<(String, Stage)> {
        let state = app.state_path.as_ref().unwrap();
        let kept = mailstore::read(state, &app.session_id).unwrap();
        kept.map_or_default(|kept| kept.mail)
            .into_iter()
            .map(|kept| (kept.mail.text, kept.stage))
            .collect()
    }

    fn notes(app: &App, what: MailWhat) -> Vec<&MailNote> {
        app.mail_log.iter().filter(|n| n.what == what).collect()
    }

    /// Posts `text` and lets the hook of pane 0 fetch it.
    fn hand_over(app: &mut App, text: &str) {
        app.post_mail(0, "keeper", text, text);
        app.take_mail(0, false).unwrap();
    }

    /// `imkr msg --wait` goes by it: the turn with the message is over once
    /// the agent has ended more turns than when it took it.
    #[test]
    fn a_taken_message_says_how_many_turns_its_agent_had_ended() {
        let mut app = app_with_panes("turns", &[]);
        let mut says = |event: &str, state| {
            app.request(Request::Status {
                pane: 0,
                state: Some(state),
                session: None,
                transcript: None,
                reason: None,
                event: Some(event.into()),
                prompt: None,
                agent: None,
                asks: None,
                turn: None,
            })
            .unwrap();
            hand_over(&mut app, event);
            (app.panes[&0].turns, app.mail_log.last().unwrap().turns)
        };
        assert_eq!(says("UserPromptSubmit", AgentState::Working), (0, Some(0)));
        assert_eq!(says("Stop", AgentState::Idle), (1, Some(1)));
        assert_eq!(says("StopFailure", AgentState::Failed), (2, Some(2)));
        assert_eq!(says("Notification", AgentState::Blocked), (2, Some(2)));
    }

    #[test]
    fn mail_is_written_down_wherever_it_waits() {
        let mut app = app_with_panes("stages", &[1]);
        hand_over(&mut app, "fetched");
        app.post_mail(0, "keeper", "typed", "typed");
        let typed = app.mailbox.pop().unwrap();
        app.watch_enter(0, &typed.text, typed.seq, &typed.from);
        app.post_mail(0, "keeper", "waits", "waits");
        // Typed by `imkr send`: nobody's message.
        app.watch_enter(1, "a command", 0, "");
        app.keep_mail().unwrap();
        assert_eq!(
            written(&app),
            [
                ("fetched".to_owned(), Stage::Handed),
                ("typed".to_owned(), Stage::Typed),
                ("waits".to_owned(), Stage::Waiting),
            ]
        );
    }

    /// The receipt of `imkr msg` promises the message: it has to be on the
    /// disk when the receipt goes out, not with the next round.
    #[test]
    fn a_message_is_written_down_before_its_receipt() {
        let mut app = app_with_panes("receipt", &[]);
        app.coming_back.insert(0, ComingBack::default());
        let receipt = app
            .request(Request::Message {
                to: "0".into(),
                text: "go on".into(),
                from: "the user".into(),
            })
            .unwrap();
        assert_eq!(receipt["queued"], true, "{receipt}");
        assert!(receipt["unkept"].is_null(), "{receipt}");
        let written = written(&app);
        assert_eq!(written.len(), 1, "{written:?}");
        assert!(written[0].0.ends_with("go on"), "{written:?}");
    }

    #[test]
    fn a_bee_on_the_board_is_written_down_before_the_receipt() {
        let mut app = app_with_panes("board", &[]);
        app.keeper = true;
        let receipt = app
            .request(Request::Message {
                to: "0".into(),
                text: "[imkr] bee api (box:api/0) is done: tests green".into(),
                from: "box:api/0".into(),
            })
            .unwrap();
        assert_eq!(receipt["board"], true, "{receipt}");
        let state = app.state_path.as_ref().unwrap();
        let kept = mailstore::read(state, &app.session_id).unwrap().unwrap();
        assert_eq!(kept.pings, app.pings);
        assert_eq!(kept.pings.len(), 1);
    }

    /// Delivery goes on when the disk does not take it, but the receipt
    /// does not promise what would not hold.
    #[test]
    fn a_message_that_cannot_be_written_down_is_accepted_and_said_to_be_at_risk() {
        let mut app = app_with_panes("unwritable", &[]);
        app.coming_back.insert(0, ComingBack::default());
        // A file where the folder has to be.
        std::fs::write(dir_of(&app).join("mail"), "").unwrap();
        let receipt = app
            .request(Request::Message {
                to: "0".into(),
                text: "go on".into(),
                from: "the user".into(),
            })
            .unwrap();
        assert_eq!(receipt["queued"], true, "{receipt}");
        let unkept = receipt["unkept"].as_str().unwrap();
        assert!(!unkept.contains("go on"), "the text in an error: {unkept}");
        assert_eq!(app.mailbox.len(), 1);
        // Once the folder can be made it is written after all.
        std::fs::remove_file(dir_of(&app).join("mail")).unwrap();
        app.keep_mail().unwrap();
        assert_eq!(written(&app).len(), 1);
    }

    /// Mail a hook fetched moves with its pane (`HandoverPane::handed`) and
    /// keeps the number the session before gave it.
    #[test]
    fn mail_moved_in_is_not_taken_for_the_message_of_that_number_here() {
        let mut app = app_with_panes("moved-number", &[]);
        app.post_mail(0, "keeper", "a message of this session", "own");
        let own = app.mailbox.pop().unwrap();
        app.note_became(0, MailWhat::Confirmed, None, own.seq);
        app.panes.get_mut(&0).unwrap().handed.push(Mail {
            text: "from the session before".into(),
            // Its number there: the pane has got another here.
            pane: 9,
            ..own.clone()
        });
        app.number_moved_mail(0);
        app.keep_mail().unwrap();
        let state = app.state_path.clone().unwrap();
        let kept = mailstore::read(&state, &app.session_id).unwrap().unwrap();
        assert_ne!(kept.mail[0].note, "a message of this session");
        assert_eq!(kept.mail[0].mail.pane, 0);
        app.give_back_mail(0, "its agent's session ended first");
        assert!(
            notes(&app, MailWhat::Again)
                .iter()
                .all(|n| n.about != Some(own.seq)),
            "said of a message that arrived long ago"
        );
    }

    #[test]
    fn mail_from_before_a_crash_waits_again_and_is_said_to() {
        let mut app = app_with_panes("again", &[]);
        hand_over(&mut app, "first");
        app.post_mail(0, "keeper", "second", "second");
        app.mailbox[0].at = 1_700_000_000;
        app.keep_mail().unwrap();
        let (seq, pane) = (app.mail_seq, app.panes.remove(&0).unwrap());

        let mut next = after_a_crash(&dir_of(&app));
        next.panes.insert(0, pane);
        assert!(next.bring_back_mail().is_some());
        let texts: Vec<_> = next.mailbox.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["first", "second"]);
        let why: Vec<_> = notes(&next, MailWhat::Again)
            .iter()
            .map(|n| (n.about, n.why.as_deref()))
            .collect();
        assert_eq!(
            why,
            [
                (
                    Some(next.mailbox[0].seq),
                    Some("imkr's server stopped before its agent showed it had it")
                ),
                (
                    Some(next.mailbox[1].seq),
                    Some("imkr's server stopped before it arrived")
                ),
            ]
        );
        // Numbers go on, or one would come to mean two messages.
        assert!(
            next.mail_log
                .iter()
                .all(|n| n.about.is_none() || n.seq > seq)
        );
        // Not overdue for the time there was no server.
        assert!(unix_now() - next.mailbox[1].at < 60);
        // Nothing is typed before the agent shows it is ready.
        next.deliver_mail();
        assert_eq!(next.mailbox.len(), 2);
        assert_eq!(next.mail_why(0), Some(STARTING_AGAIN));
    }

    #[test]
    fn mail_whose_pane_did_not_come_back_is_said_not_to_have_arrived() {
        let mut app = app_with_panes("pane-gone", &[]);
        app.post_mail(0, "keeper", "go on", "go on");
        app.keep_mail().unwrap();
        let mut next = after_a_crash(&dir_of(&app));
        assert!(next.bring_back_mail().is_some());
        assert_eq!(next.mailbox, []);
        let late = notes(&next, MailWhat::Overdue);
        assert_eq!(late.len(), 1);
        assert!(
            late[0]
                .why
                .as_deref()
                .unwrap()
                .contains("did not come back"),
            "{late:?}"
        );
    }

    #[test]
    fn bees_on_the_board_survive_a_crash() {
        let mut app = app_with_panes("pings", &[]);
        let ping = |pane| Ping {
            pane,
            from: "claude@here:bee/0".into(),
            bee: "bee".into(),
            word: "done".into(),
            at: 1_700_000_000,
        };
        app.pings = vec![ping(0), ping(5)];
        app.keep_mail().unwrap();
        let pane = app.panes.remove(&0).unwrap();
        let mut next = after_a_crash(&dir_of(&app));
        next.panes.insert(0, pane);
        assert_eq!(next.bring_back_mail(), None, "a ping is no message");
        assert_eq!(next.pings, [ping(0)]);
    }

    #[test]
    fn closing_a_pane_says_its_mail_never_arrived() {
        let mut app = app_with_panes("closed", &[1]);
        hand_over(&mut app, "fetched");
        app.post_mail(0, "keeper", "waits", "waits");
        app.post_mail(1, "keeper", "another pane's", "another pane's");
        app.mail_of_closed(0, "its pane was closed");
        let why: Vec<_> = notes(&app, MailWhat::Overdue)
            .iter()
            .map(|n| (n.pane, n.why.as_deref()))
            .collect();
        assert_eq!(why, [(0, Some("its pane was closed")); 2]);
        app.keep_mail().unwrap();
        assert_eq!(
            written(&app),
            [("another pane's".to_owned(), Stage::Waiting)]
        );
        // With the last pane the session ends: its mail stays for when the
        // session is brought back, and is not said to be lost.
        app.finish_mail();
        app.mail_of_closed(1, "its pane was closed");
        app.mailbox.clear();
        app.keep_mail().unwrap();
        assert_eq!(notes(&app, MailWhat::Overdue).len(), 2);
        assert_eq!(written(&app).len(), 1);
    }

    /// After an update the agent may still be at the turn it was at when
    /// the message was typed: that is no sign it took it. And Enter does
    /// not go again, as the user may have written there since.
    #[test]
    fn a_message_typed_before_an_update_is_watched_but_never_entered_again() {
        let mut app = app_with_panes("typed-update", &[]);
        let mail = Mail {
            seq: 4,
            pane: 0,
            from: "keeper".into(),
            text: "❯".into(),
            at: unix_now() - 60,
        };
        app.entered
            .push(Entered::handed_over(mail.clone(), true, 0));
        app.panes.get_mut(&0).unwrap().reported = Some(AgentState::Working);
        // The first look notes that it works, the second would act on it.
        app.check_entered();
        app.check_entered();
        assert_eq!(app.entered.len(), 1, "taken for arrived");
        assert_eq!(app.entered[0].tries, ENTER_TRIES_SEEN, "Enter went again");
        assert_eq!(notes(&app, MailWhat::Confirmed).len(), 0);
        assert_eq!(app.entered[0].as_mail(), mail);
    }

    #[test]
    fn an_agent_is_back_once_it_has_looked_ready_for_a_moment() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut agent = ComingBack::default();
        // The shell it is started from.
        assert!(!agent.is_back(false, true, at(0)));
        assert!(!agent.is_back(true, true, at(1000)));
        // Drawn again while it starts: that does not count.
        assert!(!agent.is_back(true, false, at(1500)));
        assert!(!agent.is_back(true, true, at(1900)));
        assert!(!agent.is_back(true, true, at(2500)));
        assert!(agent.is_back(true, true, at(2600)));
        // One that never shows it is not waited for forever, from when it
        // runs: at boot its shell may stand there for hours.
        let mut silent = ComingBack::default();
        assert!(!silent.is_back(false, false, at(0)));
        assert!(!silent.is_back(true, false, at(500_000)));
        assert!(!silent.is_back(true, false, at(619_000)));
        assert!(silent.is_back(true, false, at(620_000)));
    }
}
