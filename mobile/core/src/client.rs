//! Talking to `imkr web` on a machine: pairing, its sessions, typing into a
//! pane. Every call blocks; the apps make them off their UI thread.

use std::time::Duration;

use crate::PairLink;

/// How long a machine has to accept the connection.
const CONNECT_WITHIN: Duration = Duration::from_secs(5);
/// How long a whole call may take: typing into a pane on another machine
/// goes through ssh from the machine asked.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// What went wrong, in words an app can show as they are.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ClientError {
    /// The machine does not know this device's token (any more).
    #[error("This device is not paired with the machine (any more): pair it again.")]
    NotPaired,
    /// The pairing code was wrong, used up or no longer open.
    // Not `message`: Kotlin errors have one of their own.
    #[error("{detail}")]
    WrongCode { detail: String },
    /// Nothing answered at the address.
    #[error("{host}:{port} cannot be reached: {reason}")]
    Unreachable {
        host: String,
        port: u16,
        reason: String,
    },
    /// The machine answered, but with an error.
    #[error("The machine said: {detail}")]
    Server { status: u16, detail: String },
}

/// A device just paired with a machine: what the app keeps to talk to it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Paired {
    pub token: String,
    /// The name the machine gave the device (`phone`, or `phone-2` when
    /// that was taken).
    pub name: String,
    /// The machine's name.
    pub machine: String,
    pub host: String,
    pub port: u16,
}

/// What a machine shows: its sessions and those of the machines it reaches.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct State {
    pub machine: String,
    /// The version of imkr there.
    pub version: String,
    pub sessions: Vec<Session>,
    pub hosts: Vec<Host>,
}

/// Another machine, by the name the machine asked reaches it by.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Host {
    pub host: String,
    pub sessions: Vec<Session>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Session {
    pub name: String,
    /// Not running: `stopped` (with the machine, or a crash) or `closed`.
    pub dormant: Option<String>,
    pub panes: Vec<Pane>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Pane {
    pub id: u64,
    /// The program in it, e.g. `claude`, or the shell.
    pub program: String,
    /// Its window's name, else its directory's.
    pub dir: String,
    /// The agent's state (`working`, `waiting`, `done`, …), empty for a
    /// pane without an agent.
    pub state: String,
    /// Seconds in this state.
    pub since: u64,
    /// What it says it does.
    pub title: String,
    /// For a waiting or finished agent, the bottom of its screen.
    pub tail: String,
}

/// The connection to one paired machine.
#[derive(uniffi::Object)]
pub struct ImkrClient {
    host: String,
    port: u16,
    token: String,
    agent: ureq::Agent,
}

#[uniffi::export]
impl ImkrClient {
    #[uniffi::constructor]
    pub fn new(host: String, port: u16, token: String) -> Self {
        Self {
            host,
            port,
            token,
            agent: agent(),
        }
    }

    /// The sessions there and on the machines it reaches.
    pub fn state(&self) -> Result<State, ClientError> {
        let response = self
            .agent
            .get(base(&self.host, self.port) + "api/state")
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
        let body = answer(&self.host, self.port, response, Asked::Paired)?;
        let wire: wire::State = serde_json::from_str(&body).map_err(|e| ClientError::Server {
            status: 200,
            detail: format!("an answer this app does not understand: {e}"),
        })?;
        Ok(wire.into())
    }

    /// Types `text` into a pane, and Enter after it with `enter`. `host` is
    /// one of `State::hosts`, or `None` for the machine itself.
    pub fn send(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        text: &str,
        enter: bool,
    ) -> Result<(), ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
            "text": text,
            "enter": enter,
        });
        let response = self
            .agent
            .post(base(&self.host, self.port) + "api/send")
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send(body.to_string());
        answer(&self.host, self.port, response, Asked::Paired).map(drop)
    }
}

/// Pairs this device with the machine of `link`, as `device_name`.
#[uniffi::export]
pub fn pair(link: PairLink, device_name: &str) -> Result<Paired, ClientError> {
    let body = serde_json::json!({ "code": link.code, "name": device_name });
    let response = agent()
        .post(base(&link.host, link.port) + "api/pair")
        .header("Content-Type", "application/json")
        .send(body.to_string());
    let body = answer(&link.host, link.port, response, Asked::Pairing)?;
    let wire: wire::Paired = serde_json::from_str(&body).map_err(|e| ClientError::Server {
        status: 200,
        detail: format!("an answer this app does not understand: {e}"),
    })?;
    Ok(Paired {
        token: wire.token,
        name: wire.name,
        machine: wire.machine,
        host: link.host,
        port: link.port,
    })
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        // Error answers carry their reason as JSON: read it.
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT_WITHIN))
        .timeout_global(Some(ANSWER_WITHIN))
        .build()
        .into()
}

/// `http://host:port/`, with an IPv6 host in brackets.
fn base(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("http://[{host}]:{port}/")
    } else {
        format!("http://{host}:{port}/")
    }
}

/// What was asked: a 403 means a wrong code when pairing.
#[derive(Clone, Copy)]
enum Asked {
    Pairing,
    Paired,
}

/// The body of a good answer, or what went wrong.
fn answer(
    host: &str,
    port: u16,
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    asked: Asked,
) -> Result<String, ClientError> {
    let unreachable = |reason: String| ClientError::Unreachable {
        host: host.to_owned(),
        port,
        reason,
    };
    let mut response = response.map_err(|e| unreachable(reason(&e)))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| unreachable(reason(&e)))?;
    if (200..300).contains(&status) {
        return Ok(body);
    }
    // `imkr web` says why as `{"error": "..."}`.
    let message = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| body.trim().chars().take(200).collect());
    Err(match (status, asked) {
        (401, _) => ClientError::NotPaired,
        (403, Asked::Pairing) => ClientError::WrongCode { detail: message },
        _ => ClientError::Server {
            status,
            detail: message,
        },
    })
}

