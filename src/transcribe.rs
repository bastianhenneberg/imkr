//! Dictation from the apps: a recording the phone made goes to a
//! speech-to-text service set up in `[transcribe]`, and its text comes
//! back. imkr has no model of its own: the service runs where its owner
//! put it (a Whisper on this machine's GPU, another one in the VPN, a
//! cloud), and imkr only hands the recording over.
//!
//! Two forms are spoken:
//! - `openai`: `POST …/v1/audio/transcriptions` with the fields `file`,
//!   `model` and `language`, as `OpenAI`'s API takes them, and with it the
//!   whisper.cpp server, faster-whisper-server/speaches and `LocalAI`.
//! - `whisper-service`: the fields `audio` and `language`, as a small
//!   `FastAPI` Whisper service takes them (`POST /transcribe`).
//!
//! Both answer `{"text": "…"}`. curl does the talking, as for every other
//! address imkr calls (`curl`): the recording goes to it on stdin and
//! stays in memory, nothing of it is written to disk; address and key go
//! in its config, never on its command line.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The longest recording taken: two minutes of 16 kHz mono 16-bit WAV,
/// as the apps record it, is 3 840 044 bytes; this leaves a little room.
pub const MAX_AUDIO: usize = 4 * 1024 * 1024;
/// How long the service has to answer, recording sent to text back.
const WITHIN: Duration = Duration::from_secs(90);
/// How long to wait for the service's port to answer at all.
const CONNECT: Duration = Duration::from_secs(5);
/// The most of the service's answer read: text of two minutes of speech is
/// a few kilobytes.
const MAX_ANSWER: usize = 1024 * 1024;
/// The most of the service's own words passed on in an error.
const MAX_DETAIL: usize = 200;

/// `[transcribe]` in `config.toml`: where recordings from the apps are
/// turned into text. Without `url` the apps have no microphone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transcribe {
    /// The service's whole address, e.g.
    /// `http://127.0.0.1:8080/v1/audio/transcriptions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Which form it speaks.
    pub api: Api,
    /// The model to ask an `openai` service for; `whisper-1` without it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The language spoken, e.g. `de`; without it the service finds out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Words the service should expect (`Keeper, Pane, rebase, commit`), as
    /// `OpenAI`'s `prompt`: Whisper then writes them as you do. Only the
    /// `openai` form has such a field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// A file holding the service's API key, sent as `Authorization:
    /// Bearer`. In a file of its own so `config.toml` can be shared and
    /// synced without it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_file: Option<String>,
}

impl Transcribe {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether dictation is set up: a service to send to.
    pub fn is_on(&self) -> bool {
        self.url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Api {
    #[default]
    Openai,
    WhisperService,
}

/// Why no text came back, in words the app can show as they are.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// No `[transcribe] url`.
    Off,
    /// The setting cannot be used: a bad address, an unreadable key file.
    Setup(String),
    /// Nothing answered at the service's address.
    Unreachable { at: String, reason: String },
    /// It took longer than `WITHIN`.
    TimedOut { at: String },
    /// It answered with an error: its status and its words.
    Refused {
        at: String,
        status: u16,
        detail: String,
    },
    /// It answered, but not with text.
    NotUnderstood { at: String, detail: String },
}

impl Failure {
    /// The status `imkr remote` answers the app with: never 401 or 403,
    /// which the app reads as "not paired", whatever the service said.
    pub fn status(&self) -> &'static str {
        match self {
            Failure::Off => "404 Not Found",
            Failure::Setup(_) => "500 Internal Server Error",
            Failure::TimedOut { .. } => "504 Gateway Timeout",
            Failure::Unreachable { .. }
            | Failure::Refused { .. }
            | Failure::NotUnderstood { .. } => "502 Bad Gateway",
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Off => write!(
                f,
                "no speech-to-text service is set up on this machine ([transcribe] url in \
                 config.toml)"
            ),
            Failure::Setup(why) => write!(f, "the speech-to-text setting cannot be used: {why}"),
            Failure::Unreachable { at, reason } => {
                write!(
                    f,
                    "the speech-to-text service at {at} cannot be reached: {reason}"
                )
            }
            Failure::TimedOut { at } => write!(
                f,
                "the speech-to-text service at {at} did not answer within {} s",
                WITHIN.as_secs()
            ),
            Failure::Refused { at, status, detail } if detail.is_empty() => {
                write!(f, "the speech-to-text service at {at} failed ({status})")
            }
            Failure::Refused { at, status, detail } => {
                write!(
                    f,
                    "the speech-to-text service at {at} failed ({status}): {detail}"
                )
            }
            Failure::NotUnderstood { at, detail } => write!(
                f,
                "the speech-to-text service at {at} gave no text: {detail}"
            ),
        }
    }
}

