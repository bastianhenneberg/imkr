//! Notifications: what a machine pushes to a paired device when an agent
//! waits for the user, fails, runs out of its account or is done
//! (`src/push.rs` `Event::for_device`), and the same events found by
//! comparing two looks at the machine, for an app that is open but has no
//! push distributor.

use crate::sessions::{AgentState, Machine};

/// What happened to an agent, as the apps group their notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum NoticeKind {
    /// It waits for an answer from the user.
    Waiting,
    Failed,
    /// Its account ran out.
    Account,
    /// It finished.
    Done,
    /// `imkr push test` on the machine.
    Test,
}

impl NoticeKind {
    /// The name `imkr` gives it (`[push] on`, `POST /api/push`).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Waiting => "blocked",
            Self::Failed => "failed",
            Self::Account => "account",
            Self::Done => "done",
            Self::Test => "test",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [
            Self::Waiting,
            Self::Failed,
            Self::Account,
            Self::Done,
            Self::Test,
        ]
        .into_iter()
        .find(|kind| kind.name() == name)
    }
}

/// Where this phone takes its notifications: the `UnifiedPush` endpoint
/// and the Web Push keys the connector made for it (base64url), so that
/// only this phone can read what the machine sends (RFC 8291). The
/// endpoint and `auth` are secrets: never logged.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PushTarget {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

impl std::fmt::Debug for PushTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PushTarget(<redacted>)")
    }
}

/// One notification: who, where, and the pane a tap opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Notice {
    pub kind: NoticeKind,
    pub machine: String,
    /// The machine as `Machine::host` names it, `None` for the one paired:
    /// with `session` and `pane` where a tap goes.
    pub host: Option<String>,
    pub session: String,
    pub pane: u64,
    pub window: u8,
    /// The agent, e.g. `claude`.
    pub agent: String,
    /// What happened, as the machine says it, e.g. `needs you`.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum NoticeError {
    /// Not what an imkr machine pushes: someone else knows the endpoint,
    /// or the message was damaged.
    #[error("This is not a notification from imkr.")]
    NotANotice,
    /// From an imkr newer than this app.
    #[error("This notification comes from a newer imkr: update the app.")]
    Newer,
}

/// The version of the pushed message this core reads (`push::DEVICE_V`).
const VERSION: u32 = 1;
/// The most a pushed message may be: `UnifiedPush` carries 4096 bytes.
const MAX_MESSAGE: usize = 4096;

/// Reads a message the machine pushed.
#[uniffi::export]
pub fn parse_notice(message: Vec<u8>) -> Result<Notice, NoticeError> {
    #[derive(serde::Deserialize)]
    struct Wire {
        v: u32,
        kind: String,
        machine: String,
        session: String,
        pane: u64,
        #[serde(default)]
        window: u8,
        #[serde(default)]
        agent: String,
        #[serde(default)]
        text: String,
    }
    if message.len() > MAX_MESSAGE {
        return Err(NoticeError::NotANotice);
    }
    let text = String::from_utf8(message).map_err(|_| NoticeError::NotANotice)?;
    let wire: Wire = serde_json::from_str(&text).map_err(|_| NoticeError::NotANotice)?;
    if wire.v > VERSION {
        return Err(NoticeError::Newer);
    }
    let kind = NoticeKind::from_name(&wire.kind).ok_or(NoticeError::NotANotice)?;
    Ok(Notice {
        kind,
        machine: wire.machine,
        host: None,
        session: wire.session,
        pane: wire.pane,
        window: wire.window,
        agent: wire.agent,
        text: wire.text,
    })
}

