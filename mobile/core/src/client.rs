//! Talking to `imkr remote` on a machine: pairing, its sessions, typing into a
//! pane. Every call blocks; the apps make them off their UI thread.
//!
//! A pairing with a certificate fingerprint speaks HTTPS to that certificate
//! and no other, wherever the machine is (the VPN, the home Wi-Fi). One
//! without, from an imkr before TLS, speaks plain HTTP, and only to this
//! device or inside a VPN; [`upgrade_to_tls`] moves it to TLS.
//!
//! The token goes only into the `Authorization` header: never into an
//! address, an error or a `Debug` print.

use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use crate::PairLink;
use crate::http::{self, Failure, Limits, Transport};
use crate::markdown::TextBlock;
use crate::notice::{NoticeKind, PushTarget};
use crate::screen::PaneScreen;
use crate::sessions::Machine;
use crate::talk::TalkWhole;

const LIMITS: Limits = Limits {
    connect: Duration::from_secs(5),
    call: Duration::from_secs(30),
    body: 4 * 1024 * 1024,
};

/// The longest recording dictated, in seconds: the machine takes no more.
const DICTATION_SECONDS: u32 = 120;
/// The sample rates a recording may come at: what speech-to-text services
/// take (16 kHz is Whisper's own) and what every Android device records.
const DICTATION_RATES: [u32; 3] = [16_000, 44_100, 48_000];
/// A recording on its way and the service turning it into text: two
/// minutes of speech over a slow uplink take their time, and the machine
/// gives its service 90 seconds.
const DICTATION_CALL: Duration = Duration::from_secs(150);
/// How long starting a session may take: the machine waits up to two
/// minutes for its agent to show it is ready (`imkr start`).
const START_CALL: Duration = Duration::from_secs(150);

/// The longest recording [`ImkrClient::dictate`] takes, in seconds: the
/// apps stop recording there.
#[uniffi::export]
pub fn dictation_limit_seconds() -> u32 {
    DICTATION_SECONDS
}

/// What went wrong, in words an app can show as they are.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ClientError {
    /// The machine does not know this device's token (any more).
    #[error("This device is not paired with the machine (any more): pair it again.")]
    NotPaired,
    /// The pairing code was wrong, or has expired.
    // Not `message`: Kotlin errors have one of their own.
    #[error("{detail}")]
    WrongCode { detail: String },
    /// The machine refused the device's name (422): it is the machine's
    /// own. The machine's words say what to do instead.
    #[error("{detail}")]
    NameRefused { detail: String },
    /// The address is neither this device nor inside a VPN, where plain
    /// HTTP would cross the network readable to anyone on the way.
    #[error(
        "{host} is outside this device and a VPN (Tailscale or NetBird, 100.64.0.0/10): \
         without one the app does not connect."
    )]
    NotInVpn { host: String },
    /// What answered did not show the certificate the device was paired
    /// with, or could not prove it holds its key. Nothing was sent.
    #[error(
        "{host} is not the machine this device was paired with: it did not show the certificate \
         from the pairing. If the machine got a new one (imkr remote rotate-cert), pair again; \
         if not, someone may be in between."
    )]
    WrongCertificate { host: String },
    /// Nothing answered at the address, or not in time.
    #[error("{host}:{port} cannot be reached: {reason}")]
    Unreachable {
        host: String,
        port: u16,
        reason: String,
    },
    /// The machine answered, but with an error, or with what is no answer.
    #[error("The machine said: {detail}")]
    Server { status: u16, detail: String },
    /// A recording to dictate that cannot be sent as it is: too long, empty,
    /// or not 16-bit mono at a rate the core knows. Nothing was sent.
    #[error("{detail}")]
    Recording { detail: String },
    /// The imkr on the machine does not know what was asked: it is older
    /// than this. Nothing changed.
    #[error("The imkr on the machine is too old for this: update it there.")]
    TooOld,
}

/// A note on a pane's notepad, as the machine keeps it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PaneNote {
    pub text: String,
    /// Handed to the pane's agent already; kept, struck through.
    pub sent: bool,
}

/// A change to a pane's notepad. A note to send or remove is named by its
/// place in the list the app shows and its text: when the notepad changed
/// in between, the machine refuses (`ClientError::Server`, 409) and touches
/// no other note.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum NotepadEdit {
    Add {
        text: String,
    },
    /// Hands the note to the pane's agent: typed in once it is idle, never
    /// into a question.
    Send {
        index: u32,
        text: String,
    },
    Remove {
        index: u32,
        text: String,
    },
}

impl NotepadEdit {
    fn wire(&self) -> serde_json::Value {
        match self {
            Self::Add { text } => serde_json::json!({ "op": "add", "text": text }),
            Self::Send { index, text } => {
                serde_json::json!({ "op": "send", "index": index, "text": text })
            }
            Self::Remove { index, text } => {
                serde_json::json!({ "op": "remove", "index": index, "text": text })
            }
        }
    }
}

/// What a new session runs at first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SessionStarts {
    /// The default agent, as `imkr spawn` starts one.
    Agent,
    Shell,
}

/// A new session, as the phone asks for it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NewSession {
    /// The machine, as `Machine::host`; `None` for the paired one.
    pub host: Option<String>,
    /// A full path, or one under `~`.
    pub dir: String,
    /// Without one, the folder's name, made free.
    pub name: Option<String>,
    pub starts: SessionStarts,
    /// Typed into the agent once it is ready; none for a shell.
    pub message: Option<String>,
}

/// A session started: where its first pane is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StartedSession {
    pub host: Option<String>,
    pub session: String,
    pub pane: u64,
    /// Its agent asks something first (e.g. whether to trust the folder):
    /// the message was not typed in.
    pub asking: bool,
    /// The message was typed in.
    pub sent: bool,
}

/// Where a new pane goes, from the pane shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PaneSplit {
    Beside,
    Below,
    /// In a window of its own.
    Window,
}

impl PaneSplit {
    fn name(self) -> &'static str {
        match self {
            Self::Beside => "beside",
            Self::Below => "below",
            Self::Window => "window",
        }
    }
}

/// A pane made by `split`: a shell, in the folder of the pane split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct NewPane {
    pub pane: u64,
    /// Its window's number.
    pub window: u8,
}

/// What `close` ends, with everything running in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CloseTarget {
    /// Never the session's last pane.
    Pane {
        pane: u64,
    },
    /// Never the session's last window.
    Window {
        window: u8,
    },
    Session,
}

impl CloseTarget {
    fn wire(self) -> serde_json::Value {
        match self {
            Self::Pane { pane } => serde_json::json!({ "close": "pane", "pane": pane }),
            Self::Window { window } => serde_json::json!({ "close": "window", "window": window }),
            Self::Session => serde_json::json!({ "close": "session" }),
        }
    }
}

/// A device paired with a machine: what the app keeps to talk to it.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct Paired {
    pub token: String,
    /// The name the machine gave the device (`phone`, or `phone-2` when
    /// that was taken).
    pub name: String,
    /// The machine's name.
    pub machine: String,
    pub host: String,
    pub port: u16,
    /// The SHA-256 of the machine's certificate, 64 lowercase hex digits:
    /// with it, calls go over TLS to that certificate only. None for a
    /// pairing from before TLS: plain HTTP, inside a VPN only.
    pub fingerprint: Option<String>,
}

impl std::fmt::Debug for Paired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Paired")
            .field("token", &REDACTED)
            .field("name", &self.name)
            .field("machine", &self.machine)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

/// What a `Debug` print shows for a token.
const REDACTED: &str = "<redacted>";

/// What a machine shows: its sessions and those of the machines it reaches,
/// grouped as imkr's sidebar groups them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct State {
    pub machine: String,
    /// The version of imkr there.
    pub version: String,
    /// The name the machine knows this device by now: renamed there, it
    /// changes here. None from an imkr too old to say.
    pub device: Option<String>,
    /// The machine asked first, then those it reaches.
    pub machines: Vec<Machine>,
}

/// A key the apps' key bar types into a pane. Not `Key`: Compose has one.
/// The size, in columns and rows, a pane is shown at on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PaneFit {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PaneKey {
    Esc,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Enter,
    /// Stops what runs in the pane: the user's key, not an agent's.
    CtrlC,
    /// Deletes the character before the cursor, typing straight into the
    /// pane; the user's key too. An older imkr refuses it.
    Backspace,
    /// Clears what the pane shows: a shell empties its screen, an agent
    /// draws its own anew. The user's key too; an older imkr refuses it.
    CtrlL,
}

impl PaneKey {
    /// The name `imkr remote` knows it by.
    fn name(self) -> &'static str {
        match self {
            Self::Esc => "esc",
            Self::Tab => "tab",
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
            Self::Enter => "enter",
            Self::CtrlC => "ctrl-c",
            Self::Backspace => "backspace",
            Self::CtrlL => "ctrl-l",
        }
    }
}

/// A question a keeper asks the user, on its session's board (F*n*).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BoardQuestion {
    /// The number after the F.
    pub id: u32,
    pub text: String,
    /// Where it comes from: a bee, a task.
    pub from: Option<String>,
    /// What the keeper recommends: the app offers to take it as the answer.
    pub recommend: Option<String>,
    /// Other questions it is about.
    pub refs: Vec<u32>,
    /// Still to answer.
    pub open: bool,
    /// The user's answer, word for word, once given.
    pub answer: Option<String>,
    /// Where the answer was given, when not on the machine: a phone's name.
    pub answered_by: Option<String>,
    /// When it was asked, seconds since 1970.
    pub asked_at: u64,
    /// When it was answered.
    pub answered_at: Option<u64>,
}

/// One of the keeper's answers to the user's questions (A*n*).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeeperAnswer {
    /// The number after the A.
    pub id: u32,
    /// The user's question: their own words, or the keeper's.
    pub question: Option<String>,
    pub text: String,
    /// `text`, which is Markdown, as blocks to draw.
    pub blocks: Vec<TextBlock>,
    /// Seconds since 1970.
    pub at: u64,
}

/// A session's board: what its keeper asks, and the latest answers both
/// ways.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionBoard {
    /// The open questions, the oldest first.
    pub open: Vec<BoardQuestion>,
    /// The user's last answers, the latest first.
    pub answered: Vec<BoardQuestion>,
    /// The keeper's last answers, the latest first.
    pub answers: Vec<KeeperAnswer>,
}

/// How many lines of a pane [`ImkrClient::read`] asks for, history included.
const READ_LINES: u32 = 200;

/// The connection to one paired machine.
#[derive(uniffi::Object)]
pub struct ImkrClient {
    host: String,
    port: u16,
    token: String,
    fingerprint: Option<String>,
    limits: Limits,
}

