use std::collections::HashSet;
use std::thread;
use std::time::Instant;

use anyhow::Result;

use crate::agent::{self, AgentState};
use crate::bindings::Command;
use crate::conversation::Asks;
use crate::layout::{Axis, PaneId};
use crate::locks::Recover;
use crate::pane::Pane;
use crate::plain;
use crate::protocol::{self, Reply, Request};
use crate::workspace::Workspace;

use super::conversation::last_lines;
use super::{App, SendDone, Throw, imkrs_line, input_standing, type_keys};

/// Up to how many characters a bee's message goes into its keeper's
/// conversation in full; a longer one is a report and is filed.
const REPORT_IN_FULL: usize = 400;

/// How long a filed report is kept, in seconds.
const REPORTS_KEPT: u64 = 14 * 24 * 3600;

/// Writes the report `text` of bee `from` into keeper `keeper`'s folder,
/// `berichte/<time>-<bee>.md`, and clears out reports older than
/// `REPORTS_KEPT`. Returns the file.
fn file_report(keeper: &str, from: &str, text: &str) -> std::io::Result<std::path::PathBuf> {
    let folder = crate::keeper::dir(keeper)
        .map_err(std::io::Error::other)?
        .join("berichte");
    std::fs::create_dir_all(&folder)?;
    let now = crate::persist::now();
    if let Ok(entries) = std::fs::read_dir(&folder) {
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > REPORTS_KEPT);
            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let bee: String = from
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut path = folder.join(format!("{now}-{bee}.md"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = folder.join(format!("{now}-{bee}-{n}.md"));
    }
    std::fs::write(&path, format!("# Report from {from}\n\n{text}\n"))?;
    Ok(path)
}

/// What a keeper's conversation gets of a filed report: its
/// beginning, how long it is and the file to read the whole of it in.
fn report_line(text: &str, path: &std::path::Path) -> String {
    let start: String = text.chars().take(160).collect();
    format!(
        "{}… [report, {} characters — read it whole before acting on it: {}]",
        start.trim_end(),
        text.chars().count(),
        path.display()
    )
}

/// Whether a state an agent just reported shows that it survived a
/// hand-over of its mail, so the copy kept for it can go.
///
/// Any state at all counts. `Pane::handed` only has to answer one
/// question: is the agent that was given the mail still there and running
/// its hooks? A living agent reports constantly, and the hand-over's own
/// report arrives before `Request::TakeMail` in the same `imkr status`
/// run — so the next report is a later one.
///
/// `Working` alone would not do, tempting as it is. After a `Stop` with
/// `decision: block` the agent carries on in the same run without a new
/// user prompt, so it reports `working` only if it uses a tool. One that
/// answers a message in text alone — "understood, doing it" — never fires
/// a hook that says working, and the copy would sit there until the next
/// SIGTERM and then be delivered a second time. Waiting for a signal that
/// does not always come turns the rare duplicate into the normal case.
///
/// Whoever tightens this because a stricter signal sounds safer: name the
/// hook that reports it on a turn where the agent answers in text alone.
/// There is none. The absence of this signal is what triggers a
/// re-delivery, so a signal that rarely arrives makes re-delivery the
/// default — worse than the loss it was built against.
fn handed_done(reported: Option<AgentState>) -> bool {
    reported.is_some()
}

/// Whether a hook of agent `hook` speaks for another agent than `pane`,
/// the one running in the pane. An agent that the pane's agent started
/// inherits `IMKR_PANE`, and its hooks report to the pane: measured with a
/// `codex exec` run by Claude Code (#1972), which gave the pane Codex's
/// session, made it look done while Claude worked on, took its mail and
/// had the Wabe told that Claude's session ended. Only two names that
/// differ prove it: a hook that does not say who it is (pi, an older imkr)
/// and a pane whose agent imkr does not recognise by itself (`timeout 300
/// codex`, a shell in front, an alias from `extra_agents`) are taken as
/// before.
fn foreign(hook: Option<&str>, pane: Option<&str>) -> bool {
    matches!((hook, pane), (Some(hook), Some(pane)) if hook != pane)
}

impl App {
    /// The agent of `pane` when a hook of `agent` is not its own and must
    /// change nothing there, see `foreign`.
    pub(super) fn foreign_hook(&self, pane: PaneId, agent: Option<&str>) -> Option<String> {
        let p = self.panes.get(&pane)?;
        if p.remote_agent().is_some() {
            return None;
        }
        let own = crate::agent::known_agent(&p.foreground_argv());
        foreign(agent, own).then(|| own.unwrap_or_default().to_owned())
    }
}

/// Who typed with `Request::Send` when the request does not say: an older
/// imkr that did not send it, or a caller that left it out.
const UNKNOWN_SENDER: &str = "an unknown sender";

/// How much of what stands in an input line a refusal quotes: enough to
/// recognise it, not the whole of a pasted briefing.
const SHOWN_INPUT: usize = 40;

/// `text` as a refusal quotes it: one line, short enough to recognise.
fn quoted(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut shown: String = one_line.chars().take(SHOWN_INPUT).collect();
    if one_line.chars().count() > SHOWN_INPUT {
        shown.push('…');
    }
    format!("«{shown}»")
}

/// Why `imkr send` must not type into a pane, `None` when it
/// may. `standing` is what imkr sees in its input line (`None`: it cannot
/// see one), `drafting` whether the user began a line there by hand.
///
/// What is on the screen decides where imkr can see it. Where it cannot,
/// it refuses: see the last arm.
///
/// `lately`: keys came in so lately that the screen may not show them yet
/// (`Pane::typed_lately`). Then an empty line on the screen proves
/// nothing — measured: an `imkr send` right after a paste saw the line
/// empty and sent the paste along with its own Enter.
pub(super) fn send_hold(standing: Option<&str>, drafting: bool, lately: bool) -> Option<String> {
    if lately && standing.is_none_or(|text| text.trim().is_empty()) {
        return Some("keys went in a moment ago that its screen does not show yet".to_owned());
    }
    match standing {
        Some(text) if !text.trim().is_empty() => {
            Some(format!("its input line holds {}, unsent", quoted(text)))
        }
        Some(_) => None,
        None if drafting => Some("somebody began a line there and has not sent it".to_owned()),
        // imkr cannot see this program's input line, so it cannot know
        // what stands there — and an unknown line is a reason NOT to
        // type, not a reason to. Not because this is common: it is not
        // (measured which programs land here, see
        // `Pane::input_line`: everything but Claude Code and Codex — every
        // shell measured, vim, pi not measured). Because in this case the
        // harm has no bound. In an agent a stale line is a prompt; in a
        // shell — a revived session brings back its windows as shells —
        // it is a command line, and the Enter of `send` runs whatever
        // stands there, which nothing can take back. Letting `send` through
        // here, so that it stays useful for programs imkr does not know,
        // would weigh the convenience of the common case against harm
        // that was never measured.
        // `--append` is the deliberate way past it, for whoever knows
        // what stands there.
        None => Some("imkr cannot see its input line and cannot tell what stands there".to_owned()),
    }
}

/// Why `imkr send --clear` must not empty an input line holding `standing`,
/// `None` when it may: only a line imkr filled itself
/// (`imkrs_line`) is cleared.
///
/// What `--clear` throws away may be the half-written line of a person,
/// which was never stored anywhere and cannot be had back. A stuck message
/// imkr typed in, it can clear: that one is in `imkr mail`. Everything
/// else is left to whoever sits at the pane — there is no switch past
/// this, because a switch that lifts a lock becomes a habit.
///
/// `came_over`: the pane came over from another server process (`imkr
/// update`, a moved window, `Pane::came_over`), and what imkr typed before
/// that is not known here. Refusing then is fail-closed on purpose — and
/// the refusal SAYS that this is the reason (the keeper's condition): the
/// first `--clear` after every update refuses, and without the reason in
/// the message that looks like a bug somebody goes looking for.
pub(super) fn clear_hold(
    standing: &str,
    filled: Option<Instant>,
    typed: Option<Instant>,
    came_over: bool,
) -> Option<String> {
    if imkrs_line(filled, typed) {
        return None;
    }
    let shown = quoted(standing);
    Some(if filled.is_some() {
        format!(
            "its input line holds {shown}, and somebody typed into it by hand after imkr \
             did — that may be a person's work, so nothing was cleared"
        )
    } else if came_over {
        format!(
            "its input line holds {shown}, and imkr cannot tell who typed that: this pane \
             came over from an imkr before `imkr update` (or from another session), and \
             what was typed in before that is not known here. Not an error — it refuses \
             on purpose, since it may be a person's work, so nothing was cleared"
        )
    } else {
        format!(
            "its input line holds {shown}, which imkr did not type in itself — it may be \
             a person's work, so nothing was cleared"
        )
    })
}

/// The keys that empty an input line holding `standing` without sending
/// anything: per row Ctrl+K (to its end), Ctrl+U (to its
/// start) and Backspace (into the row above), plus one round more.
///
/// Measured on Claude Code: Ctrl+U alone only deletes back to the start of
/// the row the cursor is on, and a cursor in the middle leaves the rest.
/// Not Esc Esc, which also empties it but stops an agent that is working,
/// and never Ctrl+C, which on an empty line ends Claude Code. All three
/// keys do the same in zsh and bash. Whether it worked, the caller reads
/// back from the screen — these are keys, not a promise.
fn clearing_keys(standing: &str) -> String {
    "\x0b\x15\x7f".repeat(standing.lines().count() + 1)
}

/// The note `imkr mail` shows for what `send_into` did: who
/// typed what into the pane, who was refused, who cleared it. `None` for
/// clearing a line that was empty already — nothing happened to it.
///
/// `from` is what the caller said about itself (`Request::Send::from`):
/// attribution, not proof — whoever wants to lie can. It fully serves to
/// tell mix-ups apart, and those are the likely case. A note a log shows
/// looks more certain than it is; this one is attribution only.
fn send_note(done: &SendDone, from: &str, text: &str, enter: bool) -> Option<protocol::MailNote> {
    let (what, text, why) = match done {
        SendDone::Typed => (
            protocol::MailWhat::Send,
            if enter {
                format!("{text} ⏎")
            } else {
                text.to_owned()
            },
            None,
        ),
        SendDone::Refused(why) => (
            protocol::MailWhat::Refused,
            text.to_owned(),
            Some(why.clone()),
        ),
        SendDone::Kept(why) => (
            protocol::MailWhat::Refused,
            "--clear".to_owned(),
            Some(why.clone()),
        ),
        SendDone::Cleared(Some(was)) if !was.is_empty() => (
            protocol::MailWhat::Cleared,
            String::new(),
            Some(was.clone()),
        ),
        SendDone::Cleared(_) => return None,
    };
    Some(protocol::MailNote {
        at: 0,
        seq: 0,
        pane: 0,
        peer: from.to_owned(),
        sent: false,
        text,
        what,
        about: None,
        why,
        turns: None,
    })
}

/// What `Request::Send` does to the pane itself: refuse,
/// empty its input line, or type. Apart from `App` so that a test can
/// hand it a real pane and look at what the program in it got.
pub(super) fn send_into(
    p: &mut Pane,
    text: &str,
    enter: bool,
    guard: bool,
    clear: bool,
) -> Result<SendDone, String> {
    let program = p.program();
    let standing = input_standing(p.input_line(), program.as_deref(), &p.screen());
    if clear {
        if let Some(was) = standing.as_deref().filter(|was| !was.is_empty()) {
            if let Some(why) = clear_hold(was, p.filled(), p.last_typed(), p.came_over()) {
                return Ok(SendDone::Kept(why));
            }
            p.write(clearing_keys(was).as_bytes())
                .map_err(|e| e.to_string())?;
        }
        return Ok(SendDone::Cleared(standing));
    }
    if guard && let Some(why) = send_hold(standing.as_deref(), p.drafting(), p.typed_lately()) {
        return Ok(SendDone::Refused(why));
    }
    type_keys(p, text, enter)?;
    Ok(SendDone::Typed)
}

/// The hook event with which an agent says it took an input line, and so
/// that what was typed there went off (`Pane::prompts`).
const PROMPT_EVENT: &str = "UserPromptSubmit";

/// The hook event with which an agent says it has started (Claude Code:
/// also after `/clear` and on resume), with no turn behind it yet
/// (`Pane::fresh_start`).
const START_EVENT: &str = "SessionStart";

/// The hook events with which an agent says its turn is over
/// (`Pane::turns`): done, or failed.
const END_EVENT: &str = "Stop";
const FAIL_EVENT: &str = "StopFailure";

/// The account `tool:name` of this machine's store with the store, if
/// it is logged in.
fn logged_in_account(
    tool: &str,
    name: &str,
) -> Result<(crate::account::Store, crate::account::Account), String> {
    let store = crate::account::Store::here().map_err(|e| format!("{e:#}"))?;
    let account = store
        .find(tool, name)
        .ok_or(format!("no {tool} account {name}, see `imkr account`"))?;
    if !store.logged_in(&account) {
        return Err(format!(
            "{tool} account {name} is not logged in: `imkr account login {tool}:{name}`"
        ));
    }
    Ok((store, account))
}

impl App {
    /// Answers a request from `imkr status`, `list`, `send` or `new`.
    pub(super) fn request(&mut self, request: Request) -> Reply {
        match request {
            // Needs the connection, see `handle`.
            Request::Tap { .. } => Err("a tap is asked for on its own connection".into()),
            Request::Conversation { .. } => Err("answered by a thread, see `converse`".into()),
            Request::Status {
                pane,
                state,
                session,
                transcript,
                reason,
                event,
                prompt,
                agent,
                asks,
                turn,
            } => {
                // An agent in a pane that moved on still reports here.
                if let Some((socket, there)) = self.moved.get(&pane).cloned() {
                    let request = Request::Status {
                        pane: there,
                        state,
                        session,
                        transcript,
                        reason,
                        event,
                        prompt,
                        agent,
                        asks,
                        turn,
                    };
                    thread::spawn(move || crate::client::request_at(&socket, request));
                    return Ok(serde_json::json!({ "pane": pane, "moved": true }));
                }
                if let Some(other) = self.foreign_hook(pane, agent.as_deref()) {
                    return Ok(serde_json::json!({ "pane": pane, "ignored": other }));
                }
                let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
                p.reported = state;
                // Its dialog comes up only after its hook.
                p.at_input_since = None;
                p.failure = reason;
                // Said once when it begins to ask. Which of them waits its
                // dialog says: helper agents ask side by side, one goes on
                // or the agent itself stops while another waits, and no
                // hook tells of an answer. A prompt does not end them either:
                // Claude Code sends one by itself when a helper is through,
                // and the dialog of the next one stands there still.
                if let Some(asks) = asks {
                    p.note_asked(asks);
                } else if state.is_none() {
                    p.asked.clear();
                } else if event.as_deref() == Some(PROMPT_EVENT) {
                    p.asked.retain(Asks::is_permission);
                }
                // The agent took an input line: the only proof that what
                // was typed there really went off. What it took is
                // kept with it, because the count alone proved to be
                // forgeable.
                if event.as_deref() == Some(START_EVENT) {
                    p.fresh_start = true;
                }
                if event.as_deref() == Some(PROMPT_EVENT) {
                    if let (Some("codex"), Some(session), Some(turn)) =
                        (agent.as_deref(), &session, &turn)
                    {
                        p.begin_codex_turn(session, turn, prompt.as_deref().unwrap_or_default());
                    }
                    p.note_prompt(prompt);
                }
                match event.as_deref() {
                    Some(END_EVENT) => p.turns += 1,
                    Some(FAIL_EVENT) => {
                        p.turns += 1;
                        p.failed_turn = Some(p.turns);
                    }
                    _ => {}
                }
                if session.is_some() {
                    p.session = session;
                    p.session_reports += 1;
                }
                if transcript.is_some() {
                    p.transcript = transcript;
                }
                self.status_taken(pane, state);
                // A keeper's hook keeps what it told the user (`heard`).
                Ok(serde_json::json!({
                    "pane": pane,
                    "keeper": self.keeper,
                    "name": protocol::session_name(),
                }))
            }
            // Answered on its connection, see `ask_leave`.
            Request::AskLeave { .. } => Err("a hook asks on its own connection".into()),
            Request::GiveLeave {
                pane,
                id,
                allow,
                by,
            } => self.give_leave(pane, &id, allow, &by),
            Request::Notify { text, title, pane } => {
                self.notify_request(text, title, pane);
                Ok(serde_json::json!({ "notified": true }))
            }
            Request::List => Ok(self.list()),
            Request::CodexTurn {
                sessions,
                turn,
                prompt,
                terminals,
            } => Ok(self.codex_turn(&sessions, turn.as_deref(), prompt.as_deref(), &terminals)),
            Request::Rename { target, name } => self.rename(target, name),
            Request::Note { pane, text } => self.note(pane, text),
            Request::Popup {
                name,
                title,
                command,
                cwd,
            } => {
                self.toggle_popup(&name, title, &command, cwd.as_deref())
                    .map_err(|e| format!("{e:#}"))?;
                Ok(serde_json::json!({ "popup": name, "shown": self.popup_shown }))
            }
            Request::Places => self.places_reply(),
            Request::Operator => self.operator(),
            Request::OpenSessions => {
                self.open_sessions();
                Ok(serde_json::json!({}))
            }
            Request::NewWindow => {
                self.run_command(Command::NewWorkspace)
                    .map_err(|e| format!("{e:#}"))?;
                Ok(serde_json::json!({}))
            }
            Request::Reveal { pane } => {
                self.reveal(pane);
                Ok(serde_json::json!({ "pane": pane }))
            }
            Request::Seen { pane } => {
                // Somebody ticked the line off in AI Brain's inbox.
                // `was` so the caller can tell "cleared" from "there was
                // nothing": only the first says the ✦ really went.
                let was = self.unseen.remove(&pane);
                Ok(serde_json::json!({ "pane": pane, "was": was }))
            }
            Request::Flash { text } => {
                self.flash = Some(text);
                Ok(serde_json::json!({}))
            }
            Request::ScreenAsk { who, what } => Ok(self.screen_ask(&who, &what)),
            Request::PasteImage { data, ending } => self.paste_image(&data, &ending),
            Request::UseAccount { tool, name, pane } => self.use_account(tool, name, pane),
            Request::SwitchAccount {
                tool,
                name,
                pane,
                brief,
                dir,
                source_session,
            } => {
                let (_, account) = logged_in_account(&tool, &name)?;
                self.switch_account(
                    pane,
                    &account,
                    Throw::Never,
                    brief.as_deref(),
                    dir.as_deref(),
                    source_session.as_deref(),
                )
            }
            Request::ReloadConfig => {
                self.reload_config();
                Ok(serde_json::json!({}))
            }
            Request::ReloadPlugins => {
                self.load_plugins();
                Ok(serde_json::json!({ "plugins": self.own_plugins.len() }))
            }
            Request::Later { set, by } => {
                self.later = set.then(|| protocol::Later {
                    at: super::unix_now(),
                    by: by.unwrap_or_else(protocol::machine_name),
                });
                Ok(serde_json::json!({ "later": self.later }))
            }
            Request::Notepad { pane, edit } => self.notepad(pane, edit),
            Request::Keeper { mark, spawned } => {
                if spawned {
                    // A bee started from here: a keeper from now on,
                    // unless someone took the mark off by hand, or this is
                    // a bee itself, which stays under its keeper with its
                    // own bees nested below.
                    self.keeper |= !self.unmarked && self.by.is_none();
                } else {
                    if self.keeper && !mark {
                        crate::brain::keeper_ended(&protocol::session_name());
                    }
                    self.set_keeper(mark);
                }
                Ok(serde_json::json!({ "keeper": self.keeper }))
            }
            Request::Go { target } => {
                self.switch_session(target);
                Ok(serde_json::json!({}))
            }
            Request::MoveWindow { workspace, to } => {
                self.move_window(workspace.unwrap_or(self.workspace), &to)
            }
            Request::Message { to, text, from } => self.message(&to, &text, &from),
            Request::Sent { pane, to, text } => {
                if !self.panes.contains_key(&pane) {
                    return Err(format!("no pane {pane}"));
                }
                self.note_mail(pane, &to, true, &text);
                Ok(serde_json::json!({}))
            }
            Request::TakeMail {
                pane,
                digest,
                agent,
            } => {
                if self.foreign_hook(pane, agent.as_deref()).is_some() {
                    return Ok(serde_json::json!({ "pane": pane, "messages": [] }));
                }
                self.take_mail(pane, digest)
            }
            Request::Overdue {
                pane,
                to,
                text,
                why,
            } => self.overdue(pane, &to, &text, &why),
            Request::NotTaken {
                to,
                text,
                from,
                why,
            } => {
                let pane = self.addressee(&to)?;
                let what = protocol::MailWhat::Refused;
                self.note_what(pane, &from, false, &text, what, Some(&why));
                Ok(serde_json::json!({ "pane": pane }))
            }
            Request::Mail { who } => {
                let pane = who.as_deref().map(|who| self.addressee(who)).transpose()?;
                self.mail_state(pane)
            }
            Request::Read {
                pane,
                lines,
                styled,
                as_shown,
            } => {
                let p = self.panes.get(&pane).ok_or(format!("no pane {pane}"))?;
                // `input`: what stands unsent in its input line, `null`
                // where imkr cannot see one. `imkr send --clear`
                // reads it back to know the line is empty.
                let mut reply = serde_json::json!({
                    "pane": pane,
                    "input": p.input_line(),
                    // The words of an agent whose conversation imkr cannot
                    // read.
                    "said": crate::pane::last_said(p.screen().screen()),
                });
                if styled || as_shown {
                    let read = crate::styled::read(&p.screen(), lines, as_shown);
                    reply["text"] = read.text.into();
                    if styled {
                        reply["styles"] = serde_json::json!(read.styles);
                        // Only where there are any: most screens have none.
                        if read.links.iter().any(|links| !links.is_empty()) {
                            reply["links"] = serde_json::json!(read.links);
                        }
                    }
                    if as_shown {
                        reply["cursor"] = serde_json::json!(read.cursor);
                        reply["screen"] = serde_json::json!(read.screen);
                    }
                } else {
                    reply["text"] = p.read(lines).into();
                }
                Ok(reply)
            }
            Request::Fit { pane, holder, size } => {
                let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
                let size = size.map(|(rows, cols)| (rows.clamp(5, 500), cols.clamp(20, 1000)));
                p.hold(&holder, size, Instant::now() + super::FIT_LEASE)
                    .map_err(|e| format!("{e:#}"))?;
                let (rows, cols) = p.size();
                Ok(serde_json::json!({ "pane": pane, "rows": rows, "cols": cols }))
            }
            Request::Send {
                pane,
                text,
                enter,
                guard,
                clear,
                no_rights,
                no_dialog,
                from,
            } => {
                if no_dialog {
                    self.refuse_unseen_dialog(pane, from.as_deref(), &text)?;
                }
                self.send_keys(pane, &text, enter, guard, clear, no_rights, from)
            }
            Request::Scroll { pane, lines } => self
                .wheel_program(pane, lines)
                .map(|scrolled| serde_json::json!({ "scrolled": scrolled })),
            Request::Keys {
                pane,
                keys,
                from,
                for_the_user,
                no_dialog,
            } => {
                if no_dialog {
                    self.refuse_unseen_dialog(pane, from.as_deref(), &named(&keys))?;
                }
                self.send_named_keys(pane, &keys, from, for_the_user)
            }
            Request::New {
                command,
                float,
                workspace,
                cwd,
                fresh,
                by,
                ratio,
                above,
                below,
            } => {
                // Who asked for the session, not for the pane: given, it
                // marks this session from now on.
                self.take_by(by);
                let axis = if above || below {
                    Axis::Column
                } else {
                    Axis::Row
                };
                self.new_pane(&command, float, workspace, cwd, fresh, (axis, ratio, above))
            }
            Request::Worktree {
                name,
                command,
                cwd,
                fresh,
                by,
                base,
            } => {
                self.take_by(by);
                self.worktree_window(&name, &command, cwd, fresh, base.as_deref())
            }
            Request::Layout { name, save } => self
                .layout(&name, save)
                .map(|()| serde_json::json!({ "layout": name, "window": self.workspace })),
            Request::LastCommand { pane } => self
                .panes
                .get(&pane)
                .map(Pane::last_command)
                .ok_or(format!("no pane {pane}")),
            Request::Explain { pane } => self
                .panes
                .get(&pane)
                .map(Pane::explain)
                .ok_or(format!("no pane {pane}")),
            Request::Kill { pane } => self.kill(pane),
            Request::CloseWindow { workspace } => self.close_window(workspace),
            Request::Split { pane, how } => self.split_pane(pane, how, &[]),
            Request::Snapshot => serde_json::to_value(self.saved()).map_err(|e| e.to_string()),
            Request::RenameSession { name } => {
                self.rename_session(&name)?;
                Ok(serde_json::json!({ "session": name }))
            }
            Request::SetParent { by } => {
                self.take_by(Some(by));
                Ok(serde_json::json!({ "by": self.by }))
            }
            Request::SessionRenamed { from, to } => {
                self.follow_rename(&from, &to);
                Ok(serde_json::json!({ "by": self.by }))
            }
            Request::Upgrade { .. } => Err("an update is asked for on its own connection".into()),
        }
    }

    /// `imkr update` on connection `id`: becomes `exe` once this is
    /// answered. The connection ends with that, or is told why it failed.
    pub(super) fn ask_upgrade(&mut self, id: super::ClientId, exe: std::path::PathBuf) -> Reply {
        if !exe.is_file() {
            return Err(format!("{} does not exist", exe.display()));
        }
        self.upgrade_to = Some((exe, id));
        Ok(serde_json::json!({ "panes": self.panes.len() }))
    }

    /// `imkr note`: adds `text` to the notepad of pane `pane`, the
    /// focused one if none, and says what is on it.
    fn note(&mut self, pane: Option<PaneId>, text: Option<String>) -> Reply {
        let id = pane.unwrap_or(self.ws.focus);
        let pane = self.panes.get_mut(&id).ok_or(format!("no pane {id}"))?;
        if let Some(text) = text
            .map(|t| plain::lines(&t).trim().to_owned())
            .filter(|t| !t.is_empty())
        {
            pane.notes.push(crate::persist::Note { text, sent: false });
        }
        Ok(serde_json::json!({ "pane": id, "notes": pane.notes }))
    }

    /// `imkr notepad`, the phone's notepad: pane `pane`'s notes (the
    /// focused pane's without one) after `edit`. A note to send or remove
    /// is named by its place and its text, so an edit meant for a note
    /// that moved in between does nothing to another one.
    fn notepad(&mut self, pane: Option<PaneId>, edit: Option<protocol::NoteEdit>) -> Reply {
        use protocol::NoteEdit;
        let id = pane.unwrap_or(self.ws.focus);
        let notes = &mut self
            .panes
            .get_mut(&id)
            .ok_or(format!("no pane {id}"))?
            .notes;
        let named = |index: usize, text: &str| {
            if notes.get(index).is_some_and(|n| n.text == text) {
                Ok(index)
            } else {
                Err("that note is no longer there: the notepad changed, look again".to_owned())
            }
        };
        match edit {
            None => {}
            Some(NoteEdit::Add { text }) => {
                let text = plain::lines(&text).trim().to_owned();
                if text.is_empty() {
                    return Err("an empty note".into());
                }
                notes.push(crate::persist::Note { text, sent: false });
            }
            Some(NoteEdit::Remove { index, text }) => {
                let index = named(index, &text)?;
                notes.remove(index);
            }
            Some(NoteEdit::Send { index, text }) => {
                let index = named(index, &text)?;
                self.hand_note(id, index);
            }
        }
        let notes = self.panes.get(&id).map_or_default(|p| p.notes.clone());
        Ok(serde_json::json!({ "pane": id, "notes": notes }))
    }

    /// `imkr kill`: closes pane `pane`, never the last one.
    fn kill(&mut self, pane: PaneId) -> Reply {
        if !self.panes.contains_key(&pane) {
            return Err(format!("no pane {pane}"));
        }
        let popups: HashSet<PaneId> = self.popups.values().map(|p| p.pane).collect();
        if self.panes.keys().filter(|id| !popups.contains(id)).count() < 2 {
            return Err("the last pane is not closed this way".into());
        }
        self.close(pane);
        Ok(serde_json::json!({ "pane": pane, "closed": true }))
    }

    /// What follows an agent's status report in pane `pane`, after the
    /// pane took what it said.
    fn status_taken(&mut self, pane: PaneId, state: Option<AgentState>) {
        if let Some(p) = self.panes.get_mut(&pane) {
            // It reported after a hand-over: the agent is there and
            // running its hooks, so the copy kept for it can go.
            // The hand-over's own report came before its
            // `TakeMail`, so this one is a later one.
            if handed_done(state) {
                p.handed.clear();
            }
            if state.is_none() {
                // Now, not at the next look at the agents: by then it may
                // be gone, and would pass for one that was killed.
                if let Some(session) = &p.session {
                    self.wabe_seen.said_end(pane, session);
                }
                p.forget_transcript();
                // Its session ended (`SessionEnd`): whatever starts here
                // next has to prove its own hook again, else messages
                // would wait for a hook that never comes.
                p.takes_mail = false;
                // What the old session took proves nothing about what
                // is typed to the new one.
                p.submitted.clear();
            }
        }
        if state.is_none() {
            // Its session ended before it acted on what its hook
            // fetched: that mail goes back and is said out loud.
            self.give_back_mail(pane, "its agent's session ended first");
        }
        self.note_sitting(pane);
    }

    /// `imkr notify`: flashes `text` and sends it as a notification, under
    /// `title` or the name of pane `pane`.
    fn notify_request(&mut self, text: String, title: Option<String>, pane: Option<PaneId>) {
        let title = match (title, pane) {
            (Some(title), _) => title,
            (None, Some(id)) => self.pane_who(id).unwrap_or_else(|| "imkr".into()),
            (None, None) => "imkr".into(),
        };
        self.flash = Some(format!("{title}: {text}"));
        self.send_notification(&title, &text);
    }

    /// The sessions of every other machine known, as last listed.
    fn places_reply(&self) -> Reply {
        // Those that did not answer too, with why: the phone shows them off.
        let hosts: Vec<protocol::HostInfo> = self
            .places
            .lock_ok()
            .hosts
            .iter()
            .map(|(host, sessions)| protocol::HostInfo::answered(host.clone(), sessions.clone()))
            .collect();
        serde_json::to_value(hosts).map_err(|e| e.to_string())
    }

    /// Where the user sits and how long since they typed, as the
    /// client they last typed into tells.
    fn operator(&self) -> Reply {
        if self.clients.is_empty() {
            return Err("nobody is attached to this session".into());
        }
        // The client the user last typed into, not the active one:
        // that is also whichever attached or resized last.
        let typed = self
            .clients
            .iter()
            .filter_map(|c| Some((c.typed_at?, c)))
            .max_by_key(|&(at, _)| at);
        let (origin, idle) = match typed {
            Some((at, c)) => (c.caps.origin.clone(), Some(at.elapsed().as_secs())),
            None => (self.newest_origin(), None),
        };
        // A client on this machine tells no origin: the user sits here.
        Ok(serde_json::json!({
            "machine": origin
                .as_ref()
                .map_or_else(protocol::machine_name, |o| o.host.clone()),
            "via": origin.as_ref().and_then(|o| o.via.clone()),
            "here": origin.is_none(),
            "idle": idle,
        }))
    }

    /// `imkr account use`: the account `tool:name` for this session's
    /// new agents, or switched to in pane `pane`.
    fn use_account(&mut self, tool: String, name: String, pane: Option<PaneId>) -> Reply {
        let (store, account) = logged_in_account(&tool, &name)?;
        match pane {
            // For the session no entry means the default, so
            // `standard` is kept when another one is the default.
            None if name == store.default_of(&tool) => {
                self.accounts.remove(&tool);
                Ok(serde_json::json!({ "tool": tool, "account": name }))
            }
            None => {
                self.accounts.insert(tool.clone(), name.clone());
                Ok(serde_json::json!({ "tool": tool, "account": name }))
            }
            Some(id) => self.switch_account(id, &account, Throw::Never, None, None, None),
        }
    }

    /// `imkr msg`: posts `text` from `from` to the agent at `to` and
    /// delivers it if it can be.
    fn message(&mut self, to: &str, text: &str, from: &str) -> Reply {
        let pane = self.addressee(to)?;
        // As written, line breaks and all, for a report that is filed.
        let written = plain::lines(text);
        let (text, from) = (plain::line(text), plain::line(from));
        let from = from.as_str();
        if let Some(seq) = self.board_message(pane, from, &text) {
            let unkept = self.keep_mail().err().map(|e| format!("{e:#}"));
            return Ok(serde_json::json!({
                "unkept": unkept,
                "pane": pane,
                "queued": false,
                "why": null,
                "seq": seq,
                "agent": self.agent_now(pane).is_some(),
                "board": true,
            }));
        }
        // Anything else from a bee is news of its own: what it said
        // before is no longer what it waits with.
        self.pings
            .retain(|p| !crate::cli::same_address(&p.from, from));
        // An address can be answered; the user in a terminal is no pane.
        let header = if from.contains(':') {
            format!("[imkr message from {from}, answer with: imkr msg {from} <text>]")
        } else {
            format!("[imkr message from {from}]")
        };
        // A bee's long report to its keeper: the conversation gets its
        // beginning and where the rest lies. The user writing
        // from a terminal has no address and always goes in full.
        let body = if self.keeper
            && from.contains(':')
            && !self.config.keeper_reports_in_chat
            && text.chars().count() > REPORT_IN_FULL
        {
            match file_report(&protocol::session_name(), from, &written) {
                Ok(path) => report_line(&text, &path),
                Err(_) => text.clone(),
            }
        } else {
            text.clone()
        };
        let delivered = format!("{header} {body}");
        self.post_mail(pane, from, &text, &delivered);
        let seq = self.mail_seq;
        self.deliver_mail();
        // Before the receipt: accepted means it outlives this server.
        let unkept = self.keep_mail().err().map(|e| format!("{e:#}"));
        let queued = self.mailbox.iter().any(|m| m.pane == pane);
        let why = queued.then(|| self.mail_why(pane)).flatten();
        // Typed into an agent is not arrived: only the agent's own
        // word proves that, and `imkr msg --confirm` waits for it.
        // A pane without an agent — a shell — takes its
        // Enter and needs no proof.
        let agent = self.agent_now(pane).is_some();
        Ok(serde_json::json!({
            "pane": pane,
            "queued": queued,
            "why": why,
            "seq": seq,
            "agent": agent,
            "unkept": unkept,
            // As its agent reads it: what `imkr msg --wait` finds the
            // answer by.
            "delivered": delivered,
            "server": std::process::id(),
        }))
    }

    /// A message pane `pane` sent to `to` has not arrived, for `why`.
    fn overdue(&mut self, pane: PaneId, to: &str, text: &str, why: &str) -> Reply {
        if !self.panes.contains_key(&pane) {
            return Err(format!("no pane {pane}"));
        }
        self.note_what(pane, to, true, text, protocol::MailWhat::Overdue, Some(why));
        let what = format!("your message to {to} has not arrived: {why}");
        self.flash = Some(format!("✉ {what}"));
        self.notify(pane, "blocked", &what);
        Ok(serde_json::json!({ "pane": pane }))
    }

    /// Every pane with its workspace, program, state and directory.
    pub(super) fn list(&self) -> serde_json::Value {
        let mut panes = Vec::new();
        let mut all: Vec<(u8, &Workspace)> = self.hidden.iter().map(|(n, ws)| (*n, ws)).collect();
        all.push((self.workspace, &self.ws));
        all.sort_by_key(|(n, _)| *n);
        for (n, ws) in all {
            for (id, rect) in ws.rects(self.body) {
                let Some(pane) = self.panes.get(&id) else {
                    continue;
                };
                // Once: it reads /proc, and four fields need it.
                let program = pane.program();
                panes.push(serde_json::json!({
                    "pane": id,
                    "workspace": n,
                    "floating": ws.is_floating(id),
                    "focused": n == self.workspace && id == self.ws.focus,
                    "program": program,
                    "state": self.shown_state(id).map(AgentState::name),
                    "since": self.agents.get(&id).map(|(_, since)| since.elapsed().as_secs()),
                    "cwd": pane.cwd(),
                    "session": pane.session,
                    "name": pane.name,
                    "workspace_name": ws.name,
                    // Its place in the window, from the window's top left:
                    // a phone draws the layout small from it.
                    "rect": protocol::Area {
                        x: rect.x.saturating_sub(self.body.x),
                        y: rect.y.saturating_sub(self.body.y),
                        w: rect.width,
                        h: rect.height,
                    },
                    // The session's, repeated per pane like its window's
                    // name: the reply is a list of panes, and this is how
                    // `client::local_sessions` reads session-wide things.
                    "by": self.by,
                    "keeper": self.keeper,
                    "later": self.later,
                    // Its notepad's notes not handed over yet: the phone
                    // shows how many wait.
                    "notes": pane.notes.iter().filter(|n| !n.sent).count(),
                    "meta": pane.meta().map(agent::Meta::label),
                    "title": Some(pane.title_for(program.as_deref())).filter(|t| !t.is_empty()),
                    "account": pane.account_for(program.as_deref()),
                    // Whether its input line is seen empty, `null` where
                    // imkr sees none: `imkr spawn` types the briefing only
                    // into an agent that shows it is ready.
                    "input_empty": input_standing(
                        pane.input_line(),
                        program.as_deref(),
                        &pane.screen()
                    )
                    .map(|text| text.is_empty()),
                    // What its agent said of itself by hook or extension,
                    // `null` before it said anything: an agent that said
                    // it is idle is ready for `imkr spawn` as well.
                    "reported": pane.reported.map(AgentState::name),
                    // How many prompts it said it took (`UserPromptSubmit`):
                    // `imkr spawn` takes a fresh bee's first as its briefing
                    // gone off, also from an agent whose turn is over before
                    // anybody looks.
                    "prompts": pane.prompts,
                    // `imkr msg --wait`: the turns it said it ended, its
                    // conversation to read the answer in, and why it failed.
                    "turns": pane.turns,
                    "failed_turn": pane.failed_turn,
                    "transcript": pane.transcript,
                    "failure": (self.shown_state(id) == Some(AgentState::Failed)
                        || pane.reported == Some(AgentState::Failed))
                    .then(|| pane.failure_reason()),
                    // A command line waits for its shell's prompt
                    // (`type_when_ready`): `imkr spawn` says the shell
                    // asks something instead of waiting for the agent.
                    "shell_waits": self.at_prompt.contains_key(&id),
                    "tail": matches!(
                        self.shown_state(id),
                        Some(AgentState::Blocked | AgentState::Done | AgentState::Failed)
                    )
                    .then(|| last_lines(pane, self.shown_state(id))),
                }));
            }
        }
        serde_json::Value::Array(panes)
    }

    /// `Request::Send`: types into pane `pane`, refuses to, or empties its
    /// input line, and notes which for `imkr mail`.
    ///
    /// The refusal is the default of `imkr send` (`guard`), not something
    /// to remember: "look into the pane before you send" is a procedure,
    /// and a procedure that needs discipline is no lock. A sentence nobody
    /// owned up to once stood unsent in a bee's input line, the opposite of
    /// what its keeper had decided; the keeper's next `send` would have sent
    /// it along. Had it been `/exit` or `git push --force`, the keeper's own
    /// message would have set it off.
    #[allow(clippy::too_many_arguments)]
    fn send_keys(
        &mut self,
        pane: PaneId,
        text: &str,
        enter: bool,
        guard: bool,
        clear: bool,
        no_rights: bool,
        from: Option<String>,
    ) -> Reply {
        let from = from.unwrap_or_else(|| UNKNOWN_SENDER.to_owned());
        let rights = match self.panes.get(&pane) {
            Some(p) if no_rights => crate::agent::asks_for_rights(&p.screen()),
            Some(_) => None,
            None => return Err(format!("no pane {pane}")),
        };
        if let Some(rights) = rights {
            let why = format!(
                "pane {pane} asks for rights ({rights}): that is the user's to answer, \
                 nothing was typed, also not with --append. `imkr read --pane {pane}` shows it"
            );
            self.note_what(
                pane,
                &from,
                false,
                text,
                protocol::MailWhat::Refused,
                Some(&why),
            );
            return Err(why);
        }
        // Asked before typing: a shell that takes a command line may have
        // started the agent by the time the keys are in (`watch_enter`).
        let agent = self.agent_now(pane).is_some();
        let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
        let done = send_into(p, text, enter, guard, clear)?;
        if let Some(note) = send_note(&done, &from, text, enter) {
            self.note_what(
                pane,
                &note.peer,
                false,
                &note.text,
                note.what,
                note.why.as_deref(),
            );
        }
        match done {
            SendDone::Cleared(Some(input)) => {
                Ok(serde_json::json!({ "pane": pane, "input": input }))
            }
            SendDone::Cleared(None) => Err(format!(
                "imkr cannot see the input line of pane {pane}, so it cleared nothing"
            )),
            SendDone::Refused(why) => Err(format!(
                "pane {pane}: {why}, so nothing was typed — the Enter could have sent \
                 it along. `imkr read --pane {pane}` shows the pane; `--append` types \
                 anyway, `--clear` throws away a line imkr typed in itself"
            )),
            SendDone::Kept(why) => Err(format!(
                "pane {pane}: {why}. Whoever typed it can delete it in the pane"
            )),
            SendDone::Typed => {
                if enter && agent {
                    // Nobody's message: there is no delivery to confirm.
                    self.watch_enter(pane, text, 0, "");
                }
                Ok(serde_json::json!({ "pane": pane, "guarded": guard }))
            }
        }
    }

    /// Refuses `what`, typed by `from` where the agent's screen is not seen,
    /// unless it goes into the input line of the agent in `pane`. While that
    /// waits, its dialog would take it. And where no input line is in sight,
    /// there can be a dialog imkr does not know, or one the pane is too low
    /// to show.
    fn refuse_unseen_dialog(
        &mut self,
        pane: PaneId,
        from: Option<&str>,
        what: &str,
    ) -> Result<(), String> {
        let why = if self.waits(pane) {
            format!("pane {pane} waits for an answer in its terminal, nothing was typed")
        } else if self.hides_its_input_line(pane) {
            format!(
                "imkr does not see the input line of the agent in pane {pane}, \
                 so nothing was typed: look at its terminal"
            )
        } else {
            return Ok(());
        };
        self.note_what(
            pane,
            from.unwrap_or(UNKNOWN_SENDER),
            false,
            what,
            protocol::MailWhat::Refused,
            Some(&why),
        );
        Err(why)
    }

    /// Types the named `keys` into `pane` (`imkr send --key`), or
    /// none of them: an unknown name, or a pane that asks for rights,
    /// refuses the lot — for an agent; `for_the_user` also has the user's
    /// own keys and answers rights questions. Logged like `send`, refusals too.
    fn send_named_keys(
        &mut self,
        pane: PaneId,
        keys: &[String],
        from: Option<String>,
        for_the_user: bool,
    ) -> Reply {
        let from = from.unwrap_or_else(|| UNKNOWN_SENDER.to_owned());
        let p = self.panes.get(&pane).ok_or(format!("no pane {pane}"))?;
        if keys.is_empty() {
            return Err("no key given".into());
        }
        let shown = named(keys);
        let known = |k: &String| crate::keys::named_for(k, false, for_the_user).is_some();
        let refused = match keys.iter().find(|k| !known(k)) {
            Some(unknown) => {
                let mut names = crate::keys::NAMED.to_vec();
                if for_the_user {
                    names.extend(crate::keys::FOR_THE_USER);
                }
                Some(format!(
                    "{unknown:?} is no key imkr types: {}",
                    names.join(", ")
                ))
            }
            None if for_the_user => None,
            None => crate::agent::asks_for_rights(&p.screen()).map(|rights| {
                format!(
                    "pane {pane} asks for rights ({rights}): that is the user's to answer, \
                     no key was typed. `imkr read --pane {pane}` shows it"
                )
            }),
        };
        if let Some(why) = refused {
            self.note_what(
                pane,
                &from,
                false,
                &shown,
                protocol::MailWhat::Refused,
                Some(&why),
            );
            return Err(why);
        }
        let p = self.panes.get_mut(&pane).ok_or(format!("no pane {pane}"))?;
        p.note_input();
        for key in keys {
            let app_cursor = p.screen().screen().application_cursor();
            let bytes = crate::keys::named_for(key, app_cursor, for_the_user).unwrap_or_default();
            // Each its own write, apart, so a program reads each as a key.
            p.write_apart(&bytes).map_err(|e| e.to_string())?;
        }
        self.note_what(pane, &from, false, &shown, protocol::MailWhat::Send, None);
        Ok(serde_json::json!({ "pane": pane, "keys": keys }))
    }
}

/// The named `keys` as the log tells them.
fn named(keys: &[String]) -> String {
    let keys: Vec<_> = keys.iter().map(|k| format!("[{k}]")).collect();
    keys.join(" ")
}

#[cfg(test)]
mod tests {
    use super::foreign;
    use crate::agent::AgentState;
    use crate::protocol::{NoteEdit, Request};

    /// An app with one pane, 7, running a stand-in agent.
    fn app_with_pane(name: &str) -> super::App {
        let (mut app, _rx) = super::App::for_test();
        let log = crate::testdir::root()
            .join(format!("imkr-notepad-{}-{name}", std::process::id()))
            .join("got");
        let _ = std::fs::remove_dir_all(log.parent().unwrap());
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        app.panes
            .insert(7, crate::app::tests::stand_in("❯\u{a0}", &log));
        app
    }

    /// Only two agent names that differ make a hook a stranger's (#1972):
    /// a hook that does not say (pi, an older imkr) and a pane whose agent
    /// imkr does not recognise keep being taken.
    #[test]
    fn only_another_named_agent_is_a_strangers_hook() {
        assert!(foreign(Some("codex"), Some("claude")));
        assert!(foreign(Some("claude"), Some("codex")));
        assert!(!foreign(Some("codex"), Some("codex")));
        assert!(!foreign(Some("claude"), Some("claude")));
        assert!(!foreign(None, Some("claude")));
        assert!(!foreign(Some("codex"), None));
        assert!(!foreign(None, None));
    }

    /// An agent leaves right after its `SessionEnd` hook, often before the
    /// server looks at its agents again: its end is told all the same.
    #[test]
    fn an_agent_gone_right_after_its_session_end_is_told_as_ended() {
        let mut app = app_with_pane("ended");
        let status = |state, event: &str| Request::Status {
            pane: 7,
            state,
            session: Some("s".into()),
            transcript: None,
            reason: None,
            event: Some(event.into()),
            prompt: None,
            agent: None,
            asks: None,
            turn: None,
        };
        app.request(status(Some(AgentState::Idle), "SessionStart"))
            .unwrap();
        let agent = crate::wabe::Now {
            tool: "claude".into(),
            pid: 1,
            session: Some("s".into()),
            reports: 1,
        };
        let now = std::time::Instant::now();
        app.wabe_seen
            .update(&std::collections::HashMap::from([(7, Some(agent))]), now);
        app.request(status(None, "SessionEnd")).unwrap();
        // The next look: the agent and its pane are gone.
        assert_eq!(
            app.wabe_seen.update(&std::collections::HashMap::new(), now),
            [(
                7,
                crate::wabe::Change::End {
                    tool: "claude".into(),
                    session: "s".into(),
                }
            )]
        );
    }

    fn texts(reply: &serde_json::Value) -> Vec<(String, bool)> {
        reply["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (n["text"].as_str().unwrap().to_owned(), n["sent"] == true))
            .collect()
    }

    /// The phone's notepad: an edit names its note by place and text, so
    /// one meant for a note that moved does nothing to another; handing a
    /// note over goes through the mailbox, which types it in only once the
    /// agent is idle and never into a question.
    #[test]
    fn the_notepad_names_a_note_by_place_and_text() {
        let mut app = app_with_pane("edits");
        let mut edit = |edit| {
            app.request(Request::Notepad {
                pane: Some(7),
                edit,
            })
        };
        let add = |text: &str| Some(NoteEdit::Add { text: text.into() });
        edit(add("ask about the login tests")).unwrap();
        let reply = edit(add("  run the slow suite  ")).unwrap();
        assert_eq!(
            texts(&reply),
            [
                ("ask about the login tests".to_owned(), false),
                ("run the slow suite".to_owned(), false)
            ]
        );
        assert!(edit(add("   ")).is_err(), "an empty note");
        assert!(edit(add("\u{1b}\u{7}")).is_err(), "nothing to read in it");
        // The note at 0 is another one than the phone saw there.
        let stale = edit(Some(NoteEdit::Remove {
            index: 0,
            text: "run the slow suite".into(),
        }));
        assert!(stale.unwrap_err().contains("no longer there"));
        let stale = edit(Some(NoteEdit::Send {
            index: 5,
            text: "run the slow suite".into(),
        }));
        assert!(stale.is_err());
        let reply = edit(Some(NoteEdit::Send {
            index: 1,
            text: "run the slow suite".into(),
        }))
        .unwrap();
        assert_eq!(texts(&reply)[1], ("run the slow suite".to_owned(), true));
        let reply = edit(Some(NoteEdit::Remove {
            index: 0,
            text: "ask about the login tests".into(),
        }))
        .unwrap();
        assert_eq!(texts(&reply), [("run the slow suite".to_owned(), true)]);
        // Handed over through the mailbox, not typed in on the spot.
        let mail: Vec<_> = app
            .mailbox
            .iter()
            .map(|m| (m.pane, m.text.as_str()))
            .collect();
        assert_eq!(mail, [(7, "run the slow suite")]);
        assert!(
            app.request(Request::Notepad {
                pane: Some(8),
                edit: None
            })
            .is_err()
        );
    }

    /// Set from a phone it names the phone; set here, this machine. It
    /// stays in the saved layout until taken off.
    #[test]
    fn later_marks_the_session_until_taken_off() {
        let (mut app, _rx) = super::App::for_test();
        let reply = app
            .request(Request::Later {
                set: true,
                by: Some("pixel".into()),
            })
            .unwrap();
        assert_eq!(reply["later"]["by"], "pixel");
        assert!(reply["later"]["at"].as_u64().unwrap() > 1_700_000_000);
        assert_eq!(app.saved().later.unwrap().by, "pixel");
        let reply = app
            .request(Request::Later {
                set: true,
                by: None,
            })
            .unwrap();
        assert_eq!(reply["later"]["by"], crate::protocol::machine_name());
        let reply = app
            .request(Request::Later {
                set: false,
                by: None,
            })
            .unwrap();
        assert!(reply["later"].is_null());
        assert_eq!(app.saved().later, None);
    }

    /// A bee started from here (`imkr spawn`) makes this a keeper's
    /// session; taken off by hand, a later bee does not put the mark back,
    /// across a restart too; marked by hand again, bees keep it.
    #[test]
    fn a_spawn_marks_the_session_unless_unmarked_by_hand() {
        let keeper = |mark, spawned| Request::Keeper { mark, spawned };
        let (mut app, _rx) = super::App::for_test();
        assert!(!app.keeper);
        let reply = app.request(keeper(true, true)).unwrap();
        assert_eq!(reply["keeper"], true);
        assert!(app.saved().keeper);
        // Already a keeper: another bee leaves it so.
        app.request(keeper(true, true)).unwrap();
        assert!(app.keeper && !app.unmarked);
        // Taken off by hand: the next bee does not put it back.
        app.request(keeper(false, false)).unwrap();
        let reply = app.request(keeper(true, true)).unwrap();
        assert_eq!(reply["keeper"], false);
        let saved = app.saved();
        assert!(!saved.keeper && saved.unmarked);
        // Restarted from that layout, read back as restore takes it:
        // still taken off.
        let back: crate::persist::Saved =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let (mut again, _rx) = super::App::for_test();
        again.keeper = back.keeper;
        again.unmarked = back.unmarked;
        again.request(keeper(true, true)).unwrap();
        assert!(!again.keeper);
        // Marked by hand again: a keeper, and bees keep it so.
        again.request(keeper(true, false)).unwrap();
        again.request(keeper(true, true)).unwrap();
        assert!(again.keeper && !again.unmarked);
        // `mark` is not read with `spawned`.
        let (mut fresh, _rx) = super::App::for_test();
        fresh.request(keeper(false, true)).unwrap();
        assert!(fresh.keeper);
    }

    /// A bee (started for another, `by`) that starts bees stays a bee: it
    /// sits under its keeper, its bees nested below. Marked by hand, it is
    /// a keeper.
    #[test]
    fn a_bee_that_spawns_stays_a_bee() {
        let keeper = |mark, spawned| Request::Keeper { mark, spawned };
        let (mut app, _rx) = super::App::for_test();
        app.by = Some("laptop:boss/0".into());
        let reply = app.request(keeper(true, true)).unwrap();
        assert_eq!(reply["keeper"], false);
        assert!(!app.saved().keeper);
        app.request(keeper(true, false)).unwrap();
        assert!(app.keeper);
        app.request(keeper(true, true)).unwrap();
        assert!(app.keeper);
    }

    use super::super::imkrs_line;
    use super::{REPORT_IN_FULL, clear_hold, clearing_keys, handed_done, report_line, send_hold};

    /// Who the line belongs to, as `--clear` decides it.
    #[test]
    fn a_line_is_imkrs_only_while_nobody_typed_after_it() {
        use std::time::{Duration, Instant};
        let then = Instant::now();
        let later = then + Duration::from_millis(1);
        assert!(imkrs_line(Some(later), None));
        assert!(imkrs_line(Some(later), Some(then)));
        // A key by hand after imkr typed — Enter included.
        assert!(!imkrs_line(Some(then), Some(later)));
        // imkr never filled it, or not while it was its own.
        assert!(!imkrs_line(None, None));
        assert!(!imkrs_line(None, Some(then)));
        assert_eq!(clear_hold("x", Some(later), Some(then), false), None);
        assert_eq!(clear_hold("x", Some(later), Some(then), true), None);
        let foreign = clear_hold("/exit", None, None, false).unwrap();
        assert!(foreign.contains("«/exit»") && foreign.contains("did not type"));
        let by_hand = clear_hold("/exit", Some(then), Some(later), false).unwrap();
        assert!(by_hand.contains("by hand"));
        // After `imkr update` the refusal names the update as its reason
        // (the keeper's condition): otherwise the first `--clear` after
        // every update looks like a bug.
        let updated = clear_hold("/exit", None, None, true).unwrap();
        assert!(updated.contains("imkr update") && updated.contains("Not an error"));
    }

    /// Why `send` must not type, from what imkr sees.
    #[test]
    fn send_holds_only_for_something_unsent() {
        let hold = |standing, drafting| send_hold(standing, drafting, false);
        assert_eq!(hold(Some(""), false), None);
        assert_eq!(hold(Some("  "), false), None);
        // The screen decides where imkr sees the line, also over a key the
        // user pressed long ago.
        assert_eq!(hold(Some(""), true), None);
        assert!(hold(Some("/exit"), false).unwrap().contains("«/exit»"));
        // Keys a moment ago: an empty line on the screen proves nothing
        // yet, the program may not have drawn them (measured with a paste).
        assert!(send_hold(Some(""), false, true).is_some());
        assert!(send_hold(None, false, true).is_some());
        assert!(send_hold(Some("x"), false, true).unwrap().contains("«x»"));
        // A long one is quoted short, on one line.
        let long = format!("git push --force\n{}", "x".repeat(200));
        let why = hold(Some(&long), false).unwrap();
        assert!(why.contains("«git push --force xxx") && why.contains("…»"));
        assert!(!why.contains('\n'));
        // Where it sees no line, a line begun by hand still holds.
        assert!(hold(None, true).is_some());
        // And so does a line nobody touched. Returning `None` here, so that
        // `send` stays useful for programs imkr does not know, would weigh
        // convenience against harm that has no bound — in a shell the Enter
        // runs whatever stands there. Unknown is a reason not to
        // type; `--append` types anyway.
        assert!(hold(None, false).unwrap().contains("cannot see"));
    }

    /// "Who typed that into this window?" is one call: every
    /// `send` leaves its sender in the log `imkr mail` reads — typed,
    /// refused or cleared.
    #[test]
    fn every_send_leaves_its_sender_in_the_log() {
        use super::{SendDone, send_note};
        let keeper = "claude@workstation:calendar-pkg/0";
        let typed = send_note(&SendDone::Typed, keeper, "Variante A", true).unwrap();
        assert_eq!(typed.what, crate::protocol::MailWhat::Send);
        assert_eq!(typed.peer, keeper);
        assert_eq!(typed.text, "Variante A ⏎");
        let mut shown = serde_json::to_value(&typed).unwrap();
        shown["pane"] = 3.into();
        let line = crate::cli::mail_line(&shown);
        assert!(
            line.contains(&format!("{keeper} typed into pane 3")),
            "{line}"
        );
        assert!(line.contains("Variante A"), "{line}");

        let refused =
            send_note(&SendDone::Refused("it holds «x»".into()), keeper, "y", true).unwrap();
        assert_eq!(refused.what, crate::protocol::MailWhat::Refused);
        assert_eq!(refused.peer, keeper);
        let line = crate::cli::mail_line(&serde_json::to_value(&refused).unwrap());
        assert!(line.contains(keeper) && line.contains("refused"), "{line}");

        let cleared =
            send_note(&SendDone::Cleared(Some("/exit".into())), keeper, "", true).unwrap();
        assert_eq!(cleared.why.as_deref(), Some("/exit"));
        let line = crate::cli::mail_line(&serde_json::to_value(&cleared).unwrap());
        assert!(line.contains(keeper) && line.contains("/exit"), "{line}");
        // Emptying an empty line is nothing to note.
        assert_eq!(
            send_note(&SendDone::Cleared(Some(String::new())), keeper, "", true),
            None
        );
    }

    /// One round of deleting keys per row of the line, and one more.
    #[test]
    fn clearing_keys_reach_every_row() {
        assert_eq!(clearing_keys("a"), "\x0b\x15\x7f".repeat(2));
        assert_eq!(clearing_keys("a\nb\nc"), "\x0b\x15\x7f".repeat(4));
    }

    /// Mail its hook fetched is kept until the agent shows it survived the
    /// hand-over, and ANY state it reports shows that.
    ///
    /// `Working` alone was the obvious candidate and does not work: after a
    /// `Stop` with `decision: block` the agent carries on in the same run
    /// without a new user prompt, so it reports working only if it uses a
    /// tool. One that answers a message in text alone never does — and the
    /// copy would then sit there until the next SIGTERM and be delivered a
    /// second time. A proof that does not always arrive turns the rare
    /// duplicate into the normal case.
    #[test]
    fn any_state_an_agent_reports_shows_it_survived_the_hand_over() {
        let done = handed_done;
        for state in [
            AgentState::Idle,
            AgentState::Done,
            AgentState::Working,
            AgentState::Blocked,
            AgentState::Failed,
        ] {
            assert!(done(Some(state)), "{state:?}");
        }
        // `SessionEnd` reports no state at all, and that is the one case
        // that is not proof but the opposite: the agent is gone, and what
        // it never acted on has to go back.
        assert!(!done(None));
    }

    /// A bee's long report reaches its keeper as its beginning and the file
    /// with the whole of it, never cut off without saying where the rest is.
    #[test]
    fn a_long_report_becomes_its_beginning_and_its_file() {
        let text = format!("Suite grün. {}Ende des Berichts", "Befund ".repeat(80));
        let line = report_line(&text, std::path::Path::new("/k/berichte/1-b.md"));
        assert!(line.starts_with("Suite grün."));
        assert!(line.contains("/k/berichte/1-b.md"));
        assert!(line.contains(&format!("{} characters", text.chars().count())));
        assert!(!line.contains("Ende des Berichts"));
        assert!(line.chars().count() < REPORT_IN_FULL);
    }

    /// A command line typed into a shell that starts an agent: the shell
    /// takes its Enter, the agent never sees the line. It is not watched as
    /// a message that agent has to take, even when the agent is up before
    /// the Enter is in — under load it was, and its command line on the
    /// screen then stood for an untaken message: `imkr account switch`
    /// refused ("a message is typed … not taken yet") and mail waited.
    /// The stand-in shell starts the agent on the first key it gets, so the
    /// agent is there within the 20 ms before the Enter.
    /// The stand-in agent is a script named `claude` that runs `cat`, run
    /// as `/bin/sh …/claude` like an agent started from a script; read by
    /// sh, not executed, so no fork in another test can make it busy. Not
    /// a link to `/bin/cat`: on Ubuntu 26.04 that is uutils' multi-call
    /// binary, which refuses to run under a name that is not its own.
    #[test]
    fn a_command_line_that_starts_an_agent_is_no_message_for_it() {
        let dir = crate::testdir::root().join(format!("imkr-starts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let agent = dir.join("claude");
        std::fs::write(&agent, "cat\n").unwrap();
        let log = dir.join("got");
        let rule = "─".repeat(40);
        let script = format!(
            "stty raw -echo; printf '%s\\r\\n❯ \\r\\n%s\\r\\n' '{rule}' '{rule}'; : > '{}'; \
             head -c 1 > /dev/null; exec /bin/sh '{}'",
            log.display(),
            agent.display()
        );
        let (mut app, _rx) = super::App::for_test();
        app.panes
            .insert(7, crate::app::tests::running(script, &log));
        assert_eq!(app.agent_now(7), None, "a shell, no agent yet");
        app.request(Request::Send {
            pane: 7,
            text: "claude".into(),
            enter: true,
            guard: false,
            clear: false,
            no_rights: false,
            no_dialog: false,
            from: None,
        })
        .unwrap();
        let start = std::time::Instant::now();
        while app.panes[&7].program().as_deref() != Some("claude") {
            assert!(start.elapsed().as_secs() < 10, "the agent never started");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            app.entered.iter().all(|e| e.pane != 7),
            "the shell's command line is watched as a message for the agent"
        );
        // What is typed into the agent once it runs is watched.
        app.request(Request::Send {
            pane: 7,
            text: "hallo".into(),
            enter: true,
            guard: false,
            clear: false,
            no_rights: false,
            no_dialog: false,
            from: None,
        })
        .unwrap();
        let watched: Vec<_> = app.entered.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(watched, ["hallo"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
