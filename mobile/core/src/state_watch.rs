//! The sessions live: `GET /api/state/live` on `imkr remote` sends the state
//! once, then a change only when there is one (a session came or went, an
//! agent's state turned), each session the app has unchanged by its name
//! alone. [`StateWatch`] keeps the sessions, applies each change and hands
//! the app the whole state; the panes' ages count on here, so the machine
//! need not send them. Instead of asking for the state every few seconds:
//! one connection, quiet while nothing changes.

use std::io::{BufReader, Read};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::client::{ClientError, Paired, State, state_from};
use crate::live::next_frame;
use crate::watch::{Watching, lock, lost_stream, not_understood, open_stream, stop_stream};

/// The machine sends a comment at least every minute (`live::HEARTBEAT` in
/// imkr's src/live.rs, as on `/api/events`): longer without a word, the
/// connection is gone.
const SILENCE: Duration = Duration::from_secs(150);
/// The longest line of the stream: as much as `ImkrClient::state` reads.
const MAX_LINE: u64 = 4 * 1024 * 1024;

/// The state of a paired machine, watched live.
#[derive(uniffi::Object)]
pub struct StateWatch {
    paired: Paired,
    state: Mutex<Watching>,
    /// The open stream: only [`StateWatch::next`] takes it.
    open: Mutex<Option<BufReader<Box<dyn Read + Send>>>>,
    /// What the machine sent, kept apart from `open` so that
    /// [`StateWatch::current`] never waits for the network.
    known: Mutex<Option<Known>>,
}

/// The state as sent: the machine's own fields, its sessions and the other
/// machines' with theirs.
struct Known {
    top: Map<String, Value>,
    sessions: Vec<Kept>,
    hosts: Vec<Host>,
}

struct Host {
    fields: Map<String, Value>,
    sessions: Vec<Kept>,
}

/// A session as sent, and when: its panes' ages count on from then.
struct Kept {
    session: Value,
    at: Instant,
}

impl std::fmt::Debug for StateWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StateWatch")
            .field("host", &self.paired.host)
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl StateWatch {
    /// Watches the state of the machine of `paired`. Connects at the first
    /// [`StateWatch::next`].
    #[uniffi::constructor]
    pub fn new(paired: Paired) -> Self {
        Self {
            paired,
            state: Mutex::new(Watching::default()),
            open: Mutex::new(None),
            known: Mutex::new(None),
        }
    }

    /// Waits for the next state, connecting first if it has to: the whole
    /// state when connected, then one for each change. `None` after
    /// [`StateWatch::stop`]. An error ends the connection; the next call
    /// connects again. A machine too old to send it answers `Server` with
    /// status 404: ask for the state instead.
    pub fn next(&self) -> Result<Option<State>, ClientError> {
        let mut open = lock(&self.open);
        if lock(&self.state).stopped {
            return Ok(None);
        }
        if open.is_none() {
            let Some(reader) = open_stream(
                &self.paired,
                "/api/state/live",
                SILENCE,
                "the machine's imkr is too old to watch the sessions",
                &self.state,
            )?
            else {
                return Ok(None);
            };
            *open = Some(reader);
        }
        let Some(reader) = open.as_mut() else {
            return Ok(None);
        };
        let state = self.read(reader);
        if state.is_err() {
            *open = None;
            if lost_stream(&self.state) {
                return Ok(None);
            }
        }
        state.map(Some)
    }

    /// The state last sent, its panes' ages counted on to now; `None`
    /// before the first. Asks nothing of the machine.
    pub fn current(&self) -> Option<State> {
        let known = lock(&self.known);
        state_from(known.as_ref()?.aged(Instant::now())).ok()
    }

    /// Ends watching; a waiting or later [`StateWatch::next`] gives `None`.
    pub fn stop(&self) {
        stop_stream(&self.state);
    }
}