impl std::fmt::Debug for ImkrClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImkrClient")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("token", &REDACTED)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl ImkrClient {
    /// A client for `paired`: over TLS to its certificate if it has a
    /// fingerprint, else plain HTTP inside a VPN.
    #[uniffi::constructor]
    pub fn new(paired: Paired) -> Self {
        Self {
            host: paired.host,
            port: paired.port,
            token: paired.token,
            fingerprint: paired.fingerprint,
            limits: LIMITS,
        }
    }

    /// The sessions there and on the machines it reaches.
    pub fn state(&self) -> Result<State, ClientError> {
        let body = self.call("api/state", None)?;
        let wire: wire::State = serde_json::from_str(&body).map_err(|e| not_understood(&e))?;
        Ok(wire.into())
    }

    /// Types `text` into a pane, and Enter after it with `enter`. `host` is
    /// one of `State::hosts`, or `None` for the machine itself. With
    /// `no_dialog`, for what is typed in a conversation, the machine refuses
    /// while the agent waits: its dialog, not seen there, would take it.
    pub fn send(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        text: &str,
        enter: bool,
        no_dialog: bool,
    ) -> Result<(), ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
            "text": text,
            "enter": enter,
        });
        self.typed("api/send", body, no_dialog)
    }

    /// Types `keys` into a pane, one after the other, as the user. A
    /// machine too old for one of them types none: `ClientError::TooOld`.
    /// `no_dialog` as with `send`.
    pub fn keys(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        keys: Vec<PaneKey>,
        no_dialog: bool,
    ) -> Result<(), ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
            "keys": keys.into_iter().map(PaneKey::name).collect::<Vec<_>>(),
        });
        self.typed("api/keys", body, no_dialog)
    }

    /// Turns the wheel `lines` notches over a pane, positive up to older
    /// lines, for a program that takes the mouse: a full screen agent
    /// scrolls its own transcript, which the pane's text does not hold.
    /// `false` when the program does not take it (nothing was sent). A
    /// machine too old for it: `ClientError::TooOld`.
    pub fn scroll(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        lines: i32,
    ) -> Result<bool, ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
            "lines": lines,
        });
        let answer = newer(self.call("api/scroll", Some(&body)))?;
        let wire: wire::Scrolled = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(wire.scrolled)
    }

    /// The screen of a pane: its last lines, history included, the bottom
    /// line last, and how they look (none from a machine too old to say).
    /// With `fit` the pane takes this device's size first and keeps it for
    /// a while; reading again renews it, `release` ends it. A machine too
    /// old for it reads the pane at its own size.
    pub fn read(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        fit: Option<PaneFit>,
    ) -> Result<PaneScreen, ClientError> {
        let mut body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
            "lines": READ_LINES,
            "styled": true,
            // The rows as the pane shows them, and its cursor.
            "as_shown": true,
        });
        if let Some(fit) = fit {
            body["fit"] = serde_json::json!({ "cols": fit.cols, "rows": fit.rows });
        }
        pane_screen(&self.call("api/read", Some(&body))?)
    }

    /// What stands at `order` in the conversation of a pane, whole: a row
    /// or a step of a `Talk` shows only its beginning.
    pub fn talk_entry(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        order: u64,
    ) -> Result<TalkWhole, ClientError> {
        crate::talk_watch::whole(self, host, session, pane, order)
    }

    /// Gives a pane read with `fit` its own size back: this device no
    /// longer shows it.
    pub fn release(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
    ) -> Result<(), ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
        });
        self.call("api/release", Some(&body)).map(drop)
    }

    /// The board of `session`'s keeper: open questions, the last answers.
    /// A machine too old for it answers 404 (`ClientError::Server`).
    pub fn questions(
        &self,
        host: Option<String>,
        session: &str,
    ) -> Result<SessionBoard, ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
        });
        let answer = self.call("api/questions", Some(&body))?;
        let wire: wire::Board = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(wire.into())
    }

    /// What `session`'s keeper answered the user, the latest first: more
    /// than the board's last few. A machine too old for it:
    /// `ClientError::TooOld`.
    pub fn answers(
        &self,
        host: Option<String>,
        session: &str,
    ) -> Result<Vec<KeeperAnswer>, ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
        });
        let answer = newer(self.call("api/answers", Some(&body)))?;
        let wire: wire::Answers = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(wire.answers.into_iter().map(Into::into).collect())
    }

    /// Writes `text` to the keeper about its answer `id`: it reads which
    /// one is meant. No agent there to read it: the machine refuses with
    /// 409 (`ClientError::Server`).
    pub fn reply(
        &self,
        host: Option<String>,
        session: &str,
        id: u32,
        text: &str,
    ) -> Result<(), ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "id": id,
            "text": text,
        });
        newer(self.call("api/reply", Some(&body))).map(drop)
    }

    /// Answers open question `id` of `session` with `text`, word for word,
    /// as from this device. One answered meanwhile is not overwritten: the
    /// machine refuses with 409 (`ClientError::Server`), and says so.
    pub fn answer_question(
        &self,
        host: Option<String>,
        session: &str,
        id: u32,
        text: &str,
    ) -> Result<(), ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "id": id,
            "text": text,
        });
        self.call("api/answer", Some(&body)).map(drop)
    }

    /// Marks `session` "later at the computer" from this device (`on`), or
    /// takes the mark off. A machine too old for it: `ClientError::TooOld`.
    pub fn set_later(
        &self,
        host: Option<String>,
        session: &str,
        on: bool,
    ) -> Result<(), ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "set": on,
        });
        newer(self.call("api/later", Some(&body))).map(drop)
    }

    /// The notepad of a pane after `edit`, or as it is without one. A
    /// machine too old for it: `ClientError::TooOld`.
    pub fn notepad(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        edit: Option<NotepadEdit>,
    ) -> Result<Vec<PaneNote>, ClientError> {
        let mut body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
        });
        if let Some(edit) = edit {
            body["edit"] = edit.wire();
        }
        let answer = newer(self.call("api/notes", Some(&body)))?;
        let wire: wire::Notes = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(wire
            .notes
            .into_iter()
            .map(|n| PaneNote {
                text: n.text,
                sent: n.sent,
            })
            .collect())
    }

    /// The folders in `dir` on the machine `host` (`None`: the paired
    /// one), sorted, hidden ones left out: to choose where a session
    /// starts. A machine too old for it: `ClientError::TooOld`.
    pub fn folders(&self, host: Option<String>, dir: &str) -> Result<Vec<String>, ClientError> {
        let body = serde_json::json!({ "host": serde_json::Value::from(host), "dir": dir });
        let answer = newer(self.call("api/dirs", Some(&body)))?;
        let wire: wire::Folders = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(wire.dirs)
    }

    /// Starts a session; the answer comes once its agent is ready or asks
    /// something, which can take as long as the agent takes to start. A
    /// machine too old for it: `ClientError::TooOld`.
    pub fn start_session(&self, asked: NewSession) -> Result<StartedSession, ClientError> {
        let mut body = serde_json::json!({
            "host": serde_json::Value::from(asked.host.clone()),
            "dir": asked.dir,
            "shell": asked.starts == SessionStarts::Shell,
        });
        if let Some(name) = asked.name.filter(|n| !n.trim().is_empty()) {
            body["name"] = name.trim().into();
        }
        if let Some(message) = asked.message.filter(|m| !m.trim().is_empty()) {
            body["message"] = message.into();
        }
        let answer = newer(request(
            &Asking {
                host: &self.host,
                port: self.port,
                fingerprint: self.fingerprint.as_deref(),
                token: Some(&self.token),
                limits: Limits {
                    call: self.limits.call.max(START_CALL),
                    ..self.limits
                },
            },
            "api/start",
            &Payload::Json(&body),
        ))?;
        let wire: wire::Started = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(StartedSession {
            host: asked.host,
            session: wire.session,
            pane: wire.pane,
            asking: wire.asking,
            sent: wire.sent,
        })
    }

    /// A shell in a new pane beside or below `pane`, or in a new window,
    /// in its folder. A machine too old for it: `ClientError::TooOld`.
    pub fn split(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        how: PaneSplit,
    ) -> Result<NewPane, ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
            "how": how.name(),
        });
        let answer = newer(self.call("api/split", Some(&body)))?;
        let wire: wire::Split = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(NewPane {
            pane: wire.pane,
            window: wire.workspace,
        })
    }

    /// Closes a pane, a window or the whole session, ending what runs
    /// there (`shut`, as `close` is the object's own in Kotlin). A machine
    /// too old for it: `ClientError::TooOld`.
    pub fn shut(
        &self,
        host: Option<String>,
        session: &str,
        what: CloseTarget,
    ) -> Result<(), ClientError> {
        let mut body = what.wire();
        body["host"] = serde_json::Value::from(host);
        body["session"] = session.into();
        newer(self.call("api/close", Some(&body))).map(drop)
    }

    /// Whether the machine turns speech into text for this device: it has a
    /// speech-to-text service set up. A machine too old to know says no.
    pub fn dictation(&self) -> Result<bool, ClientError> {
        match self.call("api/dictate", None) {
            Ok(body) => {
                let wire: wire::Dictation =
                    serde_json::from_str(&body).map_err(|e| not_understood(&e))?;
                Ok(wire.on)
            }
            Err(ClientError::Server { status: 404, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The text spoken in `pcm`, a recording of 16-bit little-endian mono
    /// samples at `sample_rate`, as the machine's speech-to-text service hears
    /// it. The recording goes to the machine as WAV and is kept nowhere.
    pub fn dictate(&self, pcm: Vec<u8>, sample_rate: u32) -> Result<String, ClientError> {
        let wav = wav(pcm, sample_rate)?;
        let answer = request(
            &Asking {
                host: &self.host,
                port: self.port,
                fingerprint: self.fingerprint.as_deref(),
                token: Some(&self.token),
                limits: Limits {
                    call: self.limits.call.max(DICTATION_CALL),
                    ..self.limits
                },
            },
            "api/dictate",
            &Payload::Wav(&wav),
        )?;
        let wire: wire::Dictated = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(wire.text)
    }

    /// Tells the machine where this device takes notifications: a
    /// `UnifiedPush` endpoint and the kinds it wants; `None` stops them.
    /// The kinds the machine will send come back.
    pub fn set_push(
        &self,
        target: Option<PushTarget>,
        kinds: Vec<NoticeKind>,
    ) -> Result<Vec<NoticeKind>, ClientError> {
        let on = kinds.iter().map(|k| k.name()).collect::<Vec<_>>();
        let body = match target {
            Some(t) => serde_json::json!({
                "endpoint": t.endpoint, "p256dh": t.p256dh, "auth": t.auth, "on": on,
            }),
            None => serde_json::json!({ "endpoint": null, "on": on }),
        };
        let answer = self.call("api/push", Some(&body))?;
        let wire: wire::Pushes = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(kinds
            .into_iter()
            .filter(|k| wire.on.iter().any(|on| on == k.name()))
            .collect())
    }
}

impl ImkrClient {
    /// What the machine answers at `path`, a query included.
    pub(crate) fn get(&self, path: &str) -> Result<String, ClientError> {
        newer(self.call(path, None))
    }

    /// Types what `body` says, over `path`.
    fn typed(
        &self,
        path: &str,
        mut body: serde_json::Value,
        no_dialog: bool,
    ) -> Result<(), ClientError> {
        // Left out otherwise, as an older app does.
        if no_dialog {
            body["no_dialog"] = true.into();
        }
        match self.call(path, Some(&body)) {
            Err(ClientError::Server { detail, .. }) if too_old_to_type(&detail) => {
                Err(ClientError::TooOld)
            }
            other => other.map(drop),
        }
    }

    fn call(&self, path: &str, body: Option<&serde_json::Value>) -> Result<String, ClientError> {
        request(
            &Asking {
                host: &self.host,
                port: self.port,
                fingerprint: self.fingerprint.as_deref(),
                token: Some(&self.token),
                limits: self.limits,
            },
            path,
            &body.map_or(Payload::Nothing, Payload::Json),
        )
    }
}

/// Whether the machine says with `detail` that it does not know a key's name,
/// or, one behind it, what `no_dialog` is called there: it typed nothing. The
/// app only sends names it knows.
fn too_old_to_type(detail: &str) -> bool {
    detail.contains("is no key imkr types") || detail.contains("unknown option --no-dialog")
}

/// `answer`, or `ClientError::TooOld` where the machine knows no such call.
fn newer(answer: Result<String, ClientError>) -> Result<String, ClientError> {
    match answer {
        Err(ClientError::Server { status: 404, .. }) => Err(ClientError::TooOld),
        other => other,
    }
}

/// `pcm` as a WAV file: the 44-byte header of 16-bit PCM, then the
/// samples. Refused when it is no such recording, or longer than
/// `DICTATION_SECONDS`.
fn wav(pcm: Vec<u8>, sample_rate: u32) -> Result<Vec<u8>, ClientError> {
    let refused = |detail: String| Err(ClientError::Recording { detail });
    if !DICTATION_RATES.contains(&sample_rate) {
        return refused(format!(
            "A recording at {sample_rate} Hz: the app records at 16 000 Hz."
        ));
    }
    if pcm.is_empty() {
        return refused("The recording is empty: hold the microphone while speaking.".to_owned());
    }
    if !pcm.len().is_multiple_of(2) {
        return refused("The recording is cut in the middle of a sample.".to_owned());
    }
    let bytes_per_second = sample_rate * 2;
    let longest = u64::from(DICTATION_SECONDS) * u64::from(bytes_per_second);
    if pcm.len() as u64 > longest {
        return refused(format!(
            "The recording is longer than {} minutes: dictate it in parts.",
            DICTATION_SECONDS / 60
        ));
    }
    // At most two minutes at 48 kHz: far below 4 GiB.
    let data = u32::try_from(pcm.len()).expect("checked above");
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // the size of what follows of "fmt "
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&bytes_per_second.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // bytes per sample, all channels
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.extend(pcm);
    Ok(wav)
}

/// `/api/read`'s answer as the screen the apps draw.
pub(crate) fn pane_screen(answer: &str) -> Result<PaneScreen, ClientError> {
    let wire: wire::Read = serde_json::from_str(answer).map_err(|e| not_understood(&e))?;
    let screen = crate::screen::screen(
        wire.text,
        wire.styles.as_deref().unwrap_or_default(),
        wire.cursor,
        wire.screen,
    );
    Ok(crate::screen::with_links(screen, &wire.links))
}

/// Pairs this device with the machine of `link`, as `device_name`.
#[uniffi::export]
pub fn pair(link: PairLink, device_name: &str) -> Result<Paired, ClientError> {
    pair_within(link, device_name, LIMITS)
}

fn pair_within(link: PairLink, device_name: &str, limits: Limits) -> Result<Paired, ClientError> {
    let body = serde_json::json!({ "code": link.code, "name": device_name });
    let asking = Asking {
        host: &link.host,
        port: link.port,
        fingerprint: link.fingerprint.as_deref(),
        token: None,
        limits,
    };
    let body = request(&asking, "api/pair", &Payload::Json(&body))?;
    let wire: wire::Paired = serde_json::from_str(&body).map_err(|e| not_understood(&e))?;
    Ok(Paired {
        token: wire.token,
        name: wire.name,
        machine: wire.machine,
        host: link.host,
        port: link.port,
        fingerprint: link.fingerprint,
    })
}

/// Moves a pairing from before TLS to TLS: asks the machine, over the plain
/// HTTP inside the VPN this pairing already trusts with its token, where its
/// TLS port is and which certificate it shows, then reads the state over
/// TLS with that certificate pinned. The pairing to keep from now on, or
/// None when there is nothing to move: it has a fingerprint already, or the
/// imkr there is too old to serve TLS.
#[uniffi::export]
pub fn upgrade_to_tls(paired: Paired) -> Result<Option<Paired>, ClientError> {
    upgrade_within(paired, LIMITS)
}

fn upgrade_within(paired: Paired, limits: Limits) -> Result<Option<Paired>, ClientError> {
    if paired.fingerprint.is_some() {
        return Ok(None);
    }
    let asking = Asking {
        host: &paired.host,
        port: paired.port,
        fingerprint: None,
        token: Some(&paired.token),
        limits,
    };
    let offer = match request(&asking, "api/tls", &Payload::Nothing) {
        Ok(body) => body,
        Err(ClientError::Server { status: 404, .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let wire: wire::Tls = serde_json::from_str(&offer).map_err(|e| not_understood(&e))?;
    let fingerprint =
        http::parse_fingerprint(&wire.fingerprint).ok_or_else(|| ClientError::Server {
            status: 200,
            detail: "a certificate fingerprint this app does not understand".to_owned(),
        })?;
    let moved = Paired {
        host: wire.host.unwrap_or_else(|| paired.host.clone()),
        port: wire.port,
        fingerprint: Some(http::fingerprint_text(&fingerprint)),
        ..paired
    };
    // Kept only once it works: the certificate shown, the token taken.
    ImkrClient {
        limits,
        ..ImkrClient::new(moved.clone())
    }
    .state()?;
    Ok(Some(moved))
}

fn not_understood(e: &serde_json::Error) -> ClientError {
    ClientError::Server {
        status: 200,
        detail: format!("an answer this app does not understand: {e}"),
    }
}

/// The address a call goes to: resolved and checked once, then used as
/// it is, so a name cannot resolve elsewhere between check and call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub addr: SocketAddr,
    pub transport: Transport,
}

/// The state in `value`, as `/api/state` and `/api/state/live` give it.
pub(crate) fn state_from(value: serde_json::Value) -> Result<State, ClientError> {
    let wire: wire::State = serde_json::from_value(value).map_err(|e| not_understood(&e))?;
    Ok(wire.into())
}

/// Where `host` is, and how to speak to it: over TLS to the certificate
/// `fingerprint` names, anywhere; without one, plain HTTP, only where that
/// stays on this device or inside a VPN.
pub(crate) fn endpoint(
    host: &str,
    port: u16,
    fingerprint: Option<&str>,
) -> Result<Endpoint, ClientError> {
    let transport = match fingerprint {
        Some(text) => Transport::Pinned(http::parse_fingerprint(text).ok_or_else(|| {
            ClientError::WrongCertificate {
                host: host.to_owned(),
            }
        })?),
        None => Transport::PlainInVpn,
    };
    let host_only = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let addrs: Vec<SocketAddr> = match host_only.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => (host_only, port)
            .to_socket_addrs()
            .map_err(|_| ClientError::Unreachable {
                host: host.to_owned(),
                port,
                reason: "no such host".to_owned(),
            })?
            .collect(),
    };
    addrs
        .into_iter()
        .find(|addr| transport != Transport::PlainInVpn || inside(addr.ip()))
        .map(|addr| Endpoint { addr, transport })
        .ok_or_else(|| ClientError::NotInVpn {
            host: host.to_owned(),
        })
}

/// Whether plain HTTP to `ip` stays private: this device (loopback), or a
/// Tailscale or `NetBird` address (100.64.0.0/10), inside `WireGuard`.
fn inside(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback() || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// One call: where to, as whom (no token when pairing), within what.
struct Asking<'a> {
    host: &'a str,
    port: u16,
    fingerprint: Option<&'a str>,
    token: Option<&'a str>,
    limits: Limits,
}

/// What a call sends: nothing (a GET), JSON, or a recording.
enum Payload<'a> {
    Nothing,
    Json(&'a serde_json::Value),
    Wav(&'a [u8]),
}

/// Asks `path` (a GET, or a POST of `payload`) and gives the body of a good
/// answer, or what went wrong.
fn request(asking: &Asking, path: &str, payload: &Payload) -> Result<String, ClientError> {
    let endpoint = endpoint(asking.host, asking.port, asking.fingerprint)?;
    // `SocketAddr` puts an IPv6 address in brackets.
    let mut head = format!(
        "{} /{path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept: application/json\r\n",
        if matches!(payload, Payload::Nothing) {
            "GET"
        } else {
            "POST"
        },
        endpoint.addr
    );
    if let Some(token) = asking.token {
        head.push_str("Authorization: Bearer ");
        head.push_str(token);
        head.push_str("\r\n");
    }
    let json;
    let (kind, body): (Option<&str>, &[u8]) = match payload {
        Payload::Nothing => (None, &[]),
        Payload::Json(value) => {
            json = value.to_string();
            (Some("application/json"), json.as_bytes())
        }
        Payload::Wav(wav) => (Some("audio/wav"), wav),
    };
    if let Some(kind) = kind {
        let _ = write!(head, "Content-Type: {kind}\r\n");
    }
    let _ = write!(head, "Content-Length: {}\r\n\r\n", body.len());
    let mut wire = head.into_bytes();
    wire.extend_from_slice(body);
    let answer = http::exchange(endpoint.addr, endpoint.transport, asking.limits, &wire).map_err(
        |failure| match failure {
            Failure::Io(e) => ClientError::Unreachable {
                host: asking.host.to_owned(),
                port: asking.port,
                reason: reason(&e),
            },
            Failure::WrongCertificate => ClientError::WrongCertificate {
                host: asking.host.to_owned(),
            },
            Failure::TooLarge { status, limit } => ClientError::Server {
                status,
                detail: format!("an answer larger than {limit} bytes"),
            },
            Failure::NotUnderstood { status, detail } => ClientError::Server {
                status,
                detail: format!("an answer this app does not understand: {detail}"),
            },
        },
    )?;
    let status = answer.status;
    if (200..300).contains(&status) {
        return Ok(answer.body);
    }
    // `imkr remote` says why as `{"error": "..."}`.
    let mut detail: String = serde_json::from_str::<serde_json::Value>(&answer.body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| answer.body.trim().to_owned())
        .chars()
        .take(200)
        .collect();
    // Whatever answers there, the token does not come back out in an error.
    if let Some(token) = asking.token.filter(|t| !t.is_empty()) {
        detail = detail.replace(token, REDACTED);
    }
    Err(match status {
        401 => ClientError::NotPaired,
        403 if asking.token.is_none() => ClientError::WrongCode { detail },
        422 if asking.token.is_none() => ClientError::NameRefused { detail },
        _ => ClientError::Server { status, detail },
    })
}

/// A connection that failed, in a few words.
pub(crate) fn reason(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::ConnectionRefused => "nothing listens there".to_owned(),
        ErrorKind::TimedOut | ErrorKind::WouldBlock => "no answer in time".to_owned(),
        ErrorKind::UnexpectedEof => "the connection closed before an answer".to_owned(),
        _ => error.to_string(),
    }
}

/// What `imkr remote` sends, read here and turned into the records above: no
/// serde type crosses into the apps.
mod wire {
    use serde::Deserialize;

    use crate::sessions::{Found, Listed, agent, arrange};

    #[derive(Deserialize)]
    pub struct Read {
        pub text: String,
        /// One list of runs per line, from an imkr that knows `styled`.
        #[serde(default)]
        pub styles: Option<Vec<Vec<crate::screen::Run>>>,
        /// The cursor's line and the chars before it, from an imkr that
        /// knows `as_shown`.
        #[serde(default)]
        pub cursor: Option<(usize, usize)>,
        /// The line the pane's screen begins at, from an imkr that knows
        /// it.
        #[serde(default)]
        pub screen: Option<usize>,
        /// One list of links per line, from an imkr that knows them and
        /// where a line has any.
        #[serde(default)]
        pub links: Vec<Vec<crate::screen::Link>>,
    }

    /// Where an imkr with TLS serves the apps (`GET /api/tls`).
    #[derive(Deserialize)]
    pub struct Tls {
        /// None: the host asked.
        #[serde(default)]
        pub host: Option<String>,
        pub port: u16,
        pub fingerprint: String,
    }

    /// `POST /api/questions`: lists as `imkr question ls --json` gives them.
    #[derive(Deserialize)]
    pub struct Board {
        #[serde(default)]
        pub open: Vec<Question>,
        #[serde(default)]
        pub answered: Vec<Question>,
        #[serde(default)]
        pub answers: Vec<Reply>,
    }

    /// `POST /api/answers`, as `imkr answer ls --json` gives them.
    #[derive(Deserialize)]
    pub struct Answers {
        pub answers: Vec<Reply>,
    }

    #[derive(Deserialize)]
    pub struct Question {
        pub id: u32,
        pub text: String,
        #[serde(default)]
        pub from: Option<String>,
        #[serde(default)]
        pub recommend: Option<String>,
        #[serde(default)]
        pub refs: Vec<u32>,
        #[serde(default)]
        pub state: String,
        #[serde(default)]
        pub answer: Option<String>,
        #[serde(default)]
        pub answered_by: Option<String>,
        #[serde(default)]
        pub at: u64,
        #[serde(default)]
        pub closed_at: Option<u64>,
    }

    #[derive(Deserialize)]
    pub struct Reply {
        pub id: u32,
        #[serde(default)]
        pub question: Option<String>,
        pub text: String,
        #[serde(default)]
        pub at: u64,
    }

    impl From<Board> for super::SessionBoard {
        fn from(board: Board) -> Self {
            Self {
                open: board.open.into_iter().map(Into::into).collect(),
                answered: board.answered.into_iter().map(Into::into).collect(),
                answers: board.answers.into_iter().map(Into::into).collect(),
            }
        }
    }

    impl From<Question> for super::BoardQuestion {
        fn from(q: Question) -> Self {
            Self {
                id: q.id,
                text: q.text,
                from: q.from,
                recommend: q.recommend,
                refs: q.refs,
                // An imkr that writes no state means open: serde's default there.
                open: q.state.is_empty() || q.state == "open",
                answer: q.answer,
                answered_by: q.answered_by,
                asked_at: q.at,
                answered_at: q.closed_at,
            }
        }
    }

    impl From<Reply> for super::KeeperAnswer {
        fn from(r: Reply) -> Self {
            Self {
                id: r.id,
                question: r.question,
                blocks: crate::markdown::blocks(&r.text, crate::talk::prose),
                text: r.text,
                at: r.at,
            }
        }
    }

    /// `GET /api/dictate`: whether the machine has a speech-to-text service.
    #[derive(Deserialize)]
    pub struct Dictation {
        pub on: bool,
    }

    /// `POST /api/dictate`: the text spoken.
    #[derive(Deserialize)]
    pub struct Dictated {
        pub text: String,
    }

    /// The answer to `POST /api/push`: the kinds the machine will send.
    #[derive(Deserialize)]
    pub struct Pushes {
        pub on: Vec<String>,
    }

    #[derive(Deserialize)]
    pub struct Paired {
        pub token: String,
        pub name: String,
        pub machine: String,
    }

    #[derive(Deserialize)]
    pub struct State {
        pub machine: String,
        pub version: String,
        #[serde(default)]
        pub device: Option<String>,
        #[serde(default)]
        pub sessions: Vec<Session>,
        #[serde(default)]
        pub hosts: Vec<OtherMachine>,
    }

    #[derive(Deserialize)]
    pub struct OtherMachine {
        pub host: String,
        #[serde(default)]
        pub sessions: Vec<Session>,
        /// Why it did not answer; older versions left such a machine out.
        #[serde(default)]
        pub problem: Option<String>,
    }

    #[derive(Deserialize)]
    pub struct Session {
        pub name: String,
        /// How many panes; none for a machine's stand-in.
        #[serde(default)]
        pub panes: usize,
        #[serde(default)]
        pub dormant: Option<String>,
        #[serde(default)]
        pub by: String,
        #[serde(default)]
        pub keeper: bool,
        /// None from older versions of imkr.
        #[serde(default)]
        pub later: Option<Later>,
        #[serde(default)]
        pub questions: u32,
        /// Every pane; empty from older versions of imkr.
        #[serde(default)]
        pub all_panes: Vec<Pane>,
        /// Only the agents, for those older versions.
        #[serde(default)]
        pub agent_panes: Vec<Pane>,
    }

    #[derive(Deserialize)]
    pub struct Pane {
        #[serde(rename = "pane")]
        pub id: u64,
        #[serde(default)]
        pub program: String,
        #[serde(default)]
        pub workspace: u8,
        #[serde(default)]
        pub dir: String,
        #[serde(default)]
        pub state: String,
        /// Waiting in the background: `state` says `working` for it, what
        /// an app from before shows. False from an older imkr.
        #[serde(default)]
        pub background: bool,
        #[serde(default)]
        pub since: u64,
        #[serde(default)]
        pub title: String,
        /// Not from an older imkr: then the apps place the panes side by side.
        #[serde(default)]
        pub rect: Option<Rect>,
        #[serde(default)]
        pub notes: u32,
    }

    #[derive(Deserialize)]
    pub struct Later {
        pub at: u64,
        #[serde(default)]
        pub by: String,
    }

    /// `/api/scroll`'s answer.
    #[derive(Deserialize)]
    pub struct Scrolled {
        pub scrolled: bool,
    }

    /// `/api/dirs`'s answer.
    #[derive(Deserialize)]
    pub struct Folders {
        pub dirs: Vec<String>,
    }

    /// `/api/start`'s answer.
    #[derive(Deserialize)]
    pub struct Started {
        pub session: String,
        pub pane: u64,
        #[serde(default)]
        pub asking: bool,
        #[serde(default)]
        pub sent: bool,
    }

    /// `/api/split`'s answer.
    #[derive(Deserialize)]
    pub struct Split {
        pub pane: u64,
        pub workspace: u8,
    }

    /// `/api/notes`'s answer.
    #[derive(Deserialize)]
    pub struct Notes {
        pub notes: Vec<Note>,
    }

    #[derive(Deserialize)]
    pub struct Note {
        pub text: String,
        #[serde(default)]
        pub sent: bool,
    }

    #[derive(Deserialize)]
    pub struct Rect {
        pub x: u16,
        pub y: u16,
        pub w: u16,
        pub h: u16,
    }

    impl From<State> for super::State {
        fn from(state: State) -> Self {
            let here = Listed {
                host: None,
                problem: None,
                sessions: state.sessions.into_iter().map(Into::into).collect(),
            };
            let hosts = state.hosts.into_iter().map(|host| Listed {
                host: Some(host.host),
                problem: host.problem,
                sessions: host.sessions.into_iter().map(Into::into).collect(),
            });
            Self {
                machines: arrange(&state.machine, std::iter::once(here).chain(hosts).collect()),
                machine: state.machine,
                version: state.version,
                device: state.device,
            }
        }
    }

    impl From<Session> for Found {
        fn from(session: Session) -> Self {
            let panes = if session.all_panes.is_empty() {
                session.agent_panes
            } else {
                session.all_panes
            };
            Self {
                name: session.name,
                dormant: session.dormant,
                pane_count: session.panes,
                by: session.by,
                keeper: session.keeper,
                later: session
                    .later
                    .map(|l| crate::sessions::LaterMark { at: l.at, by: l.by }),
                questions: session.questions,
                panes: panes.into_iter().map(Into::into).collect(),
            }
        }
    }

    impl From<Pane> for crate::sessions::Pane {
        fn from(pane: Pane) -> Self {
            Self {
                id: pane.id,
                program: pane.program,
                window: pane.workspace,
                dir: pane.dir,
                agent: agent(&pane.state, pane.background),
                since: pane.since,
                title: pane.title,
                rect: pane.rect.map(|r| crate::sessions::PaneRect {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                }),
                notes: pane.notes,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{AgentDot, AgentState, LaterMark, Pane, PaneRect};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// What `imkr remote state` answered in a test world (`tests/mobile_api.py`),
    /// with an agent, a stopped session and another machine added.
    const STATE: &str = include_str!("../tests/fixtures/state.json");
    const TOKEN: &str = "5f3a0c9e1b7d4a2f8e6c0b1a9d7f3e5c2b4a6d8f0e1c3b5a7d9f2e4c6b8a0d1f";

    /// A pairing from before TLS, as an app keeps it.
    fn paired(host: &str, port: u16, token: &str) -> Paired {
        Paired {
            token: token.into(),
            name: "Pixel".into(),
            machine: "proofbox".into(),
            host: host.into(),
            port,
            fingerprint: None,
        }
    }

    fn plain(host: &str, port: u16, token: &str) -> ImkrClient {
        ImkrClient::new(paired(host, port, token))
    }

    /// A machine that answers one request: `reply` gets the request head
    /// and body and says status and body. The request comes back from `join`.
    fn machine(
        reply: impl FnOnce(&str, &str) -> (u16, String) + Send + 'static,
    ) -> (u16, std::thread::JoinHandle<(String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            let length = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            // A recording is no text: its bytes stand as they are where they can.
            let body = String::from_utf8_lossy(&body).into_owned();
            let (status, answer) = reply(&head, &body);
            let mut stream = stream;
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .unwrap();
            (head, body)
        });
        (port, served)
    }

    /// The bearer token, as the machine checks it: 401 without the right one.
    fn checks_token(head: &str, answer: &str) -> (u16, String) {
        let authorized = head
            .lines()
            .any(|l| l.eq_ignore_ascii_case(&format!("authorization: Bearer {TOKEN}")));
        if authorized {
            (200, answer.to_owned())
        } else {
            (401, r#"{"error":"not paired"}"#.to_owned())
        }
    }

    #[test]
    fn the_state_is_read_into_the_cores_own_records() {
        let (port, served) = machine(|head, _| checks_token(head, STATE));
        let state = plain("127.0.0.1", port, TOKEN).state().unwrap();
        let (head, _) = served.join().unwrap();
        assert!(head.starts_with("GET /api/state HTTP/1.1\r\n"), "{head}");
        assert_eq!(state.machine, "proofbox");
        assert_eq!(state.version, "0.21.151");
        // Paired as something else, renamed on the machine since: its name now.
        assert_eq!(state.device.as_deref(), Some("handy"));
        let names: Vec<&str> = state.machines.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["proofbox", "laptop", "desktop"]);
        let here = &state.machines[0];
        assert_eq!(here.host, None);
        let work = &here.sessions[0];
        assert_eq!(work.name, "work");
        assert_eq!(work.dormant, None);
        let programs: Vec<&str> = work.panes.iter().map(|p| p.program.as_str()).collect();
        assert_eq!(programs, ["sh", "cat", "claude"]);
        assert_eq!(
            work.panes[2],
            Pane {
                id: 2,
                program: "claude".into(),
                window: 2,
                dir: "imkr".into(),
                agent: Some(AgentState::Blocked),
                since: 42,
                title: "Fix the pairing".into(),
                rect: Some(PaneRect {
                    x: 0,
                    y: 0,
                    w: 120,
                    h: 40
                }),
                notes: 2,
            }
        );
        // The notes waiting on a notepad: none from an older imkr.
        assert_eq!(work.panes[0].notes, 0);
        assert_eq!(work.later, None);
        // Side by side in window 1, as the machine lays them out.
        let places: Vec<Option<PaneRect>> = work.panes.iter().map(|p| p.rect).collect();
        assert_eq!(
            places[..2],
            [
                Some(PaneRect {
                    x: 0,
                    y: 0,
                    w: 60,
                    h: 40
                }),
                Some(PaneRect {
                    x: 61,
                    y: 0,
                    w: 59,
                    h: 40
                })
            ]
        );
        assert_eq!(
            work.dots,
            [AgentDot {
                state: AgentState::Blocked,
                window: 2
            }]
        );
        // A bee on laptop, started from `work` here, sits under it.
        let bee = &here.sessions[1];
        assert_eq!((bee.name.as_str(), bee.depth), ("site", 1));
        assert_eq!(bee.host.as_deref(), Some("laptop"));
        assert_eq!(bee.elsewhere.as_deref(), Some("laptop"));
        // Marked "later at the computer" from a phone.
        assert_eq!(
            bee.later,
            Some(LaterMark {
                at: 1_796_000_000,
                by: "pixel".into()
            })
        );
        // The stopped session goes apart.
        assert_eq!(here.closed[0].name, "old");
        assert_eq!(here.closed[0].dormant.as_deref(), Some("stopped"));
        assert_eq!(here.closed[0].panes, []);
        // An older imkr there lists only its agents.
        let laptop = &state.machines[1];
        assert_eq!(laptop.host.as_deref(), Some("laptop"));
        assert_eq!(laptop.sessions[0].name, "main");
        assert!(laptop.sessions[0].keeper);
        assert_eq!(laptop.sessions[0].panes[0].id, 4);
        assert_eq!(laptop.sessions[0].panes[0].agent, Some(AgentState::Working));
        // Nor where they sit.
        assert_eq!(laptop.sessions[0].panes[0].rect, None);
        // A machine that did not answer, with why.
        assert_eq!(state.machines[2].problem.as_deref(), Some("offline"));
    }

    #[test]
    fn a_keepers_answers_are_read_and_one_is_replied_to() {
        let sent = |body: &str| serde_json::from_str::<serde_json::Value>(body).unwrap();
        let list = r##"{"answers": [{"id": 4, "question": "Which map?", "at": 300, "key": "m",
                         "text": "# Maps\nLeaflet."}]}"##;
        let (port, served) = machine(move |head, _| checks_token(head, list));
        let got = plain("127.0.0.1", port, TOKEN)
            .answers(None, "keeper")
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/answers HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            sent(&body),
            serde_json::json!({ "host": null, "session": "keeper" })
        );
        assert_eq!((got[0].id, got[0].at), (4, 300));
        assert_eq!(got[0].question.as_deref(), Some("Which map?"));
        assert!(matches!(
            got[0].blocks[0],
            TextBlock::Heading { level: 1, .. }
        ));

        let (port, served) = machine(|head, _| checks_token(head, r#"{"id":4}"#));
        plain("127.0.0.1", port, TOKEN)
            .reply(Some("laptop".into()), "keeper", 4, "Take \"it\"\nnow")
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/reply HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            sent(&body),
            serde_json::json!({ "host": "laptop", "session": "keeper", "id": 4,
                                "text": "Take \"it\"\nnow" })
        );

        let (port, served) = machine(|_, _| (404, r#"{"error":"nothing here"}"#.into()));
        let old = plain("127.0.0.1", port, TOKEN).answers(None, "keeper");
        served.join().unwrap();
        assert_eq!(old, Err(ClientError::TooOld));
    }

    #[test]
    fn a_sessions_board_is_read_and_a_question_answered() {
        // What `imkr remote` answers (`src/remote.rs` tests the same shape).
        let board = r#"{
            "open": [{"id": 1, "text": "Delete the old branch?", "from": "bee x",
                      "recommend": "keep it", "refs": [3], "state": "open", "at": 100}],
            "answered": [{"id": 2, "text": "Push?", "state": "answered", "at": 100,
                          "answer": "Yes,\nbut do not merge.", "answered_by": "pixel",
                          "closed_at": 200}],
            "answers": [{"id": 1, "question": "how far?", "text": "Three of five.", "at": 300}]
        }"#;
        let (port, served) = machine(move |head, _| checks_token(head, board));
        let got = plain("127.0.0.1", port, TOKEN)
            .questions(None, "keeper")
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(
            head.starts_with("POST /api/questions HTTP/1.1\r\n"),
            "{head}"
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "host": null, "session": "keeper" })
        );
        assert_eq!(
            got.open,
            [BoardQuestion {
                id: 1,
                text: "Delete the old branch?".into(),
                from: Some("bee x".into()),
                recommend: Some("keep it".into()),
                refs: vec![3],
                open: true,
                answer: None,
                answered_by: None,
                asked_at: 100,
                answered_at: None,
            }]
        );
        assert!(!got.answered[0].open);
        assert_eq!(
            got.answered[0].answer.as_deref(),
            Some("Yes,\nbut do not merge.")
        );
        assert_eq!(got.answered[0].answered_by.as_deref(), Some("pixel"));
        assert_eq!(got.answers[0].text, "Three of five.");

        let (port, served) = machine(|head, _| checks_token(head, r#"{"id":1}"#));
        plain("127.0.0.1", port, TOKEN)
            .answer_question(Some("laptop".into()), "keeper", 1, "Keep it;\n\"later\"")
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/answer HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "host": "laptop", "session": "keeper", "id": 1,
                                "text": "Keep it;\n\"later\"" })
        );
        // Answered meanwhile: the machine's words reach the app.
        let (port, served) =
            machine(|_, _| (409, r#"{"error":"F1 was answered meanwhile"}"#.into()));
        let refused = plain("127.0.0.1", port, TOKEN).answer_question(None, "keeper", 1, "x");
        served.join().unwrap();
        let Err(ClientError::Server {
            status: 409,
            detail,
        }) = refused
        else {
            panic!("{refused:?}");
        };
        assert!(detail.contains("answered meanwhile"), "{detail}");
    }

    #[test]
    fn a_session_is_marked_for_later_from_the_device() {
        let (port, served) = machine(|head, _| checks_token(head, "{}"));
        plain("127.0.0.1", port, TOKEN)
            .set_later(Some("laptop".into()), "site", true)
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/later HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "host": "laptop", "session": "site", "set": true })
        );
        // A machine from before the mark knows no such call.
        let (port, served) = machine(|_, _| (404, r#"{"error":"nothing here"}"#.into()));
        let old = plain("127.0.0.1", port, TOKEN).set_later(None, "work", false);
        served.join().unwrap();
        assert_eq!(old, Err(ClientError::TooOld));
    }

    /// The folders to start a session in, on a machine behind.
    #[test]
    fn folders_are_listed() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"dirs":["api","site"]}"#));
        let got = plain("127.0.0.1", port, TOKEN)
            .folders(Some("laptop".into()), "~/Development")
            .unwrap();
        assert_eq!(got, ["api", "site"]);
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/dirs HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "host": "laptop", "dir": "~/Development" })
        );
    }

    /// A session with the agent and a first message, or a shell; the
    /// name and message only when given. Where it landed comes back.
    #[test]
    fn a_session_is_started() {
        let started = r#"{"session":"api","pane":0,"asking":false,"sent":true}"#;
        let (port, served) = machine(|head, _| checks_token(head, started));
        let got = plain("127.0.0.1", port, TOKEN)
            .start_session(NewSession {
                host: Some("laptop".into()),
                dir: "~/api".into(),
                name: Some("  ".into()),
                starts: SessionStarts::Agent,
                message: Some("look at the tests".into()),
            })
            .unwrap();
        assert_eq!(
            got,
            StartedSession {
                host: Some("laptop".into()),
                session: "api".into(),
                pane: 0,
                asking: false,
                sent: true,
            }
        );
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/start HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({
                "host": "laptop", "dir": "~/api", "shell": false, "message": "look at the tests",
            })
        );
        let (port, served) = machine(|head, _| {
            checks_token(
                head,
                r#"{"session":"sh","pane":0,"asking":false,"sent":false}"#,
            )
        });
        plain("127.0.0.1", port, TOKEN)
            .start_session(NewSession {
                host: None,
                dir: "/srv".into(),
                name: Some(" sh ".into()),
                starts: SessionStarts::Shell,
                message: None,
            })
            .unwrap();
        let (_, body) = served.join().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "host": null, "dir": "/srv", "shell": true, "name": "sh" })
        );
    }

    /// Split, and close a pane, a window or a session, each named.
    #[test]
    fn panes_and_windows_are_split_and_closed() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"pane":4,"workspace":2}"#));
        let got = plain("127.0.0.1", port, TOKEN)
            .split(None, "work", 1, PaneSplit::Below)
            .unwrap();
        assert_eq!(got, NewPane { pane: 4, window: 2 });
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/split HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "host": null, "session": "work", "pane": 1, "how": "below" })
        );
        for (what, wire) in [
            (
                CloseTarget::Pane { pane: 4 },
                serde_json::json!({ "close": "pane", "pane": 4 }),
            ),
            (
                CloseTarget::Window { window: 2 },
                serde_json::json!({ "close": "window", "window": 2 }),
            ),
            (
                CloseTarget::Session,
                serde_json::json!({ "close": "session" }),
            ),
        ] {
            let (port, served) = machine(|head, _| checks_token(head, "{}"));
            plain("127.0.0.1", port, TOKEN)
                .shut(Some("laptop".into()), "work", what)
                .unwrap();
            let (head, body) = served.join().unwrap();
            assert!(head.starts_with("POST /api/close HTTP/1.1\r\n"), "{head}");
            let mut wire = wire;
            wire["host"] = "laptop".into();
            wire["session"] = "work".into();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&body).unwrap(),
                wire
            );
        }
        // The machine's refusal reaches the app as it is.
        let (port, served) = machine(|_, _| {
            (
                409,
                r#"{"error":"the last window is not closed this way: close the session"}"#.into(),
            )
        });
        let last =
            plain("127.0.0.1", port, TOKEN).shut(None, "work", CloseTarget::Window { window: 1 });
        served.join().unwrap();
        assert!(
            matches!(last, Err(ClientError::Server { status: 409, ref detail }) if detail.contains("close the session")),
            "{last:?}"
        );
    }

    /// A machine from before these knows none of the calls: too old, said
    /// as such, for each.
    #[test]
    fn starting_and_closing_on_an_older_machine_is_too_old() {
        let old = || {
            let (port, served) = machine(|_, _| (404, r#"{"error":"nothing here"}"#.into()));
            (plain("127.0.0.1", port, TOKEN), served)
        };
        let (client, served) = old();
        let folders = client.folders(None, "~");
        served.join().unwrap();
        let (client, served) = old();
        let started = client
            .start_session(NewSession {
                host: None,
                dir: "~".into(),
                name: None,
                starts: SessionStarts::Shell,
                message: None,
            })
            .map(drop);
        served.join().unwrap();
        let (client, served) = old();
        let split = client.split(None, "work", 0, PaneSplit::Window).map(drop);
        served.join().unwrap();
        let (client, served) = old();
        let closed = client.shut(None, "work", CloseTarget::Session);
        served.join().unwrap();
        assert_eq!(folders, Err(ClientError::TooOld));
        assert_eq!(started, Err(ClientError::TooOld));
        assert_eq!(split, Err(ClientError::TooOld));
        assert_eq!(closed, Err(ClientError::TooOld));
    }

    /// A full screen agent's transcript is scrolled by the wheel over its
    /// pane; whether the program took it comes back.
    #[test]
    fn a_pane_is_scrolled_by_the_wheel() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"scrolled":true}"#));
        let took = plain("127.0.0.1", port, TOKEN)
            .scroll(Some("laptop".into()), "work", 2, -3)
            .unwrap();
        assert!(took);
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/scroll HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "host": "laptop", "session": "work", "pane": 2, "lines": -3 })
        );
        let (port, served) = machine(|head, _| checks_token(head, r#"{"scrolled":false}"#));
        let took = plain("127.0.0.1", port, TOKEN).scroll(None, "work", 0, 5);
        served.join().unwrap();
        assert_eq!(took, Ok(false));
        // A machine from before the wheel knows no such call.
        let (port, served) = machine(|_, _| (404, r#"{"error":"nothing here"}"#.into()));
        let old = plain("127.0.0.1", port, TOKEN).scroll(None, "work", 0, 5);
        served.join().unwrap();
        assert_eq!(old, Err(ClientError::TooOld));
    }

    /// The notepad: read, and edited by a note's place and text; the
    /// machine's refusal of a note that moved reaches the app as it is.
    #[test]
    fn the_notepad_is_read_and_edited() {
        let notes = r#"{"notes":[{"text":"ask about the tests"},{"text":"rebase","sent":true}]}"#;
        let (port, served) = machine(|head, _| checks_token(head, notes));
        let got = plain("127.0.0.1", port, TOKEN)
            .notepad(None, "work", 2, None)
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/notes HTTP/1.1\r\n"), "{head}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "host": null, "session": "work", "pane": 2 })
        );
        assert_eq!(
            got,
            [
                PaneNote {
                    text: "ask about the tests".into(),
                    sent: false
                },
                PaneNote {
                    text: "rebase".into(),
                    sent: true
                }
            ]
        );
        for (edit, wire) in [
            (
                NotepadEdit::Add {
                    text: "a \"b\"".into(),
                },
                serde_json::json!({ "op": "add", "text": "a \"b\"" }),
            ),
            (
                NotepadEdit::Send {
                    index: 1,
                    text: "rebase".into(),
                },
                serde_json::json!({ "op": "send", "index": 1, "text": "rebase" }),
            ),
            (
                NotepadEdit::Remove {
                    index: 0,
                    text: "x".into(),
                },
                serde_json::json!({ "op": "remove", "index": 0, "text": "x" }),
            ),
        ] {
            let (port, served) = machine(|head, _| checks_token(head, r#"{"notes":[]}"#));
            plain("127.0.0.1", port, TOKEN)
                .notepad(Some("laptop".into()), "site", 0, Some(edit))
                .unwrap();
            let (_, body) = served.join().unwrap();
            let sent: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(sent["edit"], wire);
            assert_eq!(sent["host"], "laptop");
        }
        let (port, served) = machine(|_, _| {
            (
                409,
                r#"{"error":"that note is no longer there: the notepad changed, look again"}"#
                    .into(),
            )
        });
        let moved = plain("127.0.0.1", port, TOKEN).notepad(
            None,
            "work",
            2,
            Some(NotepadEdit::Remove {
                index: 0,
                text: "x".into(),
            }),
        );
        served.join().unwrap();
        assert!(
            matches!(&moved, Err(ClientError::Server { status: 409, detail }) if detail.contains("no longer there")),
            "{moved:?}"
        );
        let (port, served) = machine(|_, _| (404, r#"{"error":"nothing here"}"#.into()));
        let old = plain("127.0.0.1", port, TOKEN).notepad(None, "work", 2, None);
        served.join().unwrap();
        assert_eq!(old, Err(ClientError::TooOld));
    }

    #[test]
    fn a_token_the_machine_does_not_know_is_not_paired() {
        let (port, served) = machine(|head, _| checks_token(head, STATE));
        let reply = plain("127.0.0.1", port, &"00".repeat(32)).state();
        served.join().unwrap();
        assert_eq!(reply, Err(ClientError::NotPaired));
    }

    #[test]
    fn nothing_listening_is_unreachable() {
        let (port, _held) = crate::refused_port();
        let reply = plain("127.0.0.1", port, TOKEN).state();
        let Err(ClientError::Unreachable {
            host,
            port: at,
            reason,
        }) = reply
        else {
            panic!("{reply:?}");
        };
        assert_eq!((host.as_str(), at), ("127.0.0.1", port));
        assert_eq!(reason, "nothing listens there");
    }

    /// The WAV the core makes is the one Python's `wave` module writes for
    /// the same samples, byte for byte.
    #[test]
    fn a_recording_becomes_the_wav_python_writes() {
        let wav = wav(vec![1, 0, 255, 127], 16_000).unwrap();
        let python = "524946462800000057415645666d74201000000001000100803e0000007d000002001000\
                      64617461040000000100ff7f";
        let hex = wav.iter().fold(String::new(), |mut hex, b| {
            write!(hex, "{b:02x}").unwrap();
            hex
        });
        assert_eq!(hex, python);
    }

    #[test]
    fn a_recording_that_cannot_be_sent_is_refused_before_it_is() {
        let limit = DICTATION_SECONDS as usize * 16_000 * 2;
        assert!(wav(vec![0; limit], 16_000).is_ok());
        for (pcm, rate, says) in [
            (vec![0; limit + 2], 16_000, "longer than 2 minutes"),
            (Vec::new(), 16_000, "empty"),
            (vec![0; 3], 16_000, "middle of a sample"),
            (vec![0; 4], 8_000, "8000 Hz"),
        ] {
            let bytes = pcm.len();
            let Err(ClientError::Recording { detail }) = wav(pcm, rate) else {
                panic!("{rate} Hz, {bytes} bytes taken")
            };
            assert!(detail.contains(says), "{detail}");
        }
        // Refused here: nothing goes to the machine (nothing listens there).
        let refused = plain("127.0.0.1", 9, TOKEN).dictate(Vec::new(), 16_000);
        assert!(
            matches!(refused, Err(ClientError::Recording { .. })),
            "{refused:?}"
        );
    }

    #[test]
    fn a_recording_goes_as_wav_and_its_text_comes_back() {
        let (port, served) = machine(|head, _| {
            checks_token(head, r#"{"text":"Der Keeper soll die Pane rebasen."}"#)
        });
        let pcm = vec![7u8; 32_000];
        let text = plain("127.0.0.1", port, TOKEN)
            .dictate(pcm, 16_000)
            .unwrap();
        assert_eq!(text, "Der Keeper soll die Pane rebasen.");
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/dictate HTTP/1.1\r\n"), "{head}");
        assert!(head.contains("Content-Type: audio/wav\r\n"), "{head}");
        assert!(head.contains("Content-Length: 32044\r\n"), "{head}");
        assert!(body.starts_with("RIFF") && body.ends_with(&"\u{7}".repeat(100)));
    }

    /// The microphone shows only when the machine says it may; an imkr too
    /// old to know (404) says no, and so does one without a service.
    #[test]
    fn whether_to_dictate_is_the_machines_word() {
        for (status, answer, expected) in [
            (200, r#"{"on":true}"#, Ok(true)),
            (200, r#"{"on":false}"#, Ok(false)),
            (404, r#"{"error":"nothing here"}"#, Ok(false)),
            (
                401,
                r#"{"error":"not paired"}"#,
                Err(ClientError::NotPaired),
            ),
        ] {
            let (port, served) = machine(move |_, _| (status, answer.to_owned()));
            let said = plain("127.0.0.1", port, TOKEN).dictation();
            let (head, _) = served.join().unwrap();
            assert!(head.starts_with("GET /api/dictate HTTP/1.1\r\n"), "{head}");
            assert_eq!(said, expected, "{status} {answer}");
        }
    }

    /// The service's failure comes through in the machine's words, as a
    /// server error the app can show.
    #[test]
    fn a_failed_dictation_says_why() {
        let (port, served) = machine(|_, _| {
            (
                502,
                r#"{"error":"the speech-to-text service at 127.0.0.1:8092 failed (502)"}"#
                    .to_owned(),
            )
        });
        let said = plain("127.0.0.1", port, TOKEN).dictate(vec![0; 3200], 16_000);
        served.join().unwrap();
        assert_eq!(
            said,
            Err(ClientError::Server {
                status: 502,
                detail: "the speech-to-text service at 127.0.0.1:8092 failed (502)".into()
            })
        );
    }

    #[test]
    fn send_posts_what_the_page_posts() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"ok":true}"#));
        plain("127.0.0.1", port, TOKEN)
            .send(Some("laptop".into()), "main", 4, "yes", true, false)
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/send HTTP/1.1\r\n"), "{head}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "host": "laptop", "session": "main", "pane": 4,
                                "text": "yes", "enter": true })
        );
    }

    #[test]
    fn keys_go_by_the_names_imkr_web_knows() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"pane":4}"#));
        plain("127.0.0.1", port, TOKEN)
            .keys(
                None,
                "work",
                4,
                vec![
                    PaneKey::Esc,
                    PaneKey::Tab,
                    PaneKey::Up,
                    PaneKey::Down,
                    PaneKey::Left,
                    PaneKey::Right,
                    PaneKey::Enter,
                    PaneKey::CtrlC,
                    PaneKey::Backspace,
                    PaneKey::CtrlL,
                ],
                false,
            )
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/keys HTTP/1.1\r\n"), "{head}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "host": null, "session": "work", "pane": 4,
                "keys": ["esc", "tab", "up", "down", "left", "right", "enter", "ctrl-c",
                         "backspace", "ctrl-l"] })
        );
    }

    /// Only what is typed in a conversation says that no dialog is seen.
    #[test]
    fn what_is_typed_in_a_conversation_says_so() {
        for no_dialog in [true, false] {
            let (port, served) = machine(|head, _| checks_token(head, r#"{"pane":4}"#));
            plain("127.0.0.1", port, TOKEN)
                .send(None, "work", 4, "yes", true, no_dialog)
                .unwrap();
            let (_, text) = served.join().unwrap();
            let (port, served) = machine(|head, _| checks_token(head, r#"{"pane":4}"#));
            plain("127.0.0.1", port, TOKEN)
                .keys(None, "work", 4, vec![PaneKey::Enter], no_dialog)
                .unwrap();
            let (_, keys) = served.join().unwrap();
            for body in [text, keys] {
                let body: serde_json::Value = serde_json::from_str(&body).unwrap();
                let said = body.get("no_dialog").cloned();
                assert_eq!(said, no_dialog.then(|| true.into()), "{body}");
            }
        }
    }

    /// An imkr from before a key refuses its name, itself (400) or on a
    /// machine behind it (409, in `imkr send`'s words): too old, nothing typed.
    #[test]
    fn a_key_the_machine_does_not_know_is_too_old() {
        for (status, words) in [
            (400, r#"{"error":"\"ctrl-l\" is no key imkr types"}"#),
            (
                409,
                r#"{"error":"laptop: \"ctrl-l\" is no key imkr types: up, down, ctrl-c"}"#,
            ),
            (
                409,
                r#"{"error":"laptop: imkr: unknown option --no-dialog, nothing sent"}"#,
            ),
        ] {
            let (port, served) = machine(move |_, _| (status, words.into()));
            let old =
                plain("127.0.0.1", port, TOKEN).keys(None, "work", 4, vec![PaneKey::CtrlL], false);
            served.join().unwrap();
            assert_eq!(old, Err(ClientError::TooOld), "{status}");
        }
        // Any other refusal stays the machine's own words.
        let (port, served) = machine(|_, _| (409, r#"{"error":"no pane 4"}"#.into()));
        let gone =
            plain("127.0.0.1", port, TOKEN).keys(None, "work", 4, vec![PaneKey::CtrlL], false);
        served.join().unwrap();
        assert!(
            matches!(&gone, Err(ClientError::Server { status: 409, detail }) if detail == "no pane 4"),
            "{gone:?}"
        );
    }

    #[test]
    fn set_push_tells_the_machine_the_endpoint_and_kinds() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"on":["blocked","done"]}"#));
        let kept = plain("127.0.0.1", port, TOKEN)
            .set_push(
                Some(PushTarget {
                    endpoint: "https://ntfy.example/upX?up=1".into(),
                    p256dh: "BKey".into(),
                    auth: "Auth".into(),
                }),
                vec![NoticeKind::Waiting, NoticeKind::Failed, NoticeKind::Done],
            )
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/push HTTP/1.1\r\n"), "{head}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "endpoint": "https://ntfy.example/upX?up=1",
                                "p256dh": "BKey", "auth": "Auth",
                                "on": ["blocked", "failed", "done"] })
        );
        // What the machine took, in the app's words.
        assert_eq!(kept, [NoticeKind::Waiting, NoticeKind::Done]);

        let (port, served) = machine(|head, _| checks_token(head, r#"{"on":[]}"#));
        plain("127.0.0.1", port, TOKEN)
            .set_push(None, Vec::new())
            .unwrap();
        let (_, body) = served.join().unwrap();
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body, serde_json::json!({ "endpoint": null, "on": [] }));
    }

    /// Looks and the rows as shown are asked for; a machine too old to send
    /// them gives the text, which is drawn plain and without a cursor.
    #[test]
    fn a_pane_is_read_as_its_text() {
        let (port, served) =
            machine(|head, _| checks_token(head, r#"{"text":"$ echo hi\nhi\n$ "}"#));
        let text = plain("127.0.0.1", port, TOKEN)
            .read(Some("laptop".into()), "work", 2, None)
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/read HTTP/1.1\r\n"), "{head}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "host": "laptop", "session": "work", "pane": 2, "lines": 200, "styled": true,
                "as_shown": true,
            })
        );
        assert_eq!(text.text, "$ echo hi\nhi\n$ ");
        assert_eq!(text.spans, []);
        assert_eq!(text.cursor, None, "too old to say");
    }

    #[test]
    fn a_pane_read_at_the_phones_size_says_the_size_and_is_released() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"text":"$ "}"#));
        let fit = PaneFit { cols: 48, rows: 40 };
        plain("127.0.0.1", port, TOKEN)
            .read(None, "work", 2, Some(fit))
            .unwrap();
        let (_, body) = served.join().unwrap();
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "host": null, "session": "work", "pane": 2, "lines": 200,
                                "styled": true, "as_shown": true,
                                "fit": { "cols": 48, "rows": 40 } })
        );

        let (port, served) = machine(|head, _| checks_token(head, "{}"));
        plain("127.0.0.1", port, TOKEN)
            .release(Some("laptop".into()), "work", 2)
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/release HTTP/1.1\r\n"), "{head}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "host": "laptop", "session": "work", "pane": 2 })
        );
    }

    #[test]
    fn what_the_machine_says_comes_through() {
        let (port, served) =
            machine(|_, _| (409, r#"{"error":"session gone does not run"}"#.to_owned()));
        let reply = plain("127.0.0.1", port, TOKEN).send(None, "gone", 0, "x", false, false);
        served.join().unwrap();
        let error = reply.unwrap_err();
        assert_eq!(
            error,
            ClientError::Server {
                status: 409,
                detail: "session gone does not run".into()
            }
        );
        assert_eq!(
            error.to_string(),
            "The machine said: session gone does not run"
        );
    }

    #[test]
    fn pairing_sends_code_and_name_and_keeps_the_address() {
        let (port, served) = machine(|_, _| {
            (
                200,
                format!(
                    r#"{{"token":"{TOKEN}","name":"Pixel-2","machine":"laptop","version":"0.21.151"}}"#
                ),
            )
        });
        let link = PairLink {
            host: "127.0.0.1".into(),
            port,
            code: "ABCD-EFGH".into(),
            fingerprint: None,
        };
        let paired = pair(link, "Pixel").unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/pair HTTP/1.1\r\n"), "{head}");
        assert!(
            !head.to_ascii_lowercase().contains("authorization"),
            "{head}"
        );
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "code": "ABCD-EFGH", "name": "Pixel" })
        );
        assert_eq!(
            paired,
            Paired {
                token: TOKEN.into(),
                name: "Pixel-2".into(),
                machine: "laptop".into(),
                host: "127.0.0.1".into(),
                port,
                fingerprint: None,
            }
        );
    }

    #[test]
    fn a_wrong_code_says_so() {
        let (port, served) = machine(|_, _| (403, r#"{"error":"Wrong code."}"#.to_owned()));
        let link = PairLink {
            host: "127.0.0.1".into(),
            port,
            code: "ZZZZ-ZZZZ".into(),
            fingerprint: None,
        };
        let reply = pair(link, "Pixel");
        served.join().unwrap();
        assert_eq!(
            reply,
            Err(ClientError::WrongCode {
                detail: "Wrong code.".into()
            })
        );
    }

    #[test]
    fn a_name_like_the_machines_is_refused_in_the_machines_words() {
        // As src/remote.rs answers a device named like the machine.
        let said =
            "That is the name of this machine, not of the device: name the device after itself.";
        let (port, served) = machine(move |_, _| (422, format!(r#"{{"error":"{said}"}}"#)));
        let link = PairLink {
            host: "127.0.0.1".into(),
            port,
            code: "ABCD-EFGH".into(),
            fingerprint: None,
        };
        let reply = pair(link, "proofbox");
        served.join().unwrap();
        assert_eq!(
            reply,
            Err(ClientError::NameRefused {
                detail: said.into()
            })
        );
    }

    #[test]
    fn plain_http_goes_only_to_this_device_and_a_vpn() {
        for ip in [
            "127.0.0.1",
            "127.8.9.1",
            "::1",
            "100.64.0.1",
            "100.127.255.254",
            "::ffff:100.64.1.2",
        ] {
            assert!(inside(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "100.63.255.255",
            "100.128.0.1",
            "192.168.1.20",
            "10.0.0.5",
            "172.16.0.1",
            "8.8.8.8",
            "0.0.0.0",
            "::",
            "fd7a:115c:a1e0::1",
            "::ffff:192.168.1.20",
        ] {
            assert!(!inside(ip.parse().unwrap()), "{ip}");
        }
        let at = endpoint("[::1]", 4657, None).unwrap();
        assert_eq!(at.addr, "[::1]:4657".parse().unwrap());
        assert_eq!(at.transport, Transport::PlainInVpn);
        let at = endpoint("100.64.1.2", 4657, None).unwrap();
        assert_eq!(at.addr, "100.64.1.2:4657".parse().unwrap());
        assert!(endpoint("localhost", 4657, None).is_ok());
    }

    #[test]
    fn a_lan_or_internet_address_is_refused_before_connecting() {
        // A listener on all interfaces would take a call to any of them:
        // refused means no request was made at all.
        let refused = ClientError::NotInVpn {
            host: "192.0.2.7".into(),
        };
        let client = plain("192.0.2.7", 4657, TOKEN);
        assert_eq!(client.state(), Err(refused.clone()));
        assert_eq!(
            client.send(None, "main", 0, "x", true, false),
            Err(refused.clone())
        );
        let link = PairLink {
            host: "192.0.2.7".into(),
            port: 4657,
            code: "ABCD-EFGH".into(),
            fingerprint: None,
        };
        assert_eq!(pair(link, "Pixel"), Err(refused.clone()));
        assert!(refused.to_string().contains("VPN"), "{refused}");
    }

    #[test]
    fn the_token_shows_nowhere_but_in_its_header() {
        let client = plain("127.0.0.1", 1, TOKEN);
        let debug = format!("{client:?}");
        assert!(
            !debug.contains(TOKEN) && debug.contains(REDACTED),
            "{debug}"
        );
        let paired = Paired {
            token: TOKEN.into(),
            name: "Pixel".into(),
            machine: "laptop".into(),
            host: "100.64.1.2".into(),
            port: 4657,
            fingerprint: None,
        };
        let debug = format!("{paired:?}");
        assert!(!debug.contains(TOKEN) && debug.contains("Pixel"), "{debug}");
        // A peer that says the token back: it stays out of the error.
        let (port, served) = machine(|head, _| {
            let said = head
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("authorization"))
                .unwrap_or_default();
            (
                409,
                serde_json::json!({ "error": format!("got {said}") }).to_string(),
            )
        });
        let client = plain("127.0.0.1", port, TOKEN);
        let error = client.send(None, "main", 0, "x", true, false).unwrap_err();
        let (head, body) = served.join().unwrap();
        assert!(!format!("{error} {error:?}").contains(TOKEN), "{error:?}");
        assert!(format!("{error}").contains(REDACTED), "{error}");
        // Only in the header: not in the request line, not in the body.
        let line = head.lines().next().unwrap();
        assert!(
            !line.contains(TOKEN) && !body.contains(TOKEN),
            "{line} {body}"
        );
        assert_eq!(head.matches(TOKEN).count(), 1, "{head}");
    }

    /// A certificate and its key, as `imkr remote` makes them.
    struct Identity {
        cert: rustls::pki_types::CertificateDer<'static>,
        key: rustls::pki_types::PrivateKeyDer<'static>,
    }

    impl Identity {
        fn new() -> Self {
            let made = rcgen::generate_simple_self_signed(vec!["imkr-remote".into()]).unwrap();
            Identity {
                cert: made.cert.der().clone(),
                key: rustls::pki_types::PrivatePkcs8KeyDer::from(made.signing_key.serialize_der())
                    .into(),
            }
        }

        fn fingerprint(&self) -> String {
            http::fingerprint_text(&http::fingerprint(&self.cert))
        }
    }

    /// Shows a server's certificate and signs its handshake with `key`,
    /// whether that is the certificate's key or not.
    #[derive(Debug)]
    struct Shows(std::sync::Arc<rustls::sign::CertifiedKey>);

    impl rustls::server::ResolvesServerCert for Shows {
        fn resolve(
            &self,
            _: rustls::server::ClientHello<'_>,
        ) -> Option<std::sync::Arc<rustls::sign::CertifiedKey>> {
            Some(self.0.clone())
        }
    }

    /// A machine on TLS that shows `shown`'s certificate, signs with the key
    /// of `signs`, and answers one request as `reply` says. `join` gives the
    /// request, or None when no request came through the handshake.
    fn tls_machine(
        shown: &Identity,
        signs: &Identity,
        reply: impl FnOnce(&str, &str) -> (u16, String) + Send + 'static,
    ) -> (u16, std::thread::JoinHandle<Option<(String, String)>>) {
        let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let key = provider
            .key_provider
            .load_private_key(signs.key.clone_key())
            .unwrap();
        let certified = rustls::sign::CertifiedKey::new(vec![shown.cert.clone()], key);
        let config = std::sync::Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_cert_resolver(std::sync::Arc::new(Shows(std::sync::Arc::new(certified)))),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let connection = rustls::ServerConnection::new(config).unwrap();
            let mut reader = BufReader::new(rustls::StreamOwned::new(connection, stream));
            let mut head = String::new();
            loop {
                let mut line = String::new();
                // A refused handshake ends here: no request came.
                reader.read_line(&mut line).ok()?;
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            let length = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).ok()?;
            let body = String::from_utf8(body).unwrap();
            let (status, answer) = reply(&head, &body);
            let stream = reader.get_mut();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .ok()?;
            stream.conn.send_close_notify();
            stream.flush().ok()?;
            Some((head, body))
        });
        (port, served)
    }

    fn pinned(port: u16, fingerprint: &str) -> ImkrClient {
        ImkrClient::new(Paired {
            fingerprint: Some(fingerprint.into()),
            ..paired("127.0.0.1", port, TOKEN)
        })
    }

    #[test]
    fn the_pinned_certificate_connects() {
        let machine = Identity::new();
        let (port, served) = tls_machine(&machine, &machine, |head, _| checks_token(head, STATE));
        let state = pinned(port, &machine.fingerprint()).state().unwrap();
        assert_eq!(state.machine, "proofbox");
        let (head, _) = served.join().unwrap().expect("a request over TLS");
        assert!(head.starts_with("GET /api/state HTTP/1.1\r\n"), "{head}");
        // The pairing keeps the fingerprint as text in any form a link had.
        let shown = machine.fingerprint().to_uppercase();
        let (port, served) = tls_machine(&machine, &machine, |head, _| checks_token(head, STATE));
        assert!(pinned(port, &shown).state().is_ok());
        served.join().unwrap();
    }

    #[test]
    fn another_certificate_is_refused_before_anything_is_sent() {
        let machine = Identity::new();
        let impostor = Identity::new();
        let (port, served) = tls_machine(&impostor, &impostor, |head, _| checks_token(head, STATE));
        let refused = pinned(port, &machine.fingerprint()).state();
        assert_eq!(
            refused,
            Err(ClientError::WrongCertificate {
                host: "127.0.0.1".into()
            })
        );
        let said = refused.unwrap_err().to_string();
        assert!(
            said.contains("pair again") && said.contains("in between"),
            "{said}"
        );
        // Neither the request nor the token reached it.
        assert_eq!(served.join().unwrap(), None);
    }

    #[test]
    fn the_right_certificate_without_its_key_is_refused() {
        // The certificate is public: an impostor can show it, but cannot sign
        // the handshake with its key. Only the signature check tells.
        let machine = Identity::new();
        let impostor = Identity::new();
        let (port, served) = tls_machine(&machine, &impostor, |head, _| checks_token(head, STATE));
        let refused = pinned(port, &machine.fingerprint()).state();
        assert_eq!(
            refused,
            Err(ClientError::WrongCertificate {
                host: "127.0.0.1".into()
            })
        );
        assert_eq!(served.join().unwrap(), None);
    }

    #[test]
    fn a_damaged_fingerprint_never_falls_back_to_plain_http() {
        let (port, served) = machine(|head, _| checks_token(head, STATE));
        let refused = pinned(port, "not a fingerprint").state();
        assert_eq!(
            refused,
            Err(ClientError::WrongCertificate {
                host: "127.0.0.1".into()
            })
        );
        // The machine takes one connection: if the client had made one, it
        // would have been the first. It is this probe instead.
        let mut probe = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        probe.write_all(b"GET /probe HTTP/1.1\r\n\r\n").unwrap();
        let (head, _) = served.join().unwrap();
        assert!(head.starts_with("GET /probe "), "{head}");
    }

    #[test]
    fn with_a_pinned_certificate_a_lan_address_is_tried() {
        // Plain HTTP refuses it before connecting; TLS goes there. TEST-NET-1
        // answers nobody: the attempt itself is what shows.
        let lan = ImkrClient {
            limits: QUICK,
            ..ImkrClient::new(Paired {
                fingerprint: Some("ab".repeat(32)),
                ..paired("192.0.2.7", 4658, TOKEN)
            })
        };
        let Err(ClientError::Unreachable { host, .. }) = lan.state() else {
            panic!("tried and failed to connect");
        };
        assert_eq!(host, "192.0.2.7");
        assert_eq!(
            plain("192.0.2.7", 4658, TOKEN).state(),
            Err(ClientError::NotInVpn {
                host: "192.0.2.7".into()
            })
        );
    }

    #[test]
    fn pairing_over_tls_keeps_the_certificate() {
        let machine = Identity::new();
        let (port, served) = tls_machine(&machine, &machine, |_, _| {
            (
                200,
                format!(r#"{{"token":"{TOKEN}","name":"Pixel","machine":"proofbox"}}"#),
            )
        });
        let link = PairLink {
            host: "127.0.0.1".into(),
            port,
            code: "ABCD-EFGH".into(),
            fingerprint: Some(machine.fingerprint()),
        };
        let paired = pair(link, "Pixel").unwrap();
        assert_eq!(paired.fingerprint, Some(machine.fingerprint()));
        assert_eq!(paired.port, port);
        let (head, body) = served.join().unwrap().unwrap();
        assert!(head.starts_with("POST /api/pair HTTP/1.1\r\n"), "{head}");
        assert!(body.contains("ABCD-EFGH"), "{body}");
    }

    #[test]
    fn a_pairing_from_before_tls_moves_to_it() {
        let machine = Identity::new();
        let (tls_port, over_tls) =
            tls_machine(&machine, &machine, |head, _| checks_token(head, STATE));
        let offer = format!(
            r#"{{"host":null,"port":{tls_port},"fingerprint":"{}"}}"#,
            machine.fingerprint().to_uppercase()
        );
        let (port, asked) = machine_answering(offer);
        let moved = upgrade_to_tls(paired("127.0.0.1", port, TOKEN))
            .unwrap()
            .expect("moved");
        assert_eq!(
            moved,
            Paired {
                port: tls_port,
                fingerprint: Some(machine.fingerprint()),
                ..paired("127.0.0.1", port, TOKEN)
            }
        );
        let (head, _) = asked.join().unwrap();
        assert!(head.starts_with("GET /api/tls HTTP/1.1\r\n"), "{head}");
        // Proven over TLS before it was handed back.
        let (head, _) = over_tls.join().unwrap().expect("state over TLS");
        assert!(head.starts_with("GET /api/state HTTP/1.1\r\n"), "{head}");
        // Nothing more to move.
        assert_eq!(upgrade_to_tls(moved), Ok(None));
    }

    #[test]
    fn an_imkr_without_tls_stays_plain_and_a_wrong_offer_is_not_kept() {
        let (port, served) = machine(|_, _| (404, r#"{"error":"nothing here"}"#.to_owned()));
        assert_eq!(upgrade_to_tls(paired("127.0.0.1", port, TOKEN)), Ok(None));
        served.join().unwrap();
        // Offered a certificate the TLS port does not show: not moved.
        let machine = Identity::new();
        let impostor = Identity::new();
        let (tls_port, over_tls) =
            tls_machine(&impostor, &impostor, |head, _| checks_token(head, STATE));
        let offer = format!(
            r#"{{"port":{tls_port},"fingerprint":"{}"}}"#,
            machine.fingerprint()
        );
        let (port, asked) = machine_answering(offer);
        assert_eq!(
            upgrade_to_tls(paired("127.0.0.1", port, TOKEN)),
            Err(ClientError::WrongCertificate {
                host: "127.0.0.1".into()
            })
        );
        asked.join().unwrap();
        assert_eq!(over_tls.join().unwrap(), None);
        // Asked only over plain HTTP inside a VPN: not from a LAN address.
        assert_eq!(
            upgrade_to_tls(paired("192.0.2.7", 4657, TOKEN)),
            Err(ClientError::NotInVpn {
                host: "192.0.2.7".into()
            })
        );
    }

    fn machine_answering(answer: String) -> (u16, std::thread::JoinHandle<(String, String)>) {
        machine(move |head, _| checks_token(head, &answer))
    }

    const QUICK: Limits = Limits {
        connect: Duration::from_millis(500),
        call: Duration::from_millis(400),
        body: 1024,
    };

    fn quick(port: u16) -> ImkrClient {
        ImkrClient {
            limits: QUICK,
            ..plain("127.0.0.1", port, TOKEN)
        }
    }

    /// A machine that takes the connection and then does `then` with it.
    fn peer(then: impl FnOnce(std::net::TcpStream) + Send + 'static) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            then(stream);
        });
        port
    }

    fn times_out(reply: &Result<State, ClientError>, started: std::time::Instant) {
        let Err(ClientError::Unreachable { reason, .. }) = reply else {
            panic!("{reply:?}");
        };
        assert_eq!(reason, "no answer in time");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_silent_peer_cannot_hang_a_call() {
        let port = peer(|stream| {
            std::thread::sleep(Duration::from_secs(3));
            drop(stream);
        });
        let started = std::time::Instant::now();
        times_out(&quick(port).state(), started);
    }

    #[test]
    fn a_trickling_peer_cannot_hang_a_call() {
        let port = peer(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nX-Slow: ");
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if stream.write_all(b"a").is_err() {
                    return;
                }
            }
        });
        let started = std::time::Instant::now();
        times_out(&quick(port).state(), started);
    }

    #[test]
    fn a_flooding_peer_is_cut_off_at_the_limit() {
        // No length, no end: it sends until the connection closes.
        let port = peer(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            let chunk = [b'x'; 4096];
            for _ in 0..(64 * 1024 * 1024 / chunk.len()) {
                if stream.write_all(&chunk).is_err() {
                    return;
                }
            }
        });
        let started = std::time::Instant::now();
        let reply = ImkrClient {
            limits: Limits {
                body: 1024,
                ..LIMITS
            },
            ..plain("127.0.0.1", port, TOKEN)
        }
        .state();
        assert_eq!(
            reply,
            Err(ClientError::Server {
                status: 200,
                detail: "an answer larger than 1024 bytes".into()
            })
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn the_real_limits_are_set() {
        assert_eq!(LIMITS.body, 4 * 1024 * 1024);
        assert!(LIMITS.connect <= Duration::from_secs(10));
        assert!(LIMITS.call <= Duration::from_secs(60));
    }
}
