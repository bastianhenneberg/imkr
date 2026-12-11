//! Listening live: the connection an app keeps open to `imkr remote`
//! (`GET /api/events`, Server-Sent Events) to get each notification the
//! moment it happens, with no push distributor on the phone. The same for
//! Android, where a foreground service keeps it in the background, and the
//! Apple app, which can keep it while open.
//!
//! [`Listener::next`] blocks until something happens and does the
//! reconnecting itself: after a lost connection it waits (backing off up to
//! [`MAX_BACKOFF`]) and comes back with the id of the last event it got,
//! so the machine sends what was missed, once. The app keeps that id
//! between starts and passes it to [`Listener::new`].

use std::fmt::Write as _;
use std::io::{BufRead, Read};
use std::net::{Shutdown, TcpStream};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::client::{ClientError, Paired, endpoint, reason};
use crate::http::{self, Failure};
use crate::notice::{Notice, NoticeKind, notice_from};

/// How often the machine says it is there (`HEARTBEAT` in imkr's
/// `src/live.rs`); after [`SILENCE`] without a word the connection counts
/// as dead: the machine restarted, or the way to it is gone.
const HEARTBEAT: Duration = Duration::from_secs(60);
const SILENCE: Duration = Duration::from_secs(HEARTBEAT.as_secs() * 5 / 2);
const CONNECT: Duration = Duration::from_secs(10);
/// The first wait after a lost connection, doubled each time up to
/// [`MAX_BACKOFF`]. A connection that held for a [`HEARTBEAT`] starts over.
const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// The longest line read from the stream: a notice is far below.
const MAX_LINE: u64 = 8 * 1024;

/// Why listening ended: what trying again does not mend.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum LiveError {
    /// The machine does not know this device's token (any more).
    #[error("This device is not paired with the machine (any more): pair it again.")]
    NotPaired,
    /// What answered did not show the certificate of the pairing.
    #[error(
        "{host} is not the machine this device was paired with: it did not show the certificate \
         from the pairing."
    )]
    WrongCertificate { host: String },
    /// A pairing from before TLS, and the address is outside the VPN.
    #[error("{host} is outside this device and a VPN: without one the app does not connect.")]
    NotInVpn { host: String },
    /// [`Listener::stop`] was called.
    #[error("Stopped listening to the machine.")]
    Stopped,
}

impl From<ClientError> for Retry {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::NotPaired => Retry::Never(LiveError::NotPaired),
            ClientError::WrongCertificate { host } => {
                Retry::Never(LiveError::WrongCertificate { host })
            }
            ClientError::NotInVpn { host } => Retry::Never(LiveError::NotInVpn { host }),
            other => Retry::Later(other.to_string()),
        }
    }
}

/// What happened on the live connection.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LiveEvent {
    /// Connected: the machine sends from the event `at` on.
    Connected { at: u64 },
    /// A notification; its `id` is the one to come back with.
    Notified { notice: Notice },
    /// The connection is gone; the next call tries again in `retry_in_ms`
    /// (sooner after [`Listener::retry_now`]).
    Lost { reason: String, retry_in_ms: u64 },
}

/// The live connection to one paired machine.
#[derive(uniffi::Object)]
pub struct Listener {
    host: String,
    port: u16,
    token: String,
    fingerprint: Option<String>,
    kinds: Vec<NoticeKind>,
    state: Mutex<Waiting>,
    wake: Condvar,
    /// What is being read: only [`Listener::next`] takes it.
    open: Mutex<Option<Open>>,
}

struct Waiting {
    /// The last event got, to come back with.
    after: Option<u64>,
    /// Lost connections in a row.
    lost: u32,
    /// When the next try may start.
    retry_at: Option<Instant>,
    stopped: bool,
    /// The open connection's socket, for [`Listener::stop`].
    socket: Option<TcpStream>,
}