impl StateWatch {
    /// The next state on `reader`, with what came applied to what is known.
    fn read(&self, reader: &mut BufReader<Box<dyn Read + Send>>) -> Result<State, ClientError> {
        loop {
            let frame = next_frame(reader, MAX_LINE).map_err(|reason| ClientError::Server {
                status: 200,
                detail: format!("watching the sessions ended: {reason}"),
            })?;
            let whole = match frame.event.as_str() {
                "state" => true,
                "change" => false,
                // What a newer imkr sends besides: not for this app.
                _ => continue,
            };
            let sent: Value = serde_json::from_str(&frame.data).map_err(|_| not_understood(200))?;
            let mut known = lock(&self.known);
            let now = Instant::now();
            let next = if whole {
                Known::whole(sent, now)
            } else {
                known.as_ref().and_then(|before| before.changed(sent, now))
            }
            .ok_or_else(|| not_understood(200))?;
            let state = state_from(next.aged(now))?;
            *known = Some(next);
            return Ok(state);
        }
    }
}

impl Known {
    /// The whole state, as sent at `at`.
    fn whole(sent: Value, at: Instant) -> Option<Self> {
        Self::parts(sent, at, |_, _| None)
    }

    /// What is known changed by `change`, sent at `at`: a session given by
    /// its name alone is the one of that name known; `None` if there is
    /// none, or more than one.
    fn changed(&self, change: Value, at: Instant) -> Option<Self> {
        Self::parts(change, at, |host, name| {
            let known = match host {
                None => &self.sessions,
                Some(host) => {
                    &self
                        .hosts
                        .iter()
                        .find(|h| h.fields["host"] == *host)?
                        .sessions
                }
            };
            let mut named = known.iter().filter(|k| k.session["name"] == name);
            let kept = named.next()?;
            named.next().is_none().then(|| Kept {
                session: kept.session.clone(),
                at: kept.at,
            })
        })
    }

    /// `sent` taken apart; `known(host, name)` gives a session sent by its
    /// name.
    fn parts(
        sent: Value,
        at: Instant,
        known: impl Fn(Option<&Value>, &str) -> Option<Kept>,
    ) -> Option<Self> {
        let Value::Object(mut top) = sent else {
            return None;
        };
        let sessions = |host: Option<&Value>, list: Option<Value>| -> Option<Vec<Kept>> {
            let Some(Value::Array(list)) = list else {
                return Some(Vec::new());
            };
            list.into_iter()
                .map(|session| match session {
                    Value::String(name) => known(host, &name),
                    session @ Value::Object(_) => Some(Kept { session, at }),
                    _ => None,
                })
                .collect()
        };
        let here = sessions(None, top.remove("sessions"))?;
        let hosts = match top.remove("hosts") {
            Some(Value::Array(hosts)) => hosts
                .into_iter()
                .map(|host| {
                    let Value::Object(mut fields) = host else {
                        return None;
                    };
                    let list = fields.remove("sessions");
                    let sessions = sessions(fields.get("host"), list)?;
                    Some(Host { fields, sessions })
                })
                .collect::<Option<Vec<_>>>()?,
            _ => Vec::new(),
        };
        Some(Self {
            top,
            sessions: here,
            hosts,
        })
    }

    /// The state as `/api/state` would give it at `now`.
    fn aged(&self, now: Instant) -> Value {
        let sessions = |kept: &[Kept]| -> Value {
            kept.iter()
                .map(|k| aged(&k.session, now.saturating_duration_since(k.at)))
                .collect::<Vec<_>>()
                .into()
        };
        let mut state = self.top.clone();
        state.insert("sessions".into(), sessions(&self.sessions));
        let hosts: Vec<Value> = self
            .hosts
            .iter()
            .map(|host| {
                let mut fields = host.fields.clone();
                fields.insert("sessions".into(), sessions(&host.sessions));
                Value::Object(fields)
            })
            .collect();
        state.insert("hosts".into(), hosts.into());
        Value::Object(state)
    }
}

