//! Push to the phone: when an agent needs you, stopped on an error
//! or its account is used up, the server tells ntfy and/or a webhook, so it
//! reaches you with no terminal attached and the web page closed.
//!
//! ```toml
//! [push]
//! ntfy = "https://ntfy.sh/a-topic-only-you-know"
//! webhook = "https://example.org/imkr"   # gets the event as JSON
//! on = ["blocked", "failed", "account"]  # also "done"
//! quiet = 60    # nothing while you typed in this session that recently
//! link = "http://100.64.56.232:4657"     # opened by a tap; else imkr remote's
//! ```
//!
//! An `http://` address is posted to only on this machine or in the user's
//! VPN (`curl::refuse_readable`).

use crate::curl::quote;
use std::io::Write;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

/// The `[push]` table of the config.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Push {
    /// An ntfy topic as its whole address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ntfy: Option<String>,
    /// An address that gets each event as JSON (`Event`) by POST.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook: Option<String>,
    /// The kinds pushed: `blocked`, `failed`, `account`, `done`.
    pub on: Vec<String>,
    /// Seconds after the last key in this session during which nothing is
    /// pushed: the user is at the keyboard and sees it.
    pub quiet: u64,
    /// What a tap opens; without it imkr remote's address when it runs here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

impl Default for Push {
    fn default() -> Self {
        Self {
            ntfy: None,
            webhook: None,
            on: ["blocked", "failed", "account"].map(String::from).to_vec(),
            quiet: 60,
            link: None,
        }
    }
}

impl Push {
    /// Whether anything is set up to push to.
    pub fn enabled(&self) -> bool {
        self.ntfy.is_some() || self.webhook.is_some()
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether events of `kind` are pushed.
    pub fn wants(&self, kind: &str) -> bool {
        self.enabled() && self.on.iter().any(|k| k == kind)
    }
}

/// What happened, as the webhook gets it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Event {
    /// `blocked`, `failed`, `account`, `done`, `question` or `test`.
    pub kind: String,
    pub machine: String,
    pub session: String,
    pub pane: u64,
    pub window: u8,
    /// The agent, e.g. `claude`.
    pub agent: String,
    /// What happened, e.g. `needs you`.
    pub text: String,
    /// What the agent says it works on (its terminal title).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub task: String,
    /// The bottom of its screen: its question, or the error.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub screen: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub link: String,
    /// Its number in the live connections' spool (`live::spool`): a phone
    /// that gets it both live and pushed shows it once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// With `question`: the number of the question the keeper asks, F*n*
    /// on the session's board. Its text stays on the machine; the app
    /// fetches it over its own connection (`POST /api/questions`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<u32>,
}

impl Event {
    /// The notification's title: `workstation · php: claude needs you`.
    pub fn title(&self) -> String {
        format!(
            "{} · {}: {} {}",
            self.machine, self.session, self.agent, self.text
        )
    }

    /// Its text: the task, then the screen's bottom.
    pub fn message(&self) -> String {
        let mut parts = Vec::new();
        if !self.task.is_empty() {
            parts.push(self.task.clone());
        }
        if !self.screen.is_empty() {
            parts.push(self.screen.clone());
        }
        if parts.is_empty() {
            parts.push(format!("window {}, pane {}", self.window, self.pane));
        }
        let text = parts.join("\n");
        cut(&text, 600)
    }
}

/// The version of what a paired device gets (`Event::for_device`): the
/// app reads it with `mobile/core/src/notice.rs`.
pub const DEVICE_V: u32 = 1;

impl Event {
    /// What a paired device's `UnifiedPush` endpoint gets: who and where,
    /// for the notification and the pane a tap opens — and nothing of the
    /// pane's content. The endpoint usually belongs to a public push
    /// server (ntfy.sh), which reads the body as it passes.
    pub fn for_device(&self) -> serde_json::Value {
        let mut device = serde_json::json!({
            "v": DEVICE_V,
            "kind": self.kind,
            "machine": self.machine,
            "session": self.session,
            "pane": self.pane,
            "window": self.window,
            "agent": self.agent,
            "text": cut(&self.text, 120),
        });
        if let Some(id) = self.id {
            device["id"] = id.into();
        }
        if let Some(question) = self.question {
            device["question"] = question.into();
        }
        device
    }
}