struct Open {
    reader: std::io::BufReader<Box<dyn Read + Send>>,
    since: Instant,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl Listener {
    /// Listens to `paired` for `kinds` (a test from `imkr push test` always
    /// comes), from after the event `after` on, or from now without one.
    #[uniffi::constructor]
    pub fn new(paired: Paired, kinds: Vec<NoticeKind>, after: Option<u64>) -> Self {
        Self {
            host: paired.host,
            port: paired.port,
            token: paired.token,
            fingerprint: paired.fingerprint,
            kinds,
            state: Mutex::new(Waiting {
                after,
                lost: 0,
                retry_at: None,
                stopped: false,
                socket: None,
            }),
            wake: Condvar::new(),
            open: Mutex::new(None),
        }
    }

    /// Waits for what happens next, connecting when it has to. An error
    /// is what trying again does not mend: the device is no longer paired
    /// (`NotPaired`), the machine shows another certificate, the address
    /// left the VPN, or [`Listener::stop`] was called (`Stopped`).
    pub fn next(&self) -> Result<LiveEvent, LiveError> {
        let mut open = lock(&self.open);
        if let Some(connection) = open.as_mut() {
            return match self.read(connection) {
                Ok(notice) => Ok(LiveEvent::Notified { notice }),
                Err(reason) => {
                    let since = connection.since;
                    *open = None;
                    if lock(&self.state).stopped {
                        return Err(LiveError::Stopped);
                    }
                    Ok(self.lost(reason, Some(since)))
                }
            };
        }
        self.wait_to_retry()?;
        match self.connect() {
            Ok((connection, at)) => {
                *open = Some(connection);
                Ok(LiveEvent::Connected { at })
            }
            Err(Retry::Later(reason)) => Ok(self.lost(reason, None)),
            Err(Retry::Never(error)) => Err(error),
        }
    }

    /// The network changed or came back: the next try starts now.
    pub fn retry_now(&self) {
        let mut state = lock(&self.state);
        state.retry_at = None;
        state.lost = 0;
        self.wake.notify_all();
    }

    /// Ends the connection; a waiting or later [`Listener::next`] gives
    /// `Stopped`.
    pub fn stop(&self) {
        let mut state = lock(&self.state);
        state.stopped = true;
        if let Some(socket) = state.socket.take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.wake.notify_all();
    }
}

/// Why a try failed.
enum Retry {
    Later(String),
    Never(LiveError),
}

impl Listener {
    /// Sleeps until the next try is due, `retry_now` or `stop`.
    fn wait_to_retry(&self) -> Result<(), LiveError> {
        let mut state = lock(&self.state);
        loop {
            if state.stopped {
                return Err(LiveError::Stopped);
            }
            let Some(at) = state.retry_at else {
                return Ok(());
            };
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.retry_at = None;
                return Ok(());
            }
            state = self
                .wake
                .wait_timeout(state, left)
                .map_or_else(|e| e.into_inner().0, |(s, _)| s);
        }
    }

    /// Notes a lost connection (open since `since`) and when to try again.
    fn lost(&self, reason: String, since: Option<Instant>) -> LiveEvent {
        let mut state = lock(&self.state);
        state.socket = None;
        if since.is_some_and(|s| s.elapsed() >= HEARTBEAT) {
            state.lost = 0;
        }
        let wait = backoff(state.lost, jitter());
        state.lost = state.lost.saturating_add(1);
        state.retry_at = Some(Instant::now() + wait);
        LiveEvent::Lost {
            reason,
            retry_in_ms: u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
        }
    }

    fn connect(&self) -> Result<(Open, u64), Retry> {
        let at = endpoint(&self.host, self.port, self.fingerprint.as_deref())?;
        let after = lock(&self.state).after;
        let on = self
            .kinds
            .iter()
            .map(|k| k.name())
            .collect::<Vec<_>>()
            .join(",");
        let mut head = format!(
            "GET /api/events?on={on} HTTP/1.1\r\nHost: {}\r\nAccept: text/event-stream\r\n\
             Authorization: Bearer {}\r\n",
            at.addr, self.token
        );
        if let Some(after) = after {
            let _ = write!(head, "Last-Event-ID: {after}\r\n");
        }
        head.push_str("\r\n");
        let opened = http::open(at.addr, at.transport, CONNECT, SILENCE, head.as_bytes()).map_err(
            |failure| match failure {
                Failure::Io(e) => Retry::Later(reason(&e)),
                Failure::WrongCertificate => Retry::Never(LiveError::WrongCertificate {
                    host: self.host.clone(),
                }),
                Failure::TooLarge { .. } | Failure::NotUnderstood { .. } => {
                    Retry::Later("an answer this app does not understand".to_owned())
                }
            },
        )?;
        match opened.status {
            200 => {}
            401 => return Err(Retry::Never(LiveError::NotPaired)),
            // An imkr from before the live connection: until it is updated.
            404 => {
                return Err(Retry::Later(
                    "the machine's imkr is too old to listen".into(),
                ));
            }
            status => return Err(Retry::Later(format!("the machine answered {status}"))),
        }
        let socket = opened
            .socket
            .try_clone()
            .map_err(|e| Retry::Later(reason(&e)))?;
        {
            let mut state = lock(&self.state);
            if state.stopped {
                let _ = socket.shutdown(Shutdown::Both);
                return Err(Retry::Never(LiveError::Stopped));
            }
            state.socket = Some(socket);
        }
        let mut open = Open {
            reader: opened.reader,
            since: Instant::now(),
        };
        // The first word is `ready`, with where the stream starts.
        match next_frame(&mut open.reader, MAX_LINE) {
            Ok(frame) if frame.event == "ready" => {
                let at = frame.id.or(after).unwrap_or_default();
                lock(&self.state).after = Some(at);
                Ok((open, at))
            }
            Ok(_) => Err(Retry::Later(
                "an answer this app does not understand".into(),
            )),
            Err(e) => Err(Retry::Later(e)),
        }
    }