/// The text spoken in `wav`, a WAV recording, as the service set up in
/// `setting` hears it.
pub fn transcribe(setting: &Transcribe, wav: &[u8]) -> Result<String, Failure> {
    transcribe_within(setting, wav, WITHIN)
}

fn transcribe_within(
    setting: &Transcribe,
    wav: &[u8],
    within: Duration,
) -> Result<String, Failure> {
    let url = setting
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or(Failure::Off)?;
    let target = Target::parse(url).map_err(Failure::Setup)?;
    let key = match &setting.api_key_file {
        Some(file) => Some(read_key(file).map_err(Failure::Setup)?),
        None => None,
    };
    let config = curl_config(setting, url, key.as_deref(), within);
    let at = target.shown();
    let answer = crate::curl::run(&config, wav).map_err(|e| Failure::Unreachable {
        at: at.clone(),
        reason: format!("curl: {e:#}"),
    })?;
    if !answer.ran() {
        return Err(match answer.exit {
            Some(crate::curl::TIMED_OUT) => Failure::TimedOut { at },
            _ => Failure::Unreachable {
                at,
                reason: answer.complaint(),
            },
        });
    }
    let (body, status) = answer
        .body_and_status()
        .map_err(|detail| Failure::NotUnderstood {
            at: at.clone(),
            detail,
        })?;
    let value: Option<serde_json::Value> = serde_json::from_str(&body).ok();
    if !(200..300).contains(&status) {
        let mut detail = value
            .as_ref()
            .and_then(said)
            .unwrap_or_else(|| body.trim().to_owned());
        if let Some(key) = key.as_deref().filter(|k| !k.is_empty()) {
            detail = detail.replace(key, "<redacted>");
        }
        return Err(Failure::Refused {
            at,
            status,
            detail: detail.chars().take(MAX_DETAIL).collect(),
        });
    }
    match value.as_ref().and_then(|v| v["text"].as_str()) {
        Some(spoken) => Ok(spoken.trim().to_owned()),
        None => Err(Failure::NotUnderstood {
            at,
            detail: "its answer has no \"text\"".to_owned(),
        }),
    }
}

/// What curl is told: where to, with which key, the fields of the
/// service's form and the recording from stdin, within what. The form's
/// text goes as `form-string`, so a prompt that starts with `@` or `<`
/// stays text and never names a file.
fn curl_config(setting: &Transcribe, url: &str, key: Option<&str>, within: Duration) -> String {
    use crate::curl::quote;
    use std::fmt::Write as _;
    let mut config = format!(
        "silent\nshow-error\nproto = \"=http,https\"\nconnect-timeout = {}\nmax-time = {}\n\
         max-filesize = {MAX_ANSWER}\nwrite-out = \"\\n%{{http_code}}\"\n{}\
         header = \"Accept: application/json\"\n",
        CONNECT.as_secs_f32().min(within.as_secs_f32()),
        within.as_secs_f32(),
        crate::curl::to(url)
    );
    if let Some(key) = key {
        let _ = writeln!(
            config,
            "header = {}",
            quote(&format!("Authorization: Bearer {key}"))
        );
    }
    let mut field = |name: &str, value: &str| {
        let _ = writeln!(
            config,
            "form-string = {}",
            quote(&format!("{name}={value}"))
        );
    };
    let language = setting
        .language
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "auto");
    let file = match setting.api {
        Api::Openai => {
            field("model", setting.model.as_deref().unwrap_or("whisper-1"));
            field("response_format", "json");
            if let Some(prompt) = setting.prompt.as_deref().filter(|p| !p.trim().is_empty()) {
                field("prompt", prompt);
            }
            "file"
        }
        Api::WhisperService => "audio",
    };
    if let Some(language) = language {
        field("language", language);
    }
    let _ = writeln!(
        config,
        "form = {}",
        quote(&format!("{file}=@-;filename=speech.wav;type=audio/wav"))
    );
    config
}

