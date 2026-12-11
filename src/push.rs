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
    /// `blocked`, `failed`, `account`, `done` or `test`.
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
        serde_json::json!({
            "v": DEVICE_V,
            "kind": self.kind,
            "machine": self.machine,
            "session": self.session,
            "pane": self.pane,
            "window": self.window,
            "agent": self.agent,
            "text": cut(&self.text, 120),
        })
    }
}

/// Whether the phone stays silent now: someone is attached and typed
/// within `quiet` — they are looking at it.
pub fn quiet_now(attached: bool, last_key: Option<std::time::Instant>, quiet: u64) -> bool {
    attached && last_key.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(quiet))
}

/// The ntfy server and topic of a topic address: `https://ntfy.sh/x` →
/// (`https://ntfy.sh`, `x`).
pub fn ntfy_parts(address: &str) -> Option<(String, String)> {
    let address = address.trim_end_matches('/');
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
/// `devices`' endpoints (`remote::push_endpoints`), in the background:
/// the loop never waits on the network. Failures go to the server's log,
/// with the host of the address only.
pub fn send(push: &Push, event: Event, devices: Vec<String>) {
    let mut posts: Vec<(String, serde_json::Value)> = devices
        .into_iter()
        .map(|endpoint| (endpoint, event.for_device()))
        .collect();
    if push.wants(&event.kind) {
        if let Some(address) = &push.ntfy {
            match ntfy_parts(address) {
                Some((server, topic)) => posts.push((server, ntfy_body(&topic, &event))),
                None => eprintln!("push: not an ntfy topic address: {address}"),
            }
        }
        if let Some(address) = &push.webhook {
            posts.push((
                address.clone(),
                serde_json::to_value(&event).unwrap_or_default(),
            ));
        }
    }
    std::thread::spawn(move || {
        for (address, body) in posts {
            if let Err(e) = post(&address, &body) {
                eprintln!("push to {}: {e:#}", host_of(&address));
            }
        }
    });
}

/// POSTs `body` as JSON to `address` with curl and waits for it.
///
/// Address and body go to curl on stdin as a config, not on its command
/// line: a webhook address is often the secret itself (Slack, Discord, ntfy
/// topics), and every account on the machine can read argv with `ps`.
pub fn post(address: &str, body: &serde_json::Value) -> anyhow::Result<()> {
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
        .write_all(curl_config(address, &body.to_string()).as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        anyhow::bail!(
            "curl: {}",
            String::from_utf8_lossy(&out.stderr).trim().to_owned()
        );
    }
    Ok(())
}

/// curl's config for one JSON POST; values quoted the way curl reads them.
fn curl_config(address: &str, body: &str) -> String {
    let quote = |value: &str| {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        for c in value.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    };
    format!(
        "silent\nshow-error\nfail-with-body\nmax-time = 15\nheader = \"Content-Type: application/json\"\nurl = {}\ndata-binary = {}\n",
        quote(address),
        quote(body)
    )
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
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut got = Vec::new();
            let mut buf = [0; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got);
                if let Some((head, body)) = text.split_once("\r\n\r\n")
                    && head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|l| l.trim().parse::<usize>().ok())
                        == Some(body.len())
                {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            String::from_utf8(got).unwrap()
        });
        let body = serde_json::json!({ "text": "a \"quoted\" back\\slash\nline" });
        super::post(&format!("http://127.0.0.1:{port}/secret-topic?x=1"), &body).unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with("POST /secret-topic?x=1 HTTP/1.1"),
            "{request}"
        );
        let sent = request.split_once("\r\n\r\n").unwrap().1;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(sent).unwrap(),
            body
        );
    }

    /// A one-shot HTTP listener: the request it got, or `None` when
    /// nothing came within `wait`.
    fn listener(wait: std::time::Duration) -> (u16, std::thread::JoinHandle<Option<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let until = std::time::Instant::now() + wait;
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(_) if std::time::Instant::now() < until => {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    Err(_) => return None,
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut got = Vec::new();
            let mut buf = [0; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got);
                if let Some((head, body)) = text.split_once("\r\n\r\n")
                    && head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|l| l.trim().parse::<usize>().ok())
                        == Some(body.len())
                {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            Some(String::from_utf8(got).unwrap())
        });
        (port, server)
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
    fn a_blocked_agent_reaches_a_device_without_any_push_config() {
        let (port, server) = listener(std::time::Duration::from_secs(10));
        // `[push]` as it comes: no ntfy, no webhook.
        assert!(!Push::default().enabled());
        send(
            &Push::default(),
            blocked(),
            vec![format!("http://127.0.0.1:{port}/upTopic?up=1")],
        );
        let request = server
            .join()
            .unwrap()
            .expect("the device's endpoint was posted to");
        assert!(
            request.starts_with("POST /upTopic?up=1 HTTP/1.1"),
            "{request}"
        );
        let sent = request.split_once("\r\n\r\n").unwrap().1;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(sent).unwrap(),
            blocked().for_device()
        );
    }

    #[test]
    fn a_kind_the_config_does_not_want_still_reaches_a_device_that_does() {
        // `on` without "done": ntfy is not told, the device that asked is.
        let (ntfy_port, ntfy) = listener(std::time::Duration::from_secs(2));
        let (port, device) = listener(std::time::Duration::from_secs(10));
        let push = Push {
            ntfy: Some(format!("http://127.0.0.1:{ntfy_port}/topic")),
            ..Push::default()
        };
        let done = Event {
            kind: "done".into(),
            ..blocked()
        };
        send(&push, done, vec![format!("http://127.0.0.1:{port}/up")]);
        assert!(device.join().unwrap().is_some());
        assert_eq!(ntfy.join().unwrap(), None);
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