    /// The next notice on `open`, past heartbeats and what this app does
    /// not read; `Err` with why when the connection ends.
    fn read(&self, open: &mut Open) -> Result<Notice, String> {
        loop {
            let frame = next_frame(&mut open.reader, MAX_LINE)?;
            if frame.event != "notice" {
                continue;
            }
            let Some(id) = frame.id else { continue };
            // Past it either way: a notice from a newer imkr is not asked again.
            lock(&self.state).after = Some(id);
            if let Ok(mut notice) = notice_from(&frame.data) {
                notice.id = Some(id);
                return Ok(notice);
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How long to wait after `lost` connections lost in a row, `jitter`
/// (0..1) spreading phones that lost the same machine.
fn backoff(lost: u32, jitter: f64) -> Duration {
    let wait = FIRST_BACKOFF.saturating_mul(1 << lost.min(16));
    let wait = wait.min(MAX_BACKOFF);
    wait.mul_f64(0.8 + 0.4 * jitter.clamp(0.0, 1.0))
}

/// A number in 0..1 that differs between phones and tries.
fn jitter() -> f64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    f64::from(nanos % 1000) / 1000.0
}

/// One Server-Sent Event.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Frame {
    pub id: Option<u64>,
    pub event: String,
    pub data: String,
}

/// Reads the next event, no line longer than `max_line`; comment lines
/// (the heartbeat) are skipped.
pub(crate) fn next_frame(reader: &mut impl BufRead, max_line: u64) -> Result<Frame, String> {
    let mut frame = Frame::default();
    let mut any = false;
    loop {
        let mut line = String::new();
        match reader.by_ref().take(max_line).read_line(&mut line) {
            Ok(0) => return Err("the machine closed the connection".into()),
            Ok(_) if !line.ends_with('\n') => return Err("a line too long".into()),
            Ok(_) => {}
            Err(e) => return Err(reason(&e)),
        }
        let line = line.trim_end_matches(['\n', '\r']);
        if line.is_empty() {
            if any {
                return Ok(frame);
            }
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        any = true;
        match field {
            "id" => frame.id = value.parse().ok(),
            "event" => value.clone_into(&mut frame.event),
            "data" => {
                if !frame.data.is_empty() {
                    frame.data.push('\n');
                }
                frame.data.push_str(value);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;

    #[test]
    fn frames_are_read_past_heartbeats() {
        let text =
            ":\n\nid: 7\nevent: ready\ndata: {}\n\n:\n\nid: 9\nevent: notice\ndata: {\"a\":1}\n\n";
        let mut reader = std::io::BufReader::new(text.as_bytes());
        assert_eq!(
            next_frame(&mut reader, MAX_LINE).unwrap(),
            Frame {
                id: Some(7),
                event: "ready".into(),
                data: "{}".into()
            }
        );
        assert_eq!(next_frame(&mut reader, MAX_LINE).unwrap().id, Some(9));
        assert!(next_frame(&mut reader, MAX_LINE).is_err());
    }

    #[test]
    fn the_wait_doubles_up_to_five_minutes() {
        let waits: Vec<u64> = (0..12).map(|n| backoff(n, 0.5).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300, 300]);
        assert_eq!(backoff(0, 0.0), Duration::from_millis(800));
        assert_eq!(backoff(40, 1.0), Duration::from_secs(360));
    }

    /// A machine that answers each connection with `answers`' next one,
    /// and tells what was asked.
    fn machine(answers: Vec<String>) -> (u16, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (told, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = String::new();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    head.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                told.send(head).unwrap();
                stream.write_all(answer.as_bytes()).unwrap();
                // Held open a little, as a machine does, then gone.
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        (port, asked)
    }

    fn paired(port: u16) -> Paired {
        Paired {
            token: "secret-token".into(),
            name: "phone".into(),
            machine: "workstation".into(),
            host: "127.0.0.1".into(),
            port,
            fingerprint: None,
        }
    }

    const STREAM: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";

    fn notice(id: u64, pane: u64) -> String {
        format!(
            "id: {id}\nevent: notice\ndata: {{\"v\":1,\"kind\":\"blocked\",\"machine\":\"workstation\",\
             \"session\":\"php\",\"pane\":{pane},\"agent\":\"claude\",\"text\":\"needs you\",\"id\":{id}}}\n\n"
        )
    }

    #[test]
    fn it_gets_notices_and_comes_back_after_the_last_one() {
        let first = format!(
            "{STREAM}id: 5\nevent: ready\ndata: {{}}\n\n:\n\n{}",
            notice(6, 2)
        );
        let second = format!(
            "{STREAM}id: 6\nevent: ready\ndata: {{}}\n\n{}",
            notice(8, 3)
        );
        let (port, asked) = machine(vec![first, second]);
        let listener = Listener::new(
            paired(port),
            vec![NoticeKind::Waiting, NoticeKind::Done],
            None,
        );
        assert_eq!(listener.next().unwrap(), LiveEvent::Connected { at: 5 });
        let head = asked.recv().unwrap();
        assert!(
            head.starts_with("GET /api/events?on=blocked,done HTTP/1.1"),
            "{head}"
        );
        assert!(
            head.contains("Authorization: Bearer secret-token"),
            "{head}"
        );
        assert!(!head.contains("Last-Event-ID"), "{head}");
        let LiveEvent::Notified { notice } = listener.next().unwrap() else {
            panic!("a notice");
        };
        assert_eq!(
            (notice.id, notice.pane, notice.kind),
            (Some(6), 2, NoticeKind::Waiting)
        );
        // The machine goes: lost, and back after the first wait, at 6.
        let LiveEvent::Lost { retry_in_ms, .. } = listener.next().unwrap() else {
            panic!("lost");
        };
        assert!((800..=1200).contains(&retry_in_ms), "{retry_in_ms}");
        assert_eq!(listener.next().unwrap(), LiveEvent::Connected { at: 6 });
        assert!(asked.recv().unwrap().contains("Last-Event-ID: 6\r\n"));
        let LiveEvent::Notified { notice } = listener.next().unwrap() else {
            panic!("a notice");
        };
        assert_eq!(notice.id, Some(8));
    }

    #[test]
    fn lost_before_any_notice_it_comes_back_where_it_started() {
        let ready = format!("{STREAM}id: 5\nevent: ready\ndata: {{}}\n\n");
        let (port, asked) = machine(vec![ready.clone(), ready]);
        let listener = Listener::new(paired(port), vec![NoticeKind::Waiting], None);
        assert_eq!(listener.next().unwrap(), LiveEvent::Connected { at: 5 });
        assert!(!asked.recv().unwrap().contains("Last-Event-ID"));
        assert!(matches!(listener.next(), Ok(LiveEvent::Lost { .. })));
        assert_eq!(listener.next().unwrap(), LiveEvent::Connected { at: 5 });
        // An event at the machine meanwhile would be after 5: it is asked for.
        assert!(asked.recv().unwrap().contains("Last-Event-ID: 5\r\n"));
    }

    #[test]
    fn a_forgotten_device_ends_it_and_stop_ends_a_wait() {
        let (port, _asked) = machine(vec![
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n".into(),
        ]);
        let listener = Listener::new(paired(port), vec![NoticeKind::Waiting], Some(3));
        assert_eq!(listener.next(), Err(LiveError::NotPaired));

        // Nothing listens: lost, and the wait before the next try ends with stop.
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let nothing = free.local_addr().unwrap().port();
        drop(free);
        let listener = Arc::new(Listener::new(paired(nothing), vec![], None));
        assert!(matches!(listener.next(), Ok(LiveEvent::Lost { .. })));
        assert!(matches!(listener.next(), Ok(LiveEvent::Lost { .. })));
        let closer = listener.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            closer.stop();
        });
        assert_eq!(listener.next(), Err(LiveError::Stopped));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn stop_ends_an_open_connection() {
        let open = format!("{STREAM}id: 1\nevent: ready\ndata: {{}}\n\n");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(open.as_bytes()).unwrap();
            std::thread::sleep(Duration::from_secs(30));
        });
        let live = Arc::new(Listener::new(paired(port), vec![], None));
        assert_eq!(live.next().unwrap(), LiveEvent::Connected { at: 1 });
        let closer = live.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            closer.stop();
        });
        let started = Instant::now();
        assert_eq!(live.next(), Err(LiveError::Stopped));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