/// What changed between two looks at the machines (`State::machines`): an
/// agent that started waiting, failed or finished since `before`. A pane
/// new since then that already waits or failed tells it too.
#[uniffi::export]
pub fn notices_between(before: &[Machine], after: &[Machine]) -> Vec<Notice> {
    let was = |host: &Option<String>, session: &str, pane: u64| {
        before
            .iter()
            .filter(|m| &m.host == host)
            .flat_map(|m| &m.sessions)
            .filter(|s| s.name == session && s.host == *host)
            .flat_map(|s| &s.panes)
            .find(|p| p.id == pane)
            .map(|p| p.agent)
    };
    let mut notices = Vec::new();
    for machine in after {
        for session in machine.sessions.iter().filter(|s| s.host == machine.host) {
            for pane in &session.panes {
                let before = was(&machine.host, &session.name, pane.id).flatten();
                let kind = match (before, pane.agent) {
                    (b, Some(AgentState::Blocked)) if b != Some(AgentState::Blocked) => {
                        (NoticeKind::Waiting, "needs you")
                    }
                    (b, Some(AgentState::Failed)) if b != Some(AgentState::Failed) => {
                        (NoticeKind::Failed, "stopped")
                    }
                    (
                        Some(AgentState::Working | AgentState::Blocked),
                        Some(AgentState::Done | AgentState::Idle),
                    ) => (NoticeKind::Done, "is done"),
                    _ => continue,
                };
                notices.push(Notice {
                    kind: kind.0,
                    machine: machine.name.clone(),
                    host: machine.host.clone(),
                    session: session.name.clone(),
                    pane: pane.id,
                    window: pane.window,
                    agent: pane.program.clone(),
                    text: kind.1.to_owned(),
                });
            }
        }
    }
    notices
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{Pane, Session};

    /// What the machine sends: `src/push.rs` checks its `Event::for_device`
    /// against the same file.
    const PUSHED: &str = include_str!("notice_pushed.json");

    #[test]
    fn reads_what_the_machine_pushes() {
        assert_eq!(
            parse_notice(PUSHED.as_bytes().to_vec()),
            Ok(Notice {
                kind: NoticeKind::Waiting,
                machine: "workstation".into(),
                host: None,
                session: "php".into(),
                pane: 7,
                window: 2,
                agent: "claude".into(),
                text: "needs you".into(),
            })
        );
        for (name, kind) in [
            ("failed", NoticeKind::Failed),
            ("account", NoticeKind::Account),
            ("done", NoticeKind::Done),
            ("test", NoticeKind::Test),
        ] {
            let text = PUSHED.replace("blocked", name);
            assert_eq!(parse_notice(text.into_bytes()).unwrap().kind, kind);
        }
    }

    #[test]
    fn refuses_what_is_no_notice() {
        for text in [
            "",
            "hello",
            r#"{"v":1}"#,
            &PUSHED.replace("blocked", "rm -rf"),
            &PUSHED.replace(r#""pane": 7"#, r#""pane": -1"#),
        ] {
            assert_eq!(
                parse_notice(text.as_bytes().to_vec()),
                Err(NoticeError::NotANotice),
                "{text}"
            );
        }
        assert_eq!(
            parse_notice(PUSHED.replace(r#""v": 1"#, r#""v": 2"#).into_bytes()),
            Err(NoticeError::Newer)
        );
        let long = PUSHED.replace("needs you", &"x".repeat(MAX_MESSAGE));
        assert_eq!(
            parse_notice(long.into_bytes()),
            Err(NoticeError::NotANotice)
        );
    }

    fn machine(host: Option<&str>, agents: &[(u64, Option<AgentState>)]) -> Machine {
        let host = host.map(str::to_owned);
        Machine {
            host: host.clone(),
            name: host.clone().unwrap_or_else(|| "proofbox".into()),
            problem: None,
            sessions: vec![Session {
                host,
                name: "work".into(),
                dormant: None,
                keeper: false,
                questions: 0,
                depth: 0,
                elsewhere: None,
                by: None,
                dots: Vec::new(),
                panes: agents
                    .iter()
                    .map(|&(id, agent)| Pane {
                        id,
                        program: "claude".into(),
                        window: 1,
                        dir: "imkr".into(),
                        agent,
                        since: 0,
                        title: String::new(),
                        tail: String::new(),
                    })
                    .collect(),
            }],
            closed: Vec::new(),
        }
    }

    #[test]
    fn a_change_between_two_looks_is_a_notice() {
        use AgentState::{Blocked, Done, Failed, Idle, Working};
        let before = [
            machine(
                None,
                &[
                    (1, Some(Working)),
                    (2, Some(Working)),
                    (3, Some(Working)),
                    (4, Some(Blocked)),
                    (5, Some(Idle)),
                ],
            ),
            machine(Some("laptop"), &[(1, Some(Working))]),
        ];
        let after = [
            machine(
                None,
                &[
                    (1, Some(Blocked)),
                    (2, Some(Failed)),
                    (3, Some(Done)),
                    // Still waiting: told once, not on every look.
                    (4, Some(Blocked)),
                    (5, Some(Idle)),
                    // New since, and asking already.
                    (6, Some(Blocked)),
                    // New since and done: it never worked while looked at.
                    (7, Some(Done)),
                ],
            ),
            machine(Some("laptop"), &[(1, Some(Blocked))]),
        ];
        let notices = notices_between(&before, &after);
        let got: Vec<(Option<&str>, u64, NoticeKind, &str)> = notices
            .iter()
            .map(|n| (n.host.as_deref(), n.pane, n.kind, n.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (None, 1, NoticeKind::Waiting, "needs you"),
                (None, 2, NoticeKind::Failed, "stopped"),
                (None, 3, NoticeKind::Done, "is done"),
                (None, 6, NoticeKind::Waiting, "needs you"),
                (Some("laptop"), 1, NoticeKind::Waiting, "needs you"),
            ]
        );
        assert_eq!(notices_between(&after, &after), []);
    }
}
