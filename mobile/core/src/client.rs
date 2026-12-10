//! Talking to `imkr remote` on a machine: pairing, its sessions, typing into a
//! pane. Every call blocks; the apps make them off their UI thread.
//!
//! The token goes only into the `Authorization` header: never into an
//! address, an error or a `Debug` print.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use crate::PairLink;
use crate::sessions::Machine;

/// How long calls may take, and how much a machine may answer.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// To accept the connection.
    connect: Duration,
    /// For the whole call, reading included: typing into a pane on another
    /// machine goes through ssh from the machine asked.
    call: Duration,
    /// Bytes of an answer: a state with every session is far below.
    body: u64,
}

const LIMITS: Limits = Limits {
    connect: Duration::from_secs(5),
    call: Duration::from_secs(30),
    body: 4 * 1024 * 1024,
};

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
}

/// A device just paired with a machine: what the app keeps to talk to it.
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
}

impl std::fmt::Debug for Paired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Paired")
            .field("token", &REDACTED)
            .field("name", &self.name)
            .field("machine", &self.machine)
            .field("host", &self.host)
            .field("port", &self.port)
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
        }
    }
}

/// How many lines of a pane [`ImkrClient::read`] asks for, history included.
const READ_LINES: u32 = 200;

/// The connection to one paired machine.
#[derive(uniffi::Object)]
pub struct ImkrClient {
    host: String,
    port: u16,
    token: String,
    limits: Limits,
}

impl std::fmt::Debug for ImkrClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImkrClient")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("token", &REDACTED)
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl ImkrClient {
    #[uniffi::constructor]
    pub fn new(host: String, port: u16, token: String) -> Self {
        Self {
            host,
            port,
            token,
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
        self.call("api/send", Some(&body)).map(drop)
    }

    /// Types `keys` into a pane, one after the other, as the user.
    pub fn keys(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
        keys: Vec<PaneKey>,
    ) -> Result<(), ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
            "keys": keys.into_iter().map(PaneKey::name).collect::<Vec<_>>(),
        });
        self.call("api/keys", Some(&body)).map(drop)
    }

    /// The text of a pane: its last lines, history included, the bottom
    /// line last.
    pub fn read(
        &self,
        host: Option<String>,
        session: &str,
        pane: u64,
    ) -> Result<String, ClientError> {
        let body = serde_json::json!({
            "host": serde_json::Value::from(host),
            "session": session,
            "pane": pane,
            "lines": READ_LINES,
        });
        let answer = self.call("api/read", Some(&body))?;
        let wire: wire::Read = serde_json::from_str(&answer).map_err(|e| not_understood(&e))?;
        Ok(wire.text)
    }
}

impl ImkrClient {
    fn call(&self, path: &str, body: Option<&serde_json::Value>) -> Result<String, ClientError> {
        request(
            &Asking {
                host: &self.host,
                port: self.port,
                token: Some(&self.token),
                limits: self.limits,
            },
            path,
            body,
        )
    }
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
        token: None,
        limits,
    };
    let body = request(&asking, "api/pair", Some(&body))?;
    let wire: wire::Paired = serde_json::from_str(&body).map_err(|e| not_understood(&e))?;
    Ok(Paired {
        token: wire.token,
        name: wire.name,
        machine: wire.machine,
        host: link.host,
        port: link.port,
    })
}

fn not_understood(e: &serde_json::Error) -> ClientError {
    ClientError::Server {
        status: 200,
        detail: format!("an answer this app does not understand: {e}"),
    }
}

/// How a machine is spoken to. For now plain HTTP, and only where that
/// stays inside this device or a VPN; HTTPS with a pinned certificate
/// becomes another kind here, chosen by `endpoint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transport {
    PlainInVpn,
}

/// The address a call goes to: resolved and checked once, then used as
/// it is, so a name cannot resolve elsewhere between check and call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Endpoint {
    addr: SocketAddr,
    transport: Transport,
}

impl Endpoint {
    fn url(&self, path: &str) -> String {
        match self.transport {
            // `SocketAddr` puts an IPv6 address in brackets.
            Transport::PlainInVpn => format!("http://{}/{path}", self.addr),
        }
    }
}

/// Where `host` is, if plain HTTP may go there.
fn endpoint(host: &str, port: u16) -> Result<Endpoint, ClientError> {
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
        .find(|addr| inside(addr.ip()))
        .map(|addr| Endpoint {
            addr,
            transport: Transport::PlainInVpn,
        })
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
    token: Option<&'a str>,
    limits: Limits,
}

