//! Notifications: what a machine sends a paired device when an agent
//! waits for the user, fails, runs out of its account or is done
//! (`src/push.rs` `Event::for_device`), pushed (`UnifiedPush`) or on the
//! live connection (`live`).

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
    /// A keeper asks the user a question on its board (`Notice::question`).
    Question,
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
            Self::Question => "question",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [
            Self::Waiting,
            Self::Failed,
            Self::Account,
            Self::Done,
            Self::Test,
            Self::Question,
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
    /// with `session` and `pane` where a tap goes. The paired machine
    /// names it when it passes on another machine's event.
    pub host: Option<String>,
    pub session: String,
    pub pane: u64,
    pub window: u8,
    /// The agent, e.g. `claude`.
    pub agent: String,
    /// What happened, as the machine says it, e.g. `needs you`.
    pub text: String,
    /// The event's number on the machine: the same pushed and live, so a
    /// phone that gets both shows it once. None from an older imkr.
    pub id: Option<u64>,
    /// With `NoticeKind::Question`: the question's number on the session's
    /// board (F*n*). Its text is not in the notice; `ImkrClient::questions`
    /// reads it.
    pub question: Option<u32>,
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
    if message.len() > MAX_MESSAGE {
        return Err(NoticeError::NotANotice);
    }
    let text = String::from_utf8(message).map_err(|_| NoticeError::NotANotice)?;
    notice_from(&text)
}

/// Reads a message the machine sent, pushed or live.
pub(crate) fn notice_from(text: &str) -> Result<Notice, NoticeError> {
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
        #[serde(default)]
        id: Option<u64>,
        #[serde(default)]
        question: Option<u32>,
        #[serde(default)]
        host: Option<String>,
    }
    let wire: Wire = serde_json::from_str(text).map_err(|_| NoticeError::NotANotice)?;
    if wire.v > VERSION {
        return Err(NoticeError::Newer);
    }
    let kind = NoticeKind::from_name(&wire.kind).ok_or(NoticeError::NotANotice)?;
    Ok(Notice {
        kind,
        machine: wire.machine,
        host: wire.host.filter(|host| !host.is_empty()),
        session: wire.session,
        pane: wire.pane,
        window: wire.window,
        agent: wire.agent,
        text: wire.text,
        id: wire.id,
        question: wire.question,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
                id: Some(1_765_432_100_000),
                question: None,
            })
        );
        // From an imkr before the id.
        let older = PUSHED.replace(",\n  \"id\": 1765432100000", "");
        assert_eq!(parse_notice(older.into_bytes()).unwrap().id, None);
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
    fn another_machines_event_opens_its_pane_there() {
        // `src/live.rs` checks what it passes on against the same file.
        let notice = parse_notice(include_bytes!("notice_relayed.json").to_vec()).unwrap();
        assert_eq!(notice.host.as_deref(), Some("desktop"));
        assert_eq!(notice.machine, "desktop");
        assert_eq!((notice.session.as_str(), notice.pane), ("php", 7));
        // The paired machine's own events open there.
        assert_eq!(parse_notice(PUSHED.as_bytes().to_vec()).unwrap().host, None);
        let empty =
            include_str!("notice_relayed.json").replace(r#""host": "desktop""#, r#""host": """#);
        assert_eq!(parse_notice(empty.into_bytes()).unwrap().host, None);
    }

    #[test]
    fn reads_a_keepers_question_by_its_number() {
        // `src/push.rs` checks its event against the same file.
        let notice = parse_notice(include_bytes!("notice_question.json").to_vec()).unwrap();
        assert_eq!(notice.kind, NoticeKind::Question);
        assert_eq!(notice.session, "keeper");
        assert_eq!(notice.question, Some(7));
        assert_eq!(notice.text, "asks F7");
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
}