/// `session` with its agents' ages (`since`, in seconds) `by` older; a
/// pane without an agent has none.
fn aged(session: &Value, by: Duration) -> Value {
    let mut session = session.clone();
    for list in ["all_panes", "agent_panes"] {
        let Some(panes) = session.get_mut(list).and_then(Value::as_array_mut) else {
            continue;
        };
        for pane in panes {
            let agent = pane["state"]
                .as_str()
                .is_some_and(|state| !state.is_empty());
            if let Some(since) = pane.get("since").and_then(Value::as_u64).filter(|_| agent) {
                pane["since"] = (since + by.as_secs()).into();
            }
        }
    }
    session
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::AgentState;
    use std::io::{BufRead, Write};
    use std::net::TcpListener;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn paired(port: u16) -> Paired {
        Paired {
            token: TOKEN.into(),
            name: "phone".into(),
            machine: "proofbox".into(),
            host: "127.0.0.1".into(),
            port,
            fingerprint: None,
        }
    }

    /// A session as the stream sends it, its agent `since` seconds in `state`.
    fn session(name: &str, state: &str, since: u64) -> Value {
        serde_json::json!({
            "name": name, "panes": 2, "by": "", "keeper": false, "questions": 0,
            "all_panes": [{"pane": 0, "program": "claude", "workspace": 1, "dir": "imkr",
                           "state": state, "since": since, "title": "", "notes": 0},
                          {"pane": 1, "program": "sh", "workspace": 1, "dir": "imkr",
                           "state": "", "since": 0, "title": "", "notes": 0}],
        })
    }

    fn state(here: &[Value], there: &[Value]) -> Value {
        serde_json::json!({
            "machine": "proofbox", "version": "0.21.0", "device": "phone",
            "sessions": here, "hosts": [{"host": "laptop", "sessions": there}],
        })
    }

    /// A machine that answers one watch with `head` and then each event of
    /// `events` when the test sends it, and hands back the request.
    fn machine(
        head: &'static str,
    ) -> (
        u16,
        std::thread::JoinHandle<String>,
        std::sync::mpsc::Sender<Option<String>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (send, events) = std::sync::mpsc::channel::<Option<String>>();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            stream.write_all(head.as_bytes()).unwrap();
            // `None`: the machine goes.
            while let Ok(Some(event)) = events.recv() {
                stream.write_all(event.as_bytes()).unwrap();
            }
            request
        });
        (port, served, send)
    }

    const STREAM: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";

    fn event(kind: &str, data: &Value) -> String {
        format!("event: {kind}\ndata: {data}\n\n")
    }

    /// (machine, session, agent state, since) of every agent's pane.
    fn panes(state: &State) -> Vec<(String, String, Option<AgentState>, u64)> {
        state
            .machines
            .iter()
            .flat_map(|m| {
                m.sessions.iter().flat_map(move |s| {
                    s.panes
                        .iter()
                        .filter(|p| p.agent.is_some())
                        .map(move |p| (m.name.clone(), s.name.clone(), p.agent, p.since))
                })
            })
            .collect()
    }

    fn row(
        machine: &str,
        session: &str,
        agent: AgentState,
        since: u64,
    ) -> (String, String, Option<AgentState>, u64) {
        (machine.into(), session.into(), Some(agent), since)
    }

    #[test]
    fn the_whole_state_then_each_change_with_what_was_kept() {
        let (port, served, send) = machine(STREAM);
        let watch = StateWatch::new(paired(port));
        assert_eq!(watch.current(), None);
        send.send(Some(event(
            "state",
            &state(
                &[session("a", "working", 5), session("b", "idle", 100)],
                &[session("c", "done", 50)],
            ),
        )))
        .unwrap();
        let first = watch.next().unwrap().unwrap();
        assert_eq!(first.machine, "proofbox");
        assert_eq!(first.device.as_deref(), Some("phone"));
        assert_eq!(
            panes(&first),
            [
                row("proofbox", "a", AgentState::Working, 5),
                row("proofbox", "b", AgentState::Idle, 100),
                row("laptop", "c", AgentState::Done, 50),
            ]
        );
        // b turned and a session came; a and c as they were.
        send.send(Some(event(
            "change",
            &state(
                &[
                    "a".into(),
                    session("aa", "working", 0),
                    session("b", "blocked", 0),
                ],
                &["c".into()],
            ),
        )))
        .unwrap();
        let second = watch.next().unwrap().unwrap();
        assert_eq!(
            panes(&second),
            [
                row("proofbox", "a", AgentState::Working, 5),
                row("proofbox", "aa", AgentState::Working, 0),
                row("proofbox", "b", AgentState::Blocked, 0),
                row("laptop", "c", AgentState::Done, 50),
            ]
        );
        send.send(None).unwrap();
        let request = served.join().unwrap();
        assert!(
            request.starts_with("GET /api/state/live HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request.contains(&format!("Authorization: Bearer {TOKEN}\r\n")),
            "{request}"
        );
        // The machine gone: an error, and the state kept for the screen.
        assert!(watch.next().is_err());
        assert_eq!(panes(&watch.current().unwrap()).len(), 4);
    }

    /// The ages count on here: the machine does not send them.
    #[test]
    fn the_ages_count_on_from_when_each_session_came() {
        let start = Instant::now();
        let known = Known::whole(
            state(&[session("a", "working", 5)], &[session("c", "done", 50)]),
            start,
        )
        .unwrap();
        let later = start + Duration::from_secs(30);
        let changed = known
            .changed(
                state(&["a".into(), session("b", "idle", 0)], &["c".into()]),
                later,
            )
            .unwrap();
        let shown = state_from(changed.aged(later + Duration::from_secs(10))).unwrap();
        // A shell has no age to count on, as `/api/state` gives it.
        let shells = shown
            .machines
            .iter()
            .flat_map(|m| &m.sessions)
            .flat_map(|s| &s.panes);
        assert!(shells.filter(|p| p.agent.is_none()).all(|p| p.since == 0));
        assert_eq!(
            panes(&shown),
            [
                row("proofbox", "a", AgentState::Working, 45),
                row("proofbox", "b", AgentState::Idle, 10),
                row("laptop", "c", AgentState::Done, 90),
            ]
        );
    }

    /// A name the app does not know, or knows twice, says nothing: the
    /// change is not understood, and the next call connects anew.
    #[test]
    fn a_name_it_does_not_know_is_not_understood() {
        let known = Known::whole(
            state(&[session("a", "idle", 1), session("a", "idle", 1)], &[]),
            Instant::now(),
        )
        .unwrap();
        let unknown = state(&["b".into()], &[]);
        assert!(known.changed(unknown, Instant::now()).is_none());
        let twice = state(&["a".into()], &[]);
        assert!(known.changed(twice, Instant::now()).is_none());
        let elsewhere = state(&[], &["a".into()]);
        assert!(known.changed(elsewhere, Instant::now()).is_none());
    }

    #[test]
    fn an_older_machine_says_so_and_a_forgotten_device_is_not_paired() {
        let (port, served, send) = machine("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        send.send(None).unwrap();
        match StateWatch::new(paired(port)).next() {
            Err(ClientError::Server {
                status: 404,
                detail,
            }) => {
                assert!(detail.contains("too old"), "{detail}");
            }
            other => panic!("{other:?}"),
        }
        served.join().unwrap();
        let (port, served, send) =
            machine("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
        send.send(None).unwrap();
        assert!(matches!(
            StateWatch::new(paired(port)).next(),
            Err(ClientError::NotPaired)
        ));
        served.join().unwrap();
    }

    #[test]
    fn stop_ends_a_waiting_next() {
        let (port, served, send) = machine(STREAM);
        let watch = std::sync::Arc::new(StateWatch::new(paired(port)));
        send.send(Some(event("state", &state(&[], &[])))).unwrap();
        assert!(watch.next().unwrap().is_some());
        let waiting = {
            let watch = watch.clone();
            std::thread::spawn(move || watch.next())
        };
        std::thread::sleep(Duration::from_millis(100));
        watch.stop();
        assert_eq!(waiting.join().unwrap().unwrap(), None);
        assert_eq!(watch.next().unwrap(), None);
        send.send(None).unwrap();
        served.join().unwrap();
    }
}