/// A transport error in a few words: the connection, not the request, failed.
fn reason(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Io(e) => match e.kind() {
            std::io::ErrorKind::ConnectionRefused => "nothing listens there".to_owned(),
            _ => e.to_string(),
        },
        ureq::Error::Timeout(_) => "no answer in time".to_owned(),
        ureq::Error::HostNotFound => "no such host".to_owned(),
        other => other.to_string(),
    }
}

/// What `imkr web` sends, read here and turned into the records above: no
/// serde type crosses into the apps.
mod wire {
    use serde::Deserialize;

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
        pub sessions: Vec<Session>,
        #[serde(default)]
        pub hosts: Vec<Host>,
    }

    #[derive(Deserialize)]
    pub struct Host {
        pub host: String,
        #[serde(default)]
        pub sessions: Vec<Session>,
    }

    #[derive(Deserialize)]
    pub struct Session {
        pub name: String,
        #[serde(default)]
        pub dormant: Option<String>,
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
        pub dir: String,
        #[serde(default)]
        pub state: String,
        #[serde(default)]
        pub since: u64,
        #[serde(default)]
        pub title: String,
        #[serde(default)]
        pub tail: String,
    }

    impl From<State> for super::State {
        fn from(state: State) -> Self {
            Self {
                machine: state.machine,
                version: state.version,
                sessions: state.sessions.into_iter().map(Into::into).collect(),
                hosts: state.hosts.into_iter().map(Into::into).collect(),
            }
        }
    }

    impl From<Host> for super::Host {
        fn from(host: Host) -> Self {
            Self {
                host: host.host,
                sessions: host.sessions.into_iter().map(Into::into).collect(),
            }
        }
    }

    impl From<Session> for super::Session {
        fn from(session: Session) -> Self {
            let panes = if session.all_panes.is_empty() {
                session.agent_panes
            } else {
                session.all_panes
            };
            Self {
                name: session.name,
                dormant: session.dormant,
                panes: panes.into_iter().map(Into::into).collect(),
            }
        }
    }

    impl From<Pane> for super::Pane {
        fn from(pane: Pane) -> Self {
            Self {
                id: pane.id,
                program: pane.program,
                dir: pane.dir,
                state: pane.state,
                since: pane.since,
                title: pane.title,
                tail: pane.tail,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// What `imkr web state` answered in a test world (`tests/mobile_api.py`),
    /// with an agent, a stopped session and another machine added.
    const STATE: &str = include_str!("../tests/fixtures/state.json");
    const TOKEN: &str = "5f3a0c9e1b7d4a2f8e6c0b1a9d7f3e5c2b4a6d8f0e1c3b5a7d9f2e4c6b8a0d1f";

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
            let body = String::from_utf8(body).unwrap();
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
        let state = ImkrClient::new("127.0.0.1".into(), port, TOKEN.into())
            .state()
            .unwrap();
        let (head, _) = served.join().unwrap();
        assert!(head.starts_with("GET /api/state HTTP/1.1\r\n"), "{head}");
        assert_eq!(state.machine, "proofbox");
        assert_eq!(state.version, "0.21.151");
        let work = &state.sessions[0];
        assert_eq!(work.name, "work");
        assert_eq!(work.dormant, None);
        let programs: Vec<&str> = work.panes.iter().map(|p| p.program.as_str()).collect();
        assert_eq!(programs, ["sh", "cat", "claude"]);
        assert_eq!(
            work.panes[2],
            Pane {
                id: 2,
                program: "claude".into(),
                dir: "imkr".into(),
                state: "waiting".into(),
                since: 42,
                title: "Fix the pairing".into(),
                tail: "Push the branch? (y/n)".into(),
            }
        );
        assert_eq!(state.sessions[1].dormant.as_deref(), Some("stopped"));
        assert_eq!(state.sessions[1].panes, []);
        // An older imkr there lists only its agents.
        let laptop = &state.hosts[0];
        assert_eq!(laptop.host, "laptop");
        assert_eq!(laptop.sessions[0].panes[0].id, 4);
        assert_eq!(laptop.sessions[0].panes[0].state, "working");
    }

    #[test]
    fn a_token_the_machine_does_not_know_is_not_paired() {
        let (port, served) = machine(|head, _| checks_token(head, STATE));
        let reply = ImkrClient::new("127.0.0.1".into(), port, "00".repeat(32)).state();
        served.join().unwrap();
        assert_eq!(reply, Err(ClientError::NotPaired));
    }

    #[test]
    fn nothing_listening_is_unreachable() {
        // A port just given up: nothing listens there now.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let reply = ImkrClient::new("127.0.0.1".into(), port, TOKEN.into()).state();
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

    #[test]
    fn send_posts_what_the_page_posts() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"ok":true}"#));
        ImkrClient::new("127.0.0.1".into(), port, TOKEN.into())
            .send(Some("laptop".into()), "main", 4, "yes", true)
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
    fn what_the_machine_says_comes_through() {
        let (port, served) =
            machine(|_, _| (409, r#"{"error":"session gone does not run"}"#.to_owned()));
        let reply = ImkrClient::new("127.0.0.1".into(), port, TOKEN.into())
            .send(None, "gone", 0, "x", false);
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
    fn ipv6_hosts_go_in_brackets() {
        assert_eq!(base("fd00::1", 4657), "http://[fd00::1]:4657/");
        assert_eq!(base("100.64.1.2", 4657), "http://100.64.1.2:4657/");
    }
}
