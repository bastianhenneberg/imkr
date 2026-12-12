use std::thread;
use std::time::{Duration, Instant};

use crate::agent;
use crate::config::Notifications;
use crate::layout::PaneId;
use crate::protocol;

use super::{Action, App, INBOX_LINES, Mode, tilde, unix_now};

/// How soon a pane pushes the same kind again.
pub(super) const PUSH_AGAIN: Duration = Duration::from_secs(120);

impl App {
    /// Takes a checkpoint of the repository the agent in pane `id` works
    /// in, in the background; outside a repository nothing happens.
    pub(super) fn checkpoint(&self, id: PaneId) {
        let Some(cwd) = self.panes.get(&id).and_then(crate::pane::Pane::cwd) else {
            return;
        };
        let name = format!("{}-{id}", protocol::session_name());
        let who = format!(
            "{} › {}",
            self.window_name_of(id).unwrap_or_default(),
            self.pane_who(id).unwrap_or_default()
        );
        let time = protocol::chrono_like(unix_now()).unwrap_or_default();
        let message = format!("imkr: {who}, turn done at {time}");
        thread::spawn(move || {
            if let Err(e) = crate::checkpoint::take(&cwd, &name, &message)
                && !e.to_string().contains("not a git repository")
            {
                eprintln!("checkpoint of pane {id}: {e:#}");
            }
        });
    }

    /// Tells the user outside imkr that the agent in pane `id` `what`,
    /// e.g. "needs you", the way the settings say, and pushes it to the
    /// phone when `[push]` wants `kind` (`blocked`, `failed`, `account`,
    /// `done`).
    pub(super) fn notify(&mut self, id: PaneId, kind: &str, what: &str) {
        self.notify_with_desktop(id, kind, what, true);
    }

    pub(super) fn notify_with_desktop(
        &mut self,
        id: PaneId,
        kind: &str,
        what: &str,
        emit_system: bool,
    ) {
        let Some(who) = self.pane_who(id) else {
            return;
        };
        self.push(id, kind, &who, what);
        let cwd = self.panes.get(&id).and_then(crate::pane::Pane::cwd);
        let place = match (self.workspace_of(id), cwd) {
            (Some(n), Some(cwd)) => format!("window {n} · {}", tilde(&cwd)),
            (Some(n), None) => format!("window {n}"),
            _ => String::new(),
        };
        if self.config.notifications == Notifications::System {
            if emit_system {
                self.notify_desktop(id, kind, what);
            }
        } else {
            self.send_notification(&format!("{who} {what}"), &place);
        }
    }

    pub(super) fn notify_desktop(&mut self, id: PaneId, kind: &str, what: &str) {
        self.notify_desktop_identified(id, kind, what, what);
    }