/// Asks `path` (a GET, or a POST of `body`) and gives the body of a good
/// answer, or what went wrong.
fn request(
    asking: &Asking,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<String, ClientError> {
    let endpoint = endpoint(asking.host, asking.port)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        // Error answers carry their reason as JSON: read it.
        .http_status_as_error(false)
        .timeout_connect(Some(asking.limits.connect))
        .timeout_global(Some(asking.limits.call))
        .build()
        .into();
    let url = endpoint.url(path);
    let bearer = asking.token.map(|token| format!("Bearer {token}"));
    let response = match body {
        None => {
            let mut get = agent.get(&url);
            if let Some(bearer) = &bearer {
                get = get.header("Authorization", bearer);
            }
            get.call()
        }
        Some(body) => {
            let mut post = agent.post(&url).header("Content-Type", "application/json");
            if let Some(bearer) = &bearer {
                post = post.header("Authorization", bearer);
            }
            post.send(body.to_string())
        }
    };
    let unreachable = |e: &ureq::Error| ClientError::Unreachable {
        host: asking.host.to_owned(),
        port: asking.port,
        reason: reason(e),
    };
    let mut response = response.map_err(|e| unreachable(&e))?;
    let status = response.status().as_u16();
    let body = match response
        .body_mut()
        .with_config()
        .limit(asking.limits.body)
        .read_to_string()
    {
        Ok(body) => body,
        Err(ureq::Error::BodyExceedsLimit(limit)) => {
            return Err(ClientError::Server {
                status,
                detail: format!("an answer larger than {limit} bytes"),
            });
        }
        Err(e) => return Err(unreachable(&e)),
    };
    if (200..300).contains(&status) {
        return Ok(body);
    }
    // `imkr remote` says why as `{"error": "..."}`.
    let mut detail: String = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| body.trim().to_owned())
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

/// A transport error in a few words: the connection, not the request, failed.
fn reason(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Io(e) => match e.kind() {
            std::io::ErrorKind::ConnectionRefused => "nothing listens there".to_owned(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                "no answer in time".to_owned()
            }
            _ => e.to_string(),
        },
        ureq::Error::Timeout(_) => "no answer in time".to_owned(),
        ureq::Error::HostNotFound => "no such host".to_owned(),
        other => other.to_string(),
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
        #[serde(default)]
        pub since: u64,
        #[serde(default)]
        pub title: String,
        #[serde(default)]
        pub tail: String,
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
                agent: agent(&pane.state),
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
    use crate::sessions::{AgentDot, AgentState, Pane};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// What `imkr remote state` answered in a test world (`tests/mobile_api.py`),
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
                tail: "Push the branch? (y/n)".into(),
            }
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
        // A machine that did not answer, with why.
        assert_eq!(state.machines[2].problem.as_deref(), Some("offline"));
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
    fn keys_go_by_the_names_imkr_web_knows() {
        let (port, served) = machine(|head, _| checks_token(head, r#"{"pane":4}"#));
        ImkrClient::new("127.0.0.1".into(), port, TOKEN.into())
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
                ],
            )
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/keys HTTP/1.1\r\n"), "{head}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "host": null, "session": "work", "pane": 4,
                "keys": ["esc", "tab", "up", "down", "left", "right", "enter", "ctrl-c"] })
        );
    }

    #[test]
    fn a_pane_is_read_as_its_text() {
        let (port, served) =
            machine(|head, _| checks_token(head, r#"{"text":"$ echo hi\nhi\n$ "}"#));
        let text = ImkrClient::new("127.0.0.1".into(), port, TOKEN.into())
            .read(Some("laptop".into()), "work", 2)
            .unwrap();
        let (head, body) = served.join().unwrap();
        assert!(head.starts_with("POST /api/read HTTP/1.1\r\n"), "{head}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "host": "laptop", "session": "work", "pane": 2, "lines": 200 })
        );
        assert_eq!(text, "$ echo hi\nhi\n$ ");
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
    fn a_name_like_the_machines_is_refused_in_the_machines_words() {
        // As src/remote.rs answers a device named like the machine.
        let said =
            "That is the name of this machine, not of the device: name the device after itself.";
        let (port, served) = machine(move |_, _| (422, format!(r#"{{"error":"{said}"}}"#)));
        let link = PairLink {
            host: "127.0.0.1".into(),
            port,
            code: "ABCD-EFGH".into(),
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
        let at = endpoint("[::1]", 4657).unwrap();
        assert_eq!(at.url("api/state"), "http://[::1]:4657/api/state");
        let at = endpoint("100.64.1.2", 4657).unwrap();
        assert_eq!(at.url("api/state"), "http://100.64.1.2:4657/api/state");
        assert!(endpoint("localhost", 4657).is_ok());
    }

    #[test]
    fn a_lan_or_internet_address_is_refused_before_connecting() {
        // A listener on all interfaces would take a call to any of them:
        // refused means no request was made at all.
        let refused = ClientError::NotInVpn {
            host: "192.0.2.7".into(),
        };
        let client = ImkrClient::new("192.0.2.7".into(), 4657, TOKEN.into());
        assert_eq!(client.state(), Err(refused.clone()));
        assert_eq!(
            client.send(None, "main", 0, "x", true),
            Err(refused.clone())
        );
        let link = PairLink {
            host: "192.0.2.7".into(),
            port: 4657,
            code: "ABCD-EFGH".into(),
        };
        assert_eq!(pair(link, "Pixel"), Err(refused.clone()));
        assert!(refused.to_string().contains("VPN"), "{refused}");
    }

    #[test]
    fn the_token_shows_nowhere_but_in_its_header() {
        let client = ImkrClient::new("127.0.0.1".into(), 1, TOKEN.into());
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
        };
        let debug = format!("{paired:?}");
        assert!(!debug.contains(TOKEN) && debug.contains("Pixel"), "{debug}");
        // A peer that says the token back: it stays out of the error.
        let (port, served) = machine(|head, _| {
            let said = head
                .lines()
                .find(|l| l.starts_with("authorization"))
                .unwrap_or_default();
            (
                409,
                serde_json::json!({ "error": format!("got {said}") }).to_string(),
            )
        });
        let client = ImkrClient::new("127.0.0.1".into(), port, TOKEN.into());
        let error = client.send(None, "main", 0, "x", true).unwrap_err();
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

    const QUICK: Limits = Limits {
        connect: Duration::from_millis(500),
        call: Duration::from_millis(400),
        body: 1024,
    };

    fn quick(port: u16) -> ImkrClient {
        ImkrClient {
            limits: QUICK,
            ..ImkrClient::new("127.0.0.1".into(), port, TOKEN.into())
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
            ..ImkrClient::new("127.0.0.1".into(), port, TOKEN.into())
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