/// A paired device to notify: where, and the keys to encrypt for.
#[derive(Clone)]
pub struct Target {
    pub endpoint: String,
    pub keys: crate::webpush::DeviceKeys,
}

/// The endpoint is the device's secret: a print names its host only.
impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("host", &host_of(&self.endpoint))
            .finish_non_exhaustive()
    }
}

/// How soon a push server should wake the device for an event of `kind`
/// (RFC 8030 §5.3).
fn urgency(kind: &str) -> &'static str {
    if matches!(kind, "blocked" | "failed") {
        "high"
    } else {
        "normal"
    }
}

/// Sends `event` to `to`, encrypted for it (RFC 8291), and waits.
pub fn post_to_device(to: &Target, event: &Event) -> anyhow::Result<()> {
    post_notice(to, &event.for_device(), &event.kind)
}

/// Sends what a device gets of an event of `kind` (`Event::for_device`),
/// also one another machine spooled (`live::relay`), to `to`.
pub fn post_notice(to: &Target, device: &serde_json::Value, kind: &str) -> anyhow::Result<()> {
    let body = crate::webpush::encrypt(&to.keys, device.to_string().as_bytes())?;
    let headers = [
        "Content-Type: application/octet-stream",
        "Content-Encoding: aes128gcm",
        // A day: a phone that is off gets it when it is back, not later.
        "TTL: 86400",
        &format!("Urgency: {}", urgency(kind)),
    ];
    curl(&to.endpoint, &headers, &Body::Bytes(&body))
}

/// Whether the phone stays silent now: someone is attached and typed
/// within `quiet` — they are looking at it.
pub fn quiet_now(attached: bool, last_key: Option<std::time::Instant>, quiet: u64) -> bool {
    attached && last_key.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(quiet))
}

/// The ntfy server and topic of a topic address: `https://ntfy.sh/x` →
/// (`https://ntfy.sh`, `x`).
pub fn ntfy_parts(address: &str) -> Option<(String, String)> {
    let address = address.trim().trim_end_matches('/');
    let (server, topic) = address.rsplit_once('/')?;
    if topic.is_empty() || !server.contains("://") || server.ends_with(':') {
        return None;
    }
    Some((server.to_owned(), topic.to_owned()))
}

/// The JSON ntfy publishes from.
pub fn ntfy_body(topic: &str, event: &Event) -> serde_json::Value {
    let urgent = matches!(event.kind.as_str(), "blocked" | "failed");
    let mut body = serde_json::json!({
        "topic": topic,
        "title": event.title(),
        "message": event.message(),
        "priority": if urgent { 4 } else { 3 },
        "tags": [match event.kind.as_str() {
            "blocked" => "raising_hand",
            "failed" => "warning",
            "account" => "hourglass",
            "done" => "white_check_mark",
            _ => "robot",
        }],
    });
    if !event.link.is_empty() {
        body["click"] = event.link.clone().into();
    }
    body
}

/// Sends `event` to what `push` names when it wants the kind, and to the
/// `devices`' endpoints (`remote::push_targets`), in the background:
/// the loop never waits on the network. With `live` (a device is paired)
/// it goes into the live connections' spool first, whose id the devices
/// get with it. Failures go to the server's log, with the host of the
/// address only.
pub fn send(push: &Push, event: Event, devices: Vec<Target>, live: bool) {
    let posts = posts_for(push, &event);
    std::thread::spawn(move || deliver(event, devices, live, posts));
}

/// `send`, waiting until it is done: for a command that ends right after,
/// which would take a thread of its own down with it.
pub fn send_now(push: &Push, event: Event, devices: Vec<Target>, live: bool) {
    let posts = posts_for(push, &event);
    deliver(event, devices, live, posts);
}

/// Where `push` sends `event` besides the devices: ntfy and the webhook,
/// when it wants the kind.
fn posts_for(push: &Push, event: &Event) -> Vec<(String, serde_json::Value)> {
    let mut posts: Vec<(String, serde_json::Value)> = Vec::new();
    if push.wants(&event.kind) {
        if let Some(address) = &push.ntfy {
            match ntfy_parts(address) {
                Some((server, topic)) => posts.push((server, ntfy_body(&topic, event))),
                None => eprintln!("push: not an ntfy topic address: {address}"),
            }
        }
        if let Some(address) = &push.webhook {
            posts.push((
                address.clone(),
                serde_json::to_value(event).unwrap_or_default(),
            ));
        }
    }
    posts
}