    pub(super) fn notify_desktop_identified(
        &mut self,
        id: PaneId,
        kind: &str,
        what: &str,
        identity: &str,
    ) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (title, body) = crate::desktop::event(
            kind,
            what,
            pane.program().as_deref(),
            pane.name.as_deref(),
            self.window_name_of(id).as_deref(),
            &protocol::session_name(),
            id,
        );
        self.desktop.submit(
            crate::desktop::Alert {
                source: crate::desktop::Source {
                    host: String::new(),
                    session: protocol::session_name(),
                    pane: id,
                },
                kind: kind.into(),
                detail: identity.into(),
                title,
                body,
            },
            Instant::now(),
        );
    }

    /// An agent asks to see or drive this machine's screen, with
    /// `computer_use = "ask"`. The question goes in front of
    /// whoever is attached, and a notification goes out as well: the
    /// agent waits ninety seconds, and the user may be looking elsewhere.
    ///
    /// The answer does not travel back over this connection — the asking
    /// command is another process, and it reads `screen::Grant`.
    pub(super) fn screen_ask(&mut self, who: &str, what: &str) -> serde_json::Value {
        let doing = if what == "drive" {
            "see and drive"
        } else {
            "see"
        };
        self.screen_ask = Some((who.to_owned(), what.to_owned()));
        self.mode = Mode::Confirm(Action::AllowScreen);
        self.flash = Some(format!("{who} wants to {doing} this screen — y allows it"));
        self.send_notification(
            &format!("{who} wants to {doing} this screen"),
            &format!(
                "imkr on {} · y allows it for {} minutes",
                protocol::machine_name(),
                crate::screen::GRANT_FOR.as_secs() / 60
            ),
        );
        serde_json::json!({ "asked": self.attached, "session": protocol::session_name() })
    }

    /// `y` on that question: half an hour for whoever asked.
    pub(super) fn allow_screen(&mut self) {
        let who = self.screen_ask.take().map_or_default(|(who, _)| who);
        self.flash = Some(match crate::screen::allow(&who) {
            Ok(grant) => {
                self.screen_use = grant;
                format!(
                    "{who} may use this screen for {} minutes",
                    crate::screen::GRANT_FOR.as_secs() / 60
                )
            }
            Err(e) => format!("not allowed: {e:#}"),
        });
    }

    /// `Ctrl+B s e`: off → ask → on and back to off, saved right away.
    /// The same step the settings menu takes, so there is one
    /// order of the three values (`ComputerUse::ALL`).
    ///
    /// **It writes the config file, and the file is the whole config.**
    /// `computer_use` is one of `settings::LOCAL_KEYS` and never travels
    /// to another machine, but saving here is no different from the
    /// settings menu or `Ctrl+B b`: what imkr parsed, it writes back.
    /// Keys it does not know and comments are not kept — that is older
    /// than this key and the same for every switch in imkr.
    pub(super) fn step_computer_use(&mut self) {
        self.config.computer_use = crate::config::step_in(
            &crate::screen::ComputerUse::ALL,
            &self.config.computer_use,
            true,
        );
        let word = self.config.computer_use.word();
        let note = match self.config.computer_use {
            crate::screen::ComputerUse::Off => "nobody sees or drives this screen",
            crate::screen::ComputerUse::Ask => "imkr asks here first, E allows it now",
            crate::screen::ComputerUse::On => "agents may see and drive this screen",
        };
        self.flash = Some(match self.config.save() {
            Ok(_) => format!("agents may use this screen: {word} — {note}"),
            Err(e) => format!("agents may use this screen: {word} (not saved: {e:#})"),
        });
    }

    /// `Ctrl+B s E`: the permission `imkr screen allow` gives, from here —
    /// and the way back when one holds. The answer belongs to whoever
    /// sits at this machine, and that is who pressed the key.
    ///
    /// With the setting off it gives nothing: `cli::permit` turns agents
    /// away before it ever looks at the permission, so a half-hour grant
    /// would say yes on the bar and no to every agent.
    pub(super) fn allow_screen_now(&mut self) {
        if self.config.computer_use == crate::screen::ComputerUse::Off {
            self.flash =
                Some("agents may not use this screen at all — e steps that to ask".to_owned());
            return;
        }
        let holds = crate::screen::grant().allowed();
        self.flash = Some(if holds {
            match crate::screen::refuse("the user here") {
                Ok(()) => "the screen stays yours".to_owned(),
                Err(e) => format!("not taken back: {e:#}"),
            }
        } else {
            match crate::screen::allow("the user here") {
                Ok(grant) => format!(
                    "agents may use this screen for {} minutes",
                    grant.left().unwrap_or_default().as_secs() / 60
                ),
                Err(e) => format!("not allowed: {e:#}"),
            }
        });
        self.screen_use = crate::screen::grant();
        self.screen_ask = None;
    }

    /// Any other key: a no, said right away so nobody waits for it.
    pub(super) fn refuse_screen(&mut self) {
        let who = self.screen_ask.take().map_or_default(|(who, _)| who);
        let _ = crate::screen::refuse(&who);
        self.screen_use = crate::screen::grant();
        self.flash = Some("the screen stays yours".to_owned());
    }

    /// Pushes what happened in pane `id` to the phone, see `push`, and
    /// puts it in AI Brain's shared inbox, see `brain`.
    ///
    /// **Two ways out of one gate.** They hold each other's event back
    /// against flicker (`PUSH_AGAIN`), because it is one event. What they
    /// do not share is `quiet`: while the user types here, the phone stays
    /// silent — they are looking at it. The inbox is a list and not an
    /// interruption, and leaving out what happened while somebody worked
    /// would leave out exactly the lines they go through afterwards.
    pub(super) fn push(&mut self, id: PaneId, kind: &str, who: &str, what: &str) {
        let to_brain = self.config.brain_inbox && crate::brain::connected();
        // The phones paired with `imkr remote` that asked for this kind.
        let devices = crate::remote::push_targets(kind);
        // A paired phone may listen live (`live`), with or without an
        // endpoint, here or through a machine it is paired with.
        let live = crate::live::wanted();
        let wants_phone = self.config.push.wants(kind) || !devices.is_empty() || live;
        if !wants_phone && !to_brain {
            return;
        }
        let key = (id, kind.to_owned());
        if self
            .pushed
            .get(&key)
            .is_some_and(|at| at.elapsed() < PUSH_AGAIN)
        {
            return;
        }
        let typing = crate::push::quiet_now(
            !self.clients.is_empty(),
            self.user_at,
            self.config.push.quiet,
        );
        let to_phone = wants_phone && !typing;
        if !to_phone && !to_brain {
            return;
        }
        self.pushed.retain(|_, at| at.elapsed() < PUSH_AGAIN);
        self.pushed.insert(key, Instant::now());
        let push = &self.config.push;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let screen = if matches!(kind, "blocked" | "failed") {
            agent::tail(pane.screen().screen(), INBOX_LINES)
        } else {
            String::new()
        };
        let link = push
            .link
            .clone()
            .unwrap_or_else(|| match &self.config.remote_listen {
                Some(listen) if self.config.remote => format!("http://{listen}"),
                _ => String::new(),
            });
        let event = crate::push::Event {
            kind: kind.to_owned(),
            machine: protocol::machine_name(),
            session: protocol::session_name(),
            pane: id as u64,
            window: self.workspace_of(id).unwrap_or(0),
            agent: who.to_owned(),
            text: what.to_owned(),
            task: pane.title(),
            screen,
            link,
            id: None,
            question: None,
        };
        if to_brain {
            // The same event, told differently: the phone gets machine and
            // session in the title because a notification is one line, the
            // inbox keeps them as fields and shows them under the line.
            crate::brain::report(crate::brain::Note {
                kind: event.kind.clone(),
                machine: event.machine.clone(),
                session: event.session.clone(),
                pane: id,
                window: event.window,
                agent: event.agent.clone(),
                title: format!("{who} {what}"),
                text: event.message(),
                link: event.link.clone(),
            });
        }
        if to_phone {
            crate::push::send(push, event, devices, live);
        }
    }

    /// The name pane `id` goes by in notifications: its name, else its
    /// program.
    pub(super) fn pane_who(&self, id: PaneId) -> Option<String> {
        let pane = self.panes.get(&id)?;
        Some(
            pane.name
                .clone()
                .or_else(|| pane.program())
                .unwrap_or_else(|| "agent".into()),
        )
    }

    /// Sends a notification with `title` and `body` the way the settings
    /// say: through `notify-send`, as OSC 9 to the terminal, or not at all.
    pub(super) fn send_notification(&mut self, title: &str, body: &str) {
        match self.config.notifications {
            Notifications::Off => {}
            Notifications::Terminal => {
                let text = match body {
                    "" => format!("imkr: {title}"),
                    body => format!("imkr: {title} · {body}"),
                };
                let text: String = text.chars().filter(|c| !c.is_control()).collect();
                self.broadcast(format!("\x1b]9;{text}\x07").as_bytes());
            }
            Notifications::System => {
                let spawned = std::process::Command::new("notify-send")
                    .args(["--app-name=imkr", title, body])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                // Reaped on a thread of its own, so the loop never waits.
                if let Ok(mut child) = spawned {
                    thread::spawn(move || child.wait());
                }
            }
        }
    }
}