/// What a service says went wrong: `OpenAI`'s `{"error": {"message"}}`,
/// a plain `{"error"}`, or `FastAPI`'s `{"detail"}`.
fn said(value: &serde_json::Value) -> Option<String> {
    let text = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Null => None,
        other => Some(other.to_string()),
    };
    value["error"]["message"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| text(&value["error"]))
        .or_else(|| text(&value["detail"]))
}

/// The key in `file`, `~/` for the home directory: its first line.
fn read_key(file: &str) -> Result<String, String> {
    let path = match file.strip_prefix("~/") {
        Some(rest) => std::env::home_dir()
            .ok_or("no home directory for ~/")?
            .join(rest),
        None => std::path::PathBuf::from(file),
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("api_key_file {}: {e}", path.display()))?;
    let key = text.lines().next().unwrap_or_default().trim().to_owned();
    // A header cannot carry a line break or a control character.
    if key.is_empty() || key.chars().any(char::is_control) {
        return Err(format!("api_key_file {} holds no key", path.display()));
    }
    Ok(key)
}

/// Where the service is, as far as messages say: host and port of an
/// `http://` or `https://` address.
#[derive(Debug, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
}

impl Target {
    fn parse(url: &str) -> Result<Self, String> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err(format!("url {url:?} is neither http:// nor https://"));
        };
        let authority = rest.split('/').next().unwrap_or_default();
        if authority.contains('@') {
            return Err("url carries a user or password: put the key in api_key_file".to_owned());
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (host, after) = v6
                .split_once(']')
                .ok_or_else(|| format!("url {url:?} has an unclosed [ in its host"))?;
            (host, after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            }
        };
        if host.is_empty() {
            return Err(format!("url {url:?} has no host"));
        }
        crate::curl::refuse_readable(url).map_err(|why| format!("url: {why}"))?;
        let port = match port {
            Some(port) => port
                .parse()
                .map_err(|_| format!("url {url:?} has no port number after its host"))?,
            None if tls => 443,
            None => 80,
        };
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }

    /// Host and port for messages: not the path, which may carry a secret.
    fn shown(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!("{host}:{}", self.port)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead as _, Read as _, Write as _};

    /// What a fake service got: the request line, headers and body.
    #[derive(Debug, Default)]
    pub(crate) struct Got {
        pub line: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl Got {
        pub(crate) fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }

        /// The value of form field `name`, the recording's bytes for the file.
        pub(crate) fn field(&self, name: &str) -> Option<Vec<u8>> {
            let marker = format!("name=\"{name}\"");
            let at = self
                .body
                .windows(marker.len())
                .position(|w| w == marker.as_bytes())?;
            let rest = &self.body[at..];
            let start = rest.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
            let rest = &rest[start..];
            let end = rest.windows(4).position(|w| w == b"\r\n--")?;
            Some(rest[..end].to_vec())
        }
    }

    /// A speech-to-text service on a port of its own that takes one request
    /// and answers it with `status` and `body` after `delay`; what it got
    /// comes out of [`Served`]. The port was free a moment ago and may still
    /// be known elsewhere: a connection that ends without a whole request is
    /// someone else's waiting for their own server, or a client that gave up
    /// before its request was out, and passed over.
    pub(crate) fn fake_service(
        status: u16,
        body: &'static str,
        delay: Duration,
    ) -> (String, Served) {
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let over = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ended = std::sync::Arc::clone(&over);
        let handle = std::thread::spawn(move || {
            let mut passed = Vec::new();
            loop {
                // Read before the accept: once the exchange is over, every
                // connection the client made waits in the backlog already,
                // and an empty backlog stays empty.
                let over = ended.load(Ordering::SeqCst);
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if over {
                            return Err(passed);
                        }
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("the fake service cannot accept: {e}"),
                };
                match request(&stream) {
                    Ok(got) => {
                        std::thread::sleep(delay);
                        let mut stream = stream;
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        return Ok(got);
                    }
                    Err(e) => passed.push(e.to_string()),
                }
            }
        });
        (format!("http://{addr}"), Served { handle, over })
    }

    /// The request on `stream`, read whole: line, headers, body.
    fn request(stream: &std::net::TcpStream) -> std::io::Result<Got> {
        use std::io::{Error, ErrorKind};
        // An accepted socket keeps the listener's mode on some systems.
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut reader = std::io::BufReader::new(stream);
        let mut got = Got::default();
        if reader.read_line(&mut got.line)? == 0 {
            return Err(Error::new(
                ErrorKind::UnexpectedEof,
                "hung up before a request",
            ));
        }
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                return Err(Error::new(
                    ErrorKind::UnexpectedEof,
                    "hung up in the headers",
                ));
            }
            if line.trim().is_empty() {
                break;
            }
            let (k, v) = line
                .split_once(':')
                .ok_or_else(|| Error::new(ErrorKind::InvalidData, format!("header {line:?}")))?;
            got.headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
        let length: usize = got
            .header("content-length")
            .and_then(|l| l.parse().ok())
            .ok_or_else(|| Error::new(ErrorKind::InvalidData, "no Content-Length"))?;
        got.body = vec![0; length];
        reader.read_exact(&mut got.body)?;
        Ok(got)
    }

    /// A fake service at work. It serves until the test says the exchange
    /// is over, so it ends even when no request ever comes: a client that
    /// gives up before it connects, or connects and hangs up, leaves it
    /// nothing to wait for.
    pub(crate) struct Served {
        handle: std::thread::JoinHandle<Result<Got, Vec<String>>>,
        over: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl Served {
        /// The request, if a whole one came. Call it once the client has
        /// ended: what it sent is all there then.
        pub(crate) fn got(self) -> Result<Got, Vec<String>> {
            self.over.store(true, std::sync::atomic::Ordering::SeqCst);
            self.handle.join().unwrap()
        }

        /// The request, which must have come whole.
        pub(crate) fn join(self) -> Got {
            self.got()
                .unwrap_or_else(|passed| panic!("no whole request came, only {passed:?}"))
        }
    }

    fn setting(url: &str, api: Api) -> Transcribe {
        Transcribe {
            url: Some(url.to_owned()),
            api,
            ..Transcribe::default()
        }
    }

    const WAV: &[u8] = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80\x3e\x00\x00\x00\x7d\x00\x00\x02\x00\x10\x00data\x00\x00\x00\x00";

    #[test]
    fn the_openai_form_sends_file_model_and_language() {
        let (url, served) = fake_service(
            200,
            r#"{"text":" Der Keeper soll pushen. "}"#,
            Duration::ZERO,
        );
        let mut asked = setting(&format!("{url}/v1/audio/transcriptions"), Api::Openai);
        asked.language = Some("de".into());
        asked.model = Some("large-v3".into());
        asked.prompt = Some("Keeper, Pane, rebasen".into());
        assert_eq!(transcribe(&asked, WAV).unwrap(), "Der Keeper soll pushen.");
        let got = served.join();
        assert_eq!(got.line.trim(), "POST /v1/audio/transcriptions HTTP/1.1");
        assert!(
            got.header("content-type")
                .unwrap()
                .starts_with("multipart/form-data; boundary=")
        );
        assert_eq!(got.field("file").unwrap(), WAV);
        assert_eq!(got.field("model").unwrap(), b"large-v3");
        assert_eq!(got.field("language").unwrap(), b"de");
        assert_eq!(got.field("prompt").unwrap(), b"Keeper, Pane, rebasen");
        assert_eq!(got.field("audio"), None);
        assert_eq!(got.header("authorization"), None);
    }

    #[test]
    fn the_whisper_service_form_sends_audio_and_language() {
        let (url, served) = fake_service(
            200,
            r#"{"text":"Pane rebasen","language":"de","duration":1.5}"#,
            Duration::ZERO,
        );
        let mut asked = setting(&format!("{url}/transcribe"), Api::WhisperService);
        asked.language = Some("de".into());
        // Its form has no field for it: not sent, the service would refuse.
        asked.prompt = Some("Keeper".into());
        assert_eq!(transcribe(&asked, WAV).unwrap(), "Pane rebasen");
        let got = served.join();
        assert_eq!(got.line.trim(), "POST /transcribe HTTP/1.1");
        assert_eq!(got.field("audio").unwrap(), WAV);
        assert_eq!(got.field("language").unwrap(), b"de");
        assert_eq!(got.field("file"), None);
        assert_eq!(got.field("model"), None);
        assert_eq!(got.field("prompt"), None);
    }

    /// No language set, or `auto`: the service finds out itself.
    #[test]
    fn without_a_language_none_is_sent() {
        for language in [None, Some("auto".to_owned())] {
            let (url, served) = fake_service(200, r#"{"text":"hallo"}"#, Duration::ZERO);
            let mut asked = setting(&url, Api::Openai);
            asked.language = language;
            transcribe(&asked, WAV).unwrap();
            let got = served.join();
            assert_eq!(got.field("language"), None);
            assert_eq!(got.field("model").unwrap(), b"whisper-1");
            assert_eq!(got.line.trim(), "POST / HTTP/1.1");
        }
    }

    #[test]
    fn the_key_goes_in_a_header_and_never_into_an_error() {
        let dir =
            crate::testdir::root().join(format!("imkr-transcribe-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("key");
        std::fs::write(&file, "sk-secret-123\n").unwrap();
        let (url, served) = fake_service(
            401,
            r#"{"error":{"message":"Incorrect API key provided: sk-secret-123"}}"#,
            Duration::ZERO,
        );
        let mut asked = setting(&url, Api::Openai);
        asked.api_key_file = Some(file.display().to_string());
        let failure = transcribe(&asked, WAV).unwrap_err();
        let got = served.join();
        assert_eq!(got.header("authorization"), Some("Bearer sk-secret-123"));
        assert!(!failure.to_string().contains("sk-secret"), "{failure}");
        assert!(
            failure
                .to_string()
                .contains("Incorrect API key provided: <redacted>"),
            "{failure}"
        );
        // Not 401: the app would take it for its own pairing.
        assert_eq!(failure.status(), "502 Bad Gateway");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A full GPU makes such a service answer 5xx: said with its words.
    #[test]
    fn a_failing_service_is_said_with_its_words() {
        let (url, served) = fake_service(500, r#"{"detail":"CUDA out of memory"}"#, Duration::ZERO);
        let failure = transcribe(&setting(&url, Api::WhisperService), WAV).unwrap_err();
        served.join();
        let Failure::Refused { status, detail, at } = &failure else {
            panic!("{failure:?}")
        };
        assert_eq!((*status, detail.as_str()), (500, "CUDA out of memory"));
        assert!(url.ends_with(at.as_str()), "{at} in {url}");
        assert_eq!(failure.status(), "502 Bad Gateway");
    }

    /// The fake's port comes from the system and may have just been someone
    /// else's: a test elsewhere that waits for its own server by connecting
    /// and hanging up lands here first. The request that follows is still
    /// the one served.
    #[test]
    fn a_stranger_on_the_fakes_port_is_not_the_request() {
        let (url, served) = fake_service(200, r#"{"text":"hello"}"#, Duration::ZERO);
        let addr = url.strip_prefix("http://").unwrap();
        drop(std::net::TcpStream::connect(addr).unwrap());
        let said = transcribe(&setting(&url, Api::Openai), WAV).unwrap();
        assert_eq!(said, "hello");
        assert_eq!(served.join().field("file").unwrap(), WAV);
    }

    #[test]
    fn an_answer_without_text_is_no_text() {
        let (url, served) = fake_service(200, r#"{"language":"de"}"#, Duration::ZERO);
        let failure = transcribe(&setting(&url, Api::Openai), WAV).unwrap_err();
        served.join();
        assert!(
            matches!(failure, Failure::NotUnderstood { .. }),
            "{failure:?}"
        );
    }

    /// A client held up on a loaded machine may give up before its request
    /// is out, before or after it connected. The fake then ends with what
    /// came, as soon as it is told the exchange is over: a test that waits
    /// on it never hangs.
    #[test]
    fn a_fake_service_without_a_request_ends() {
        for connects in [false, true] {
            let (url, served) = fake_service(200, r#"{"text":"x"}"#, Duration::ZERO);
            if connects {
                drop(std::net::TcpStream::connect(url.strip_prefix("http://").unwrap()).unwrap());
            }
            let (ended, end) = std::sync::mpsc::channel();
            std::thread::spawn(move || ended.send(served.got().err()));
            let passed = end
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| panic!("still waiting for a request (connects: {connects})"));
            let passed = passed.expect("no request was sent");
            let expected: &[&str] = if connects {
                &["hung up before a request"]
            } else {
                &[]
            };
            assert_eq!(passed, expected, "connects: {connects}");
        }
    }

    #[test]
    fn a_slow_service_times_out() {
        let (url, served) = fake_service(200, r#"{"text":"late"}"#, Duration::from_millis(1500));
        let failure =
            transcribe_within(&setting(&url, Api::Openai), WAV, Duration::from_millis(300))
                .unwrap_err();
        assert!(matches!(failure, Failure::TimedOut { .. }), "{failure:?}");
        assert_eq!(failure.status(), "504 Gateway Timeout");
        // Held up on a loaded machine, curl may give up before its request
        // is out: then none came. What did come is the request.
        if let Ok(got) = served.got() {
            assert_eq!(got.field("file").unwrap(), WAV);
        }
    }

    #[test]
    fn nothing_listening_is_unreachable() {
        // Held, not given up: a port given up may be taken by the next test
        // beside that binds one, and answer. The listener goes, the
        // connection it took keeps its port from every other bind.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _near = std::net::TcpStream::connect(addr).unwrap();
        let _far = listener.accept().unwrap();
        drop(listener);
        let failure =
            transcribe(&setting(&format!("http://{addr}/x"), Api::Openai), WAV).unwrap_err();
        assert!(
            matches!(failure, Failure::Unreachable { .. }),
            "{failure:?}"
        );
        assert_eq!(failure.status(), "502 Bad Gateway");
    }

    #[test]
    fn without_a_url_it_is_off() {
        for url in [None, Some(String::new()), Some("  ".to_owned())] {
            let asked = Transcribe {
                url,
                ..Transcribe::default()
            };
            assert!(!asked.is_on());
            assert_eq!(transcribe(&asked, WAV), Err(Failure::Off));
        }
        assert!(setting("http://x", Api::Openai).is_on());
    }

    #[test]
    fn addresses_are_read_and_bad_ones_refused() {
        let t = Target::parse("http://127.0.0.1:8092/transcribe").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("127.0.0.1", 8092));
        let t = Target::parse("https://api.openai.com/v1/audio/transcriptions").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("api.openai.com", 443));
        let t = Target::parse("http://[::1]:9000").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("::1", 9000));
        assert_eq!(t.shown(), "[::1]:9000");
        for bad in [
            "ftp://x",
            "127.0.0.1:8092",
            "http://",
            "http://x:port/",
            "http://u:p@x/",
            "http://192.168.1.5:8092/transcribe",
            "http://gpu.tailnet.ts.net:8092/transcribe",
        ] {
            assert!(Target::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_setting_reads_from_toml() {
        let setting: Transcribe = toml::from_str(
            "url = \"http://127.0.0.1:8092/transcribe\"\napi = \"whisper-service\"\nlanguage = \"de\"\n",
        )
        .unwrap();
        assert_eq!(setting.api, Api::WhisperService);
        assert_eq!(setting.language.as_deref(), Some("de"));
        assert!(toml::from_str::<Transcribe>("api = \"azure\"").is_err());
    }
}