/// Hands `event` to the live connections (with `live`), the `devices` and
/// the `posts`, one after the other.
fn deliver(
    mut event: Event,
    devices: Vec<Target>,
    live: bool,
    posts: Vec<(String, serde_json::Value)>,
) {
    if live {
        match crate::persist::state_dir().and_then(|dir| crate::live::spool(&dir, &event)) {
            Ok(id) => event.id = Some(id),
            Err(e) => eprintln!("push to the live connections: {e:#}"),
        }
    }
    for device in devices {
        if let Err(e) = post_to_device(&device, &event) {
            eprintln!("push to {}: {e:#}", host_of(&device.endpoint));
        }
    }
    for (address, body) in posts {
        if let Err(e) = post(&address, &body) {
            eprintln!("push to {}: {e:#}", host_of(&address));
        }
    }
}

/// POSTs `body` as JSON to `address` with curl and waits for it.
pub fn post(address: &str, body: &serde_json::Value) -> anyhow::Result<()> {
    curl(
        address,
        &["Content-Type: application/json"],
        &Body::Text(&body.to_string()),
    )
}

/// What a POST carries: text goes in curl's config, bytes through a file
/// only this user reads (curl's config is text).
enum Body<'a> {
    Text(&'a str),
    Bytes(&'a [u8]),
}

/// POSTs `body` to `address` with `headers` and waits for it.
///
/// Address and body go to curl on stdin as a config, not on its command
/// line: a webhook address is often the secret itself (Slack, Discord, ntfy
/// topics), and every account on the machine can read argv with `ps`.
fn curl(address: &str, headers: &[&str], body: &Body) -> anyhow::Result<()> {
    use std::fmt::Write as _;
    let address = address.trim();
    crate::curl::refuse_readable(address).map_err(anyhow::Error::msg)?;
    let file = match body {
        Body::Text(_) => None,
        Body::Bytes(bytes) => Some(BodyFile::write(bytes)?),
    };
    let data = match (body, &file) {
        (Body::Text(text), _) => quote(text),
        (Body::Bytes(_), Some(file)) => quote(&format!("@{}", file.0.display())),
        (Body::Bytes(_), None) => unreachable!("written above"),
    };
    let mut config = String::from("silent\nshow-error\nfail-with-body\nmax-time = 15\n");
    for header in headers {
        let _ = writeln!(config, "header = {}", quote(header));
    }
    config.push_str(&crate::curl::to(address));
    let _ = writeln!(config, "data-binary = {data}");
    let mut child = Command::new("curl")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(config.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        anyhow::bail!(
            "curl: {}",
            String::from_utf8_lossy(&out.stderr).trim().to_owned()
        );
    }
    Ok(())
}

/// An encrypted message on its way to curl, removed when dropped.
struct BodyFile(std::path::PathBuf);

impl BodyFile {
    fn write(bytes: &[u8]) -> anyhow::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let name = format!(
            "imkr-push-{}-{}",
            std::process::id(),
            crate::remote::random_token()?
        );
        let path = std::env::temp_dir().join(name);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?
            .write_all(bytes)?;
        Ok(Self(path))
    }
}

impl Drop for BodyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Where `address` goes, without path or query — what a log may say about a
/// push address whose path is the secret.
pub fn host_of(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// `text` cut to `max` characters, with … when cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_push_reaches_its_address_with_the_body_intact() {
        let (port, server) = listener(std::time::Duration::from_secs(10));
        let body = serde_json::json!({ "text": "a \"quoted\" back\\slash\nline" });
        super::post(&format!("http://127.0.0.1:{port}/secret-topic?x=1"), &body).unwrap();
        let got = server.join().unwrap().expect("the push");
        assert!(
            got.head.starts_with("POST /secret-topic?x=1 HTTP/1.1"),
            "{}",
            got.head
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&got.body).unwrap(),
            body
        );
    }

    /// Task #12228: what an agent asks went out readable to everyone on the way.
    #[test]
    fn nothing_goes_out_readable() {
        // Port 1 answers nobody: an attempt would be curl's own error.
        for address in ["http://192.168.1.5:1/topic", "http://ntfy.example:1/topic"] {
            let why = super::post(address, &serde_json::json!({})).unwrap_err();
            assert!(why.to_string().starts_with("plain http goes only"), "{why}");
        }
    }

    /// curl makes several addresses of one with braces, past what
    /// `refuse_readable` looked at.
    #[test]
    fn an_address_is_one_address() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Ends the wait for an answer, should curl come.
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://127.0.0.1:{port}/{{a,b}}");
        let sent = std::thread::spawn(move || super::post(&address, &serde_json::json!({})));
        let mut came = 0;
        while !sent.is_finished() {
            came += usize::from(listener.accept().is_ok());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(sent.join().unwrap().is_err());
        assert_eq!(came, 1, "curl read the braces");
    }

    /// The listener's port comes from the system and may have just been
    /// someone else's: a test elsewhere that waits for its own server by
    /// connecting and hanging up lands here first. The push that follows is
    /// still the one taken.
    #[test]
    fn a_stranger_on_the_listeners_port_is_not_the_push() {
        let (port, server) = listener(std::time::Duration::from_secs(10));
        drop(std::net::TcpStream::connect(("127.0.0.1", port)).unwrap());
        let body = serde_json::json!({ "text": "hello" });
        super::post(&format!("http://127.0.0.1:{port}/topic"), &body).unwrap();
        let got = server.join().unwrap().expect("the push");
        assert!(got.head.starts_with("POST /topic HTTP/1.1"), "{}", got.head);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&got.body).unwrap(),
            body
        );
    }

    /// A request as a listener got it: its head as text, its body as bytes.
    struct Got {
        head: String,
        body: Vec<u8>,
    }

    /// A one-shot HTTP listener: the request it got, or `None` when
    /// nothing came within `wait`. A connection that hangs up without a
    /// request is someone else's waiting for their own server on a port
    /// that was free a moment ago, and passed over.
    fn listener(wait: std::time::Duration) -> (u16, std::thread::JoinHandle<Option<Got>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let until = std::time::Instant::now() + wait;
            loop {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(_) if std::time::Instant::now() < until => {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        continue;
                    }
                    Err(_) => return None,
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut got = Vec::new();
                let mut buf = [0; 4096];
                let mut split = None;
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                    split = split.or_else(|| got.windows(4).position(|w| w == b"\r\n\r\n"));
                    if let Some(at) = split {
                        let head = String::from_utf8_lossy(&got[..at]).into_owned();
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("Content-Length: "))
                            .and_then(|l| l.trim().parse::<usize>().ok());
                        if length == Some(got.len() - at - 4) {
                            break;
                        }
                    }
                }
                if got.is_empty() {
                    continue;
                }
                stream
                    .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
                let at = split.expect("a request head");
                return Some(Got {
                    head: String::from_utf8_lossy(&got[..at]).into_owned(),
                    body: got[at + 4..].to_vec(),
                });
            }
        });
        (port, server)
    }

    fn device(port: u16, path: &str) -> Target {
        let (p256dh, auth, _) = crate::webpush::TEST_DEVICE;
        Target {
            endpoint: format!("http://127.0.0.1:{port}{path}"),
            keys: crate::webpush::DeviceKeys::parse(p256dh, auth).unwrap(),
        }
    }

    fn blocked() -> Event {
        Event {
            kind: "blocked".into(),
            machine: "workstation".into(),
            session: "php".into(),
            pane: 7,
            window: 2,
            agent: "claude".into(),
            text: "needs you".into(),
            task: "the secret plan".into(),
            screen: "password: hunter2".into(),
            link: "http://x".into(),
            id: Some(1_765_432_100_000),
            question: None,
        }
    }

    #[test]
    fn a_device_gets_who_and_where_and_nothing_of_the_pane() {
        // The apps' core reads the same file in its tests (`notice.rs`).
        let pushed: serde_json::Value =
            serde_json::from_str(include_str!("../mobile/core/src/notice_pushed.json")).unwrap();
        assert_eq!(blocked().for_device(), pushed);
    }

    #[test]
    fn a_question_reaches_a_device_by_its_number_only() {
        // The apps' core reads the same file (`notice.rs`).
        let pushed: serde_json::Value =
            serde_json::from_str(include_str!("../mobile/core/src/notice_question.json")).unwrap();
        let question = Event {
            kind: "question".into(),
            machine: "workstation".into(),
            session: "keeper".into(),
            agent: "keeper".into(),
            text: "asks F7".into(),
            id: Some(1_765_432_100_001),
            question: Some(7),
            ..Event::default()
        };
        assert_eq!(question.for_device(), pushed);
        assert_eq!(blocked().for_device().get("question"), None);
    }

    #[test]
    fn a_blocked_agent_reaches_a_device_encrypted_without_any_push_config() {
        let (port, server) = listener(std::time::Duration::from_secs(10));
        // `[push]` as it comes: no ntfy, no webhook.
        assert!(!Push::default().enabled());
        send(
            &Push::default(),
            blocked(),
            vec![device(port, "/upTopic?up=1")],
            false,
        );
        let got = server
            .join()
            .unwrap()
            .expect("the device's endpoint was posted to");
        assert!(
            got.head.starts_with("POST /upTopic?up=1 HTTP/1.1"),
            "{}",
            got.head
        );
        for header in [
            "Content-Encoding: aes128gcm",
            "Content-Type: application/octet-stream",
            "TTL: 86400",
            "Urgency: high",
        ] {
            assert!(
                got.head.lines().any(|l| l == header),
                "{header} in {}",
                got.head
            );
        }
        // Nothing readable on the way: not even the machine's name.
        assert!(!String::from_utf8_lossy(&got.body).contains("workstation"));
        let opened = crate::webpush::open_as_test_device(&got.body).expect("opens for the device");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&opened).unwrap(),
            blocked().for_device()
        );
    }

    #[test]
    fn a_kind_the_config_does_not_want_still_reaches_a_device_that_does() {
        // `on` without "done": ntfy is not told, the device that asked is.
        let (ntfy_port, ntfy) = listener(std::time::Duration::from_secs(2));
        let (port, device_got) = listener(std::time::Duration::from_secs(10));
        let push = Push {
            ntfy: Some(format!("http://127.0.0.1:{ntfy_port}/topic")),
            ..Push::default()
        };
        let done = Event {
            kind: "done".into(),
            ..blocked()
        };
        send(&push, done, vec![device(port, "/up")], false);
        let got = device_got.join().unwrap().expect("the device was told");
        assert!(
            got.head.lines().any(|l| l == "Urgency: normal"),
            "{}",
            got.head
        );
        assert!(ntfy.join().unwrap().is_none());
    }

    #[test]
    fn the_phone_is_quiet_only_while_someone_attached_types() {
        let now = std::time::Instant::now();
        let long_ago = now.checked_sub(std::time::Duration::from_secs(120));
        assert!(quiet_now(true, Some(now), 60));
        assert!(!quiet_now(true, long_ago, 60));
        assert!(!quiet_now(true, None, 60));
        // Detached: nobody looks, whenever the last key was.
        assert!(!quiet_now(false, Some(now), 60));
        assert!(!quiet_now(true, Some(now), 0));
    }

    #[test]
    fn the_log_names_only_the_host_of_a_push_address() {
        assert_eq!(
            super::host_of("https://hooks.slack.com/services/T/B/secret"),
            "hooks.slack.com"
        );
        assert_eq!(super::host_of("https://ntfy.sh/my-topic?x=1"), "ntfy.sh");
    }

    use super::*;

    #[test]
    fn ntfy_addresses_split_into_server_and_topic() {
        assert_eq!(
            ntfy_parts("https://ntfy.sh/abc/"),
            Some(("https://ntfy.sh".into(), "abc".into()))
        );
        assert_eq!(
            ntfy_parts("http://10.0.0.2:8080/imkr"),
            Some(("http://10.0.0.2:8080".into(), "imkr".into()))
        );
        assert_eq!(ntfy_parts("https://ntfy.sh"), None);
        assert_eq!(ntfy_parts("abc"), None);
    }

    #[test]
    fn events_read_well() {
        let event = Event {
            kind: "blocked".into(),
            machine: "workstation".into(),
            session: "php".into(),
            agent: "claude".into(),
            text: "needs you".into(),
            task: "PHP-Sicherheitslücke prüfen".into(),
            screen: "Do you want to proceed?\n❯ 1. Yes".into(),
            link: "http://x".into(),
            ..Event::default()
        };
        assert_eq!(event.title(), "workstation · php: claude needs you");
        assert_eq!(
            event.message(),
            "PHP-Sicherheitslücke prüfen\nDo you want to proceed?\n❯ 1. Yes"
        );
        let body = ntfy_body("t", &event);
        assert_eq!(body["priority"], 4);
        assert_eq!(body["click"], "http://x");
        assert!(Push::default().on.contains(&"blocked".to_owned()));
        assert!(!Push::default().wants("blocked"));
    }
}
