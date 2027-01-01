//! Tells the Wabe (the machine's own record of agent sessions, time and
//! tokens) when an agent starts and ends in a pane: with the pane's address,
//! who started the imkr session and the account imkr started it in. The
//! Wabe sees the agent's process and transcript itself; what it cannot see
//! is which pane it runs in and for whom. Its protocol: `session.report` in
//! the Wabe's `docs/protocol.md`, protocol 2 only: a Wabe before 0.8 speaks
//! only protocol 1 and gets nothing, see `warn_old_wabe`.
//!
//! Never in the way: the server hands each report to a thread of its own
//! through a bounded queue and never waits, but for `LAST_FLUSH` at most
//! when it ends. The thread gives each report `LIMIT` (an end `END_LIMIT`)
//! for connecting, the handshake, sending and the answer together, and
//! gives up after that. Without a Wabe (no socket, no service) reports
//! go nowhere, silently.
//!
//! A start the Wabe did not take is kept and sent again, see `Waiting`: it
//! refuses imkr while the server still runs below the agent that called
//! `imkr spawn`, and until a person has entered imkr there.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::{Duration, Instant};

use crate::platform::timeout_set;
use serde::Serialize;

pub mod install;

/// The most one report may take, from connecting to the answer.
pub const LIMIT: Duration = Duration::from_millis(200);

/// The same for an end, which is sent only once: on a busy machine the
/// Wabe's handshake alone can take longer than `LIMIT`.
const END_LIMIT: Duration = Duration::from_secs(1);

/// Reports waiting for the thread; more are dropped.
const QUEUE: usize = 256;

/// A connection idle this long is made anew before the next report: the
/// Wabe closes one after 60 s without a request.
const IDLE: Duration = Duration::from_secs(30);

/// How long a start the Wabe did not take waits before it is sent again.
/// Each round in which it takes none doubles the pause, up to `LONGEST`.
const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);

/// The Wabe's socket: `$XDG_RUNTIME_DIR/wabe/wabe.sock`, `None` without a
/// runtime folder.
pub fn socket() -> Option<PathBuf> {
    // Unit tests build servers in this process's world, the caller's:
    // they must never reach its Wabe.
    if cfg!(test) {
        return None;
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty())?;
    Some(PathBuf::from(runtime).join("wabe").join("wabe.sock"))
}

/// What happened to the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Event {
    #[default]
    Start,
    Active,
    End,
}

/// One `session.report`, with the names of protocol 2.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub event: Event,
    /// `claude` or `codex`.
    pub tool: String,
    /// The agent's own session id, once its hook told it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_session: Option<String>,
    /// The agent's process. Only while it runs: the Wabe checks that it
    /// lives and has imkr among its ancestors.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// When it started, field 22 of `/proc/<pid>/stat`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proc_start: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// `claude@machine:session/3`.
    pub imkr_address: String,
    /// Who started this imkr session, e.g. its keeper.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imkr_principal: Option<String>,
    /// The account imkr started the agent in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    /// Where the terminals attached to the imkr session are, see
    /// `client_host`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imkr_clients: Option<Vec<String>>,
}

/// The protocol imkr speaks: 2, with English names (Wabe 0.8 and later).
pub const PROTOCOL: u64 = 2;

/// A client on this machine, not over ssh.
pub const LOCAL: &str = "local";

/// Where an attached terminal is: the machine it switched over from
/// (`origin`), else the host it came in from over ssh (`SSH_CLIENT` of the
/// client process), else `LOCAL`.
pub fn client_host(origin: Option<&str>, ssh_client: Option<&str>) -> String {
    origin
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .or_else(|| ssh_client.and_then(ssh_host))
        .unwrap_or_else(|| LOCAL.to_owned())
}

/// The address in `SSH_CLIENT` (`ip port port`), if it is one.
pub fn ssh_host(ssh_client: &str) -> Option<String> {
    let host = ssh_client.split_whitespace().next()?;
    (host.len() <= 64
        && host
            .chars()
            .all(|c| c.is_ascii_hexdigit() || ".:".contains(c)))
    .then(|| host.to_owned())
}

impl Report {
    /// The request line for `id`, ended by `\n`.
    pub fn line(&self, id: u64) -> String {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(map) = value.as_object_mut() {
            map.insert("id".into(), id.into());
            map.insert("op".into(), "session.report".into());
        }
        format!("{value}\n")
    }
}

/// The handshake line imkr opens each connection with.
pub fn hello() -> String {
    format!(
        "{}\n",
        serde_json::json!({
            "wabe": PROTOCOL,
            "program": "imkr",
            "version": env!("CARGO_PKG_VERSION"),
        })
    )
}

/// The most the server waits for reports still queued before it becomes
/// another binary (`upgrade`), while its clients look on.
pub const FLUSH: Duration = Duration::from_millis(500);

/// The same when it ends, with nobody left to wait: long enough for the last
/// agent's end (`END_LIMIT`) and a report or two before it.
pub const LAST_FLUSH: Duration = Duration::from_millis(1500);

/// What the thread is handed: a report, or a call to say when all before
/// it are done.
enum Item {
    Report(Report),
    Flush(std::sync::mpsc::Sender<()>),
}

/// Hands reports to the thread that sends them.
pub struct Reporter {
    queue: SyncSender<Item>,
}

impl Reporter {
    /// Starts the thread that reports to the Wabe at `socket`.
    pub fn start(socket: Option<PathBuf>) -> Self {
        let (queue, reports) = std::sync::mpsc::sync_channel(QUEUE);
        let _ = std::thread::Builder::new()
            .name("wabe".into())
            .spawn(move || run(socket, &reports));
        Self { queue }
    }

    /// Queues `report`; drops it when the queue is full or the thread is
    /// gone. Never waits.
    pub fn send(&self, report: Report) {
        match self.queue.try_send(Item::Report(report)) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => warn_once(
                &FULL,
                "imkr: the Wabe takes no reports, some are dropped".into(),
            ),
        }
    }

    /// Waits until the reports queued so far are sent or given up, at most
    /// `limit`: before the server ends, which would drop them.
    pub fn flush(&self, limit: Duration) {
        let (done, wait) = std::sync::mpsc::channel();
        if self.queue.try_send(Item::Flush(done)).is_ok() {
            let _ = wait.recv_timeout(limit);
        }
    }
}

static FULL: std::sync::Once = std::sync::Once::new();
static REFUSED: std::sync::Once = std::sync::Once::new();
static OLD: std::sync::Once = std::sync::Once::new();

fn warn_once(once: &std::sync::Once, text: String) {
    once.call_once(|| eprintln!("{text}"));
}

/// A connection to the Wabe, with when it was last used.
struct Connection {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    used: Instant,
}

fn run(socket: Option<PathBuf>, items: &Receiver<Item>) {
    let mut wabe = socket.map(Wabe::at);
    let mut waiting = Waiting::default();
    loop {
        let item = match waiting.due {
            None => items.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(due) => items.recv_timeout(due.saturating_duration_since(Instant::now())),
        };
        match (item, &mut wabe) {
            (Ok(Item::Report(report)), Some(wabe)) => waiting.report(wabe, report),
            (Err(RecvTimeoutError::Timeout), Some(wabe)) => waiting.send_again(wabe),
            (Ok(Item::Flush(done)), _) => {
                let _ = done.send(());
            }
            (Err(RecvTimeoutError::Disconnected), _) => return,
            (_, None) => {}
        }
    }
}

/// What became of a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Taken,
    Refused,
    /// No Wabe, or no answer in time: it may have the report all the same.
    Unanswered,
}

/// The Wabe at `path`, with the connection to it while there is one.
struct Wabe {
    path: PathBuf,
    connection: Option<Connection>,
    id: u64,
}

impl Wabe {
    fn at(path: PathBuf) -> Self {
        Self {
            path,
            connection: None,
            id: 0,
        }
    }

    /// Sends `report` once, within `LIMIT`, an end within `END_LIMIT`.
    fn send(&mut self, report: &Report) -> Outcome {
        let limit = match report.event {
            Event::End => END_LIMIT,
            Event::Start | Event::Active => LIMIT,
        };
        let deadline = Instant::now() + limit;
        let usable = self.connection.take().filter(|c| c.used.elapsed() <= IDLE);
        let Some(mut conn) = usable.or_else(|| open(&self.path, deadline).ok()) else {
            return Outcome::Unanswered;
        };
        self.id += 1;
        let Ok(answer) = exchange(&mut conn, &report.line(self.id), deadline) else {
            return Outcome::Unanswered;
        };
        conn.used = Instant::now();
        self.connection = Some(conn);
        let answer: serde_json::Value = serde_json::from_str(&answer).unwrap_or_default();
        if answer.get("ok").is_some() {
            return Outcome::Taken;
        }
        if answer["error"]["code"] == "field" {
            warn_untrusted();
        }
        Outcome::Refused
    }
}

fn warn_untrusted() {
    warn_once(
        &REFUSED,
        format!(
            "imkr: the Wabe does not trust this imkr yet, its agents are reported again until \
             it does. Unless imkr is entered there already, in a terminal: {}",
            reporter_command("wabe")
        ),
    );
}

/// The command with which a person lets the Wabe `wabe` take this imkr's
/// reports. imkr only ever shows it.
fn reporter_command(wabe: &str) -> String {
    let exe = crate::protocol::own_exe()
        .map_or_else(|_| "<path of imkr>".into(), |p| p.display().to_string());
    format!("{wabe} reporter add imkr --exe {exe}")
}

/// A start the Wabe did not take, and where the terminals are, told after it.
struct Untold {
    start: Report,
    clients: Option<Report>,
}

/// The starts the Wabe did not take, the latest of each pane by its address,
/// sent again until it takes them.
///
/// Only starts: the Wabe dates a report by its arrival. A late start leaves
/// the times of a process it knows alone; a Codex session it closed as idle
/// it opens again, and rightly, as its process runs. A late end would stretch
/// a session that is over. So an end is sent once, and takes back the start
/// of its pane that still waits.
#[derive(Default)]
struct Waiting {
    starts: BTreeMap<String, Untold>,
    pause: Duration,
    /// When to send them again; `None` while none waits.
    due: Option<Instant>,
}

impl Waiting {
    /// Sends a new `report`, and keeps it if it is a start not taken.
    fn report(&mut self, wabe: &mut Wabe, report: Report) {
        let pane = report.imkr_address.clone();
        if report.event == Event::Active {
            match self.starts.get_mut(&pane) {
                Some(untold) => untold.clients = Some(report),
                None => {
                    wabe.send(&report);
                }
            }
            return;
        }
        self.starts.remove(&pane);
        let outcome = wabe.send(&report);
        if outcome != Outcome::Taken && report.event == Event::Start && still_runs(&report) {
            let untold = Untold {
                start: report,
                clients: None,
            };
            self.starts.insert(pane, untold);
            self.wait(FIRST);
        } else if outcome == Outcome::Taken {
            // It takes reports now: the others need not wait for their turn.
            self.wait(Duration::ZERO);
        } else if self.starts.is_empty() {
            self.due = None;
        }
    }

    /// Sends every start that still waits once more, if its agent still
    /// runs: without its process, a start would open the session again.
    fn send_again(&mut self, wabe: &mut Wabe) {
        let mut any_taken = false;
        let mut answers = true;
        for (pane, untold) in std::mem::take(&mut self.starts) {
            if !still_runs(&untold.start) {
                continue;
            }
            // A Wabe that does not answer costs `LIMIT` once, not per pane.
            let outcome = if answers {
                wabe.send(&untold.start)
            } else {
                Outcome::Unanswered
            };
            answers = outcome != Outcome::Unanswered;
            if outcome != Outcome::Taken {
                self.starts.insert(pane, untold);
                continue;
            }
            any_taken = true;
            if let Some(clients) = untold.clients {
                wabe.send(&clients);
            }
        }
        let pause = if any_taken { FIRST } else { self.pause * 2 };
        self.wait(pause.clamp(FIRST, LONGEST));
    }

    fn wait(&mut self, pause: Duration) {
        self.pause = pause;
        self.due = (!self.starts.is_empty()).then(|| Instant::now() + pause);
    }
}

/// Whether the process a start names is still the one it named.
fn still_runs(start: &Report) -> bool {
    start
        .pid
        .is_some_and(|pid| crate::platform::started_at(pid) == start.proc_start)
}

/// Connects and shakes hands before `deadline`.
fn open(path: &std::path::Path, deadline: Instant) -> std::io::Result<Connection> {
    greet(path, deadline).map(|(conn, _)| conn)
}

/// The same with the version the running service gives, if imkr can read it.
/// The `wabe` on disk can be a newer one than the service still runs.
fn greet(
    path: &std::path::Path,
    deadline: Instant,
) -> std::io::Result<(Connection, Option<Version>)> {
    let stream = crate::platform::connect_until(path, deadline)?;
    let reader = BufReader::new(stream.try_clone()?);
    let mut conn = Connection {
        stream,
        reader,
        used: Instant::now(),
    };
    let answer = exchange(&mut conn, &hello(), deadline)?;
    let answer: serde_json::Value =
        serde_json::from_str(&answer).map_err(|_| std::io::Error::other("no Wabe handshake"))?;
    if answer["wabe"] != PROTOCOL || answer.get("daemon").is_none() {
        warn_old_wabe();
        return Err(std::io::Error::other("no Wabe handshake"));
    }
    let version = answer["daemon"].as_str().and_then(Version::parse);
    Ok((conn, version))
}

/// A Wabe answered, but not with protocol 2: one before 0.8 refuses its
/// hello. imkr does not fall back to protocol 1, which the Wabe drops.
fn warn_old_wabe() {
    warn_once(
        &OLD,
        "imkr: the Wabe speaks only protocol 1, imkr needs Wabe 0.8 or later; \
         until then its agents are not reported"
            .into(),
    );
}

/// Writes `line` and reads one line back, both before `deadline`.
fn exchange(conn: &mut Connection, line: &str, deadline: Instant) -> std::io::Result<String> {
    timeout_set(conn.stream.set_write_timeout(Some(left(deadline)?)))?;
    conn.stream.write_all(line.as_bytes())?;
    answer(conn, deadline)
}

/// The time until `deadline`, an error once it is over.
fn left(deadline: Instant) -> std::io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| std::io::ErrorKind::TimedOut.into())
}

/// Reads one line before `deadline`.
fn answer(conn: &mut Connection, deadline: Instant) -> std::io::Result<String> {
    let mut answer = String::new();
    // A Wabe that answers byte by byte gets no more time than one that
    // answers at once: each read waits at most what is left.
    loop {
        timeout_set(conn.stream.set_read_timeout(Some(left(deadline)?)))?;
        let buffer = conn.reader.fill_buf()?;
        if buffer.is_empty() {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let (taken, done) = match buffer.iter().position(|&b| b == b'\n') {
            Some(at) => (at + 1, true),
            None => (buffer.len(), false),
        };
        answer.push_str(&String::from_utf8_lossy(&buffer[..taken]));
        conn.reader.consume(taken);
        if done {
            return Ok(answer);
        }
        if answer.len() > 64 * 1024 {
            return Err(std::io::Error::other("answer too long"));
        }
    }
}

/// Asked again once without a session id after this: the Wabe finds the
/// session itself from the agent's process once the agent wrote its pid
/// file, which it has not right after the start.
pub const AGAIN: Duration = Duration::from_secs(3);

/// The agent a pane shows now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Now {
    pub tool: String,
    pub pid: u32,
    /// The session id the pane's hook last reported.
    pub session: Option<String>,
    /// How many hook reports named a session in the pane so far.
    pub reports: u64,
}

/// What to tell the Wabe about a pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Start {
        tool: String,
        pid: u32,
        session: Option<String>,
    },
    End {
        tool: String,
        session: String,
    },
}

/// The agent last reported for a pane.
struct Known {
    tool: String,
    pid: u32,
    session: Option<String>,
    /// `Now::reports` when last looked at.
    reports: u64,
    /// Its agent said its session ended: the end the Wabe hears from imkr
    /// when the process is gone. An agent killed or crashed says nothing,
    /// and nothing is reported: an end from imkr counts as a clean one, the
    /// Wabe tells the others by the process itself.
    closed: bool,
    since: Instant,
    again: bool,
}

/// Which agent was reported in which pane, so that only a change is.
#[derive(Default)]
pub struct Tracker {
    known: std::collections::HashMap<crate::layout::PaneId, Known>,
    /// The session last ended in a pane, with `Now::reports` then: a pane
    /// keeps the id its hook last reported, and the next agent there has not
    /// reported its own yet. The same id reported again is the next agent's,
    /// e.g. after `claude --resume`.
    ended: std::collections::HashMap<crate::layout::PaneId, (String, u64)>,
}

impl Tracker {
    /// The agents reported with their session id: pane, tool and id.
    pub fn sessions(&self) -> Vec<(crate::layout::PaneId, String, String)> {
        let mut all: Vec<_> = self
            .known
            .iter()
            .filter_map(|(pane, k)| Some((*pane, k.tool.clone(), k.session.clone()?)))
            .collect();
        all.sort_unstable();
        all
    }

    /// The agent in `pane` said that its `session` ended (its `SessionEnd`
    /// hook). It is told as ended once it has left the pane.
    pub fn said_end(&mut self, pane: crate::layout::PaneId, session: &str) {
        if let Some(k) = self.known.get_mut(&pane)
            && k.session.as_deref() == Some(session)
        {
            k.closed = true;
        }
    }

    /// What changed since the last call, given every pane there is with
    /// the agent it shows `now`, if any, at `at`: ends first.
    pub fn update(
        &mut self,
        now: &std::collections::HashMap<crate::layout::PaneId, Option<Now>>,
        at: Instant,
    ) -> Vec<(crate::layout::PaneId, Change)> {
        let mut changes = Vec::new();
        let mut gone: Vec<_> = self
            .known
            .iter()
            .filter(|(pane, k)| {
                now.get(pane)
                    .and_then(Option::as_ref)
                    .is_none_or(|n| n.pid != k.pid || n.tool != k.tool)
            })
            .map(|(pane, _)| *pane)
            .collect();
        gone.sort_unstable();
        for pane in gone {
            let Some(k) = self.known.remove(&pane) else {
                continue;
            };
            if let Some(session) = k.session {
                self.ended.insert(pane, (session.clone(), k.reports));
                if !k.closed {
                    continue;
                }
                changes.push((
                    pane,
                    Change::End {
                        tool: k.tool,
                        session,
                    },
                ));
            }
        }
        self.ended.retain(|pane, _| now.contains_key(pane));
        let mut panes: Vec<_> = now
            .iter()
            .filter_map(|(pane, n)| Some((*pane, n.as_ref()?)))
            .collect();
        panes.sort_unstable_by_key(|(pane, _)| *pane);
        for (pane, n) in panes {
            let session = n.session.clone().filter(|s| {
                self.ended
                    .get(&pane)
                    .is_none_or(|(old, at)| old != s || n.reports > *at)
            });
            let start = |session: Option<String>| Change::Start {
                tool: n.tool.clone(),
                pid: n.pid,
                session,
            };
            let Some(k) = self.known.get_mut(&pane) else {
                changes.push((pane, start(session.clone())));
                self.known.insert(
                    pane,
                    Known {
                        tool: n.tool.clone(),
                        pid: n.pid,
                        session,
                        reports: n.reports,
                        closed: false,
                        since: at,
                        again: false,
                    },
                );
                continue;
            };
            if session.is_some() && session != k.session {
                // `/clear` or `/resume`: the same process, a new session;
                // the old one was ended by the agent itself.
                if let Some(old) = k.session.take() {
                    self.ended.insert(pane, (old.clone(), k.reports));
                    changes.push((
                        pane,
                        Change::End {
                            tool: k.tool.clone(),
                            session: old,
                        },
                    ));
                }
                k.session.clone_from(&session);
                k.closed = false;
                changes.push((pane, start(session)));
            } else if k.session.is_none() && !k.again && at.duration_since(k.since) >= AGAIN {
                k.again = true;
                changes.push((pane, start(None)));
            }
            // Every report counts: the hooks report the same id all along.
            k.reports = n.reports;
        }
        changes
    }
}

/// A Wabe's version, `0.8.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// `0.8.0`, three numbers and nothing else.
    fn parse(number: &str) -> Option<Self> {
        let mut parts = number.split('.').map(|part| part.parse::<u64>().ok());
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The oldest Wabe that speaks `PROTOCOL`.
pub const NEEDED: Version = Version(0, 8, 0);

/// How long `wabe --version` may take.
const VERSION_LIMIT: Duration = Duration::from_secs(3);

/// How this machine's Wabe stands for imkr, as an install or upgrade of
/// imkr tells it (#11837). That only looks; where one is missing or too old
/// it names the command that installs it, see `install`.
#[derive(Debug, PartialEq, Eq)]
pub enum Installed {
    /// No `wabe` on the PATH or in `~/.local/bin`.
    Missing,
    /// One that did not say which version it is, and why.
    Unreadable(PathBuf, String),
    /// One older than `NEEDED`: imkr's reports do not reach it.
    Old(PathBuf, Version),
    Fine(PathBuf, Version),
}

impl Installed {
    /// Whether imkr's reports reach it.
    pub fn usable(&self) -> bool {
        matches!(self, Installed::Fine(..))
    }

    /// One line for the person installing, starting with `wabe:` so that
    /// `imkr hosts sync` finds it in what another machine printed. `system`
    /// is `platform::WABE_SYSTEM`.
    pub fn line(&self, system: Result<&str, &str>) -> String {
        let set_up = if system.is_ok() {
            "; `imkr wabe install` sets it up"
        } else {
            ""
        };
        match self {
            Installed::Fine(path, version) => {
                format!("wabe: {version} ({}), new enough for imkr", shown(path))
            }
            Installed::Old(path, version) => format!(
                "wabe: {version} ({}) is older than the {NEEDED} imkr needs; \
                 imkr's agents are not reported to it until the Wabe is upgraded{set_up}",
                shown(path)
            ),
            Installed::Unreadable(path, why) => format!(
                "wabe: {} did not say its version ({why}); imkr needs {NEEDED} or later",
                shown(path)
            ),
            Installed::Missing => match system {
                Ok(_) => format!(
                    "wabe: none here; imkr runs without it, its agents are not reported \
                     until a Wabe {NEEDED} or later is set up{set_up}"
                ),
                Err(why) => {
                    format!("wabe: none here, the Wabe {why}; imkr runs without it")
                }
            },
        }
    }
}

/// This machine's Wabe: the `wabe` on the PATH, else `~/.local/bin/wabe`,
/// where the Wabe is installed and which a login shell over ssh often
/// lacks; asked with `wabe --version`, which needs no running service.
pub fn installed() -> Installed {
    let name = format!("wabe{}", std::env::consts::EXE_SUFFIX);
    let on_path = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(&name))
            .find(|file| file.is_file())
    });
    let local = || {
        let home = PathBuf::from(std::env::var_os("HOME").filter(|home| !home.is_empty())?);
        Some(home.join(".local/bin").join(&name)).filter(|file| file.is_file())
    };
    let Some(path) = on_path.or_else(local) else {
        return Installed::Missing;
    };
    match version_of(&path) {
        Ok(version) if version >= NEEDED => Installed::Fine(path, version),
        Ok(version) => Installed::Old(path, version),
        Err(why) => Installed::Unreadable(path, why),
    }
}

/// What `wabe --version` at `path` says, within `VERSION_LIMIT`.
fn version_of(path: &std::path::Path) -> Result<Version, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + VERSION_LIMIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer within {}s", VERSION_LIMIT.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    if !status.success() {
        return Err(format!("`--version` ended with {status}"));
    }
    parse_version(&out).ok_or_else(|| format!("`--version` said {:?}", out.trim()))
}

/// The version in `wabe 0.8.0`; a pre-release (`0.9.0-rc1`) counts as its
/// release.
fn parse_version(out: &str) -> Option<Version> {
    let mut words = out.lines().next()?.split_whitespace();
    if words.next()? != "wabe" {
        return None;
    }
    Version::parse(words.next()?.split(['-', '+']).next()?)
}

/// `path` with the home folder as `~`.
fn shown(path: &std::path::Path) -> String {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(
            || path.display().to_string(),
            |rest| format!("~/{}", rest.display()),
        )
}

/// `imkr wabe`: says how this machine's Wabe stands; exits 1 when imkr's
/// reports do not reach it.
pub fn check() {
    let wabe = installed();
    println!("{}", wabe.line(crate::platform::WABE_SYSTEM));
    if !wabe.usable() {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn agent(pid: u32, session: Option<&str>) -> Now {
        agent_after(pid, session, 0)
    }

    /// An agent after `reports` hook reports in its pane.
    fn agent_after(pid: u32, session: Option<&str>, reports: u64) -> Now {
        Now {
            tool: "claude".into(),
            pid,
            session: session.map(Into::into),
            reports,
        }
    }

    fn start(pid: u32, session: Option<&str>) -> Change {
        Change::Start {
            tool: "claude".into(),
            pid,
            session: session.map(Into::into),
        }
    }

    fn end(session: &str) -> Change {
        Change::End {
            tool: "claude".into(),
            session: session.into(),
        }
    }

    #[test]
    fn an_agent_starts_gets_its_session_and_ends() {
        let mut tracker = Tracker::default();
        let t = Instant::now();
        let mut now = HashMap::from([(3, Some(agent(100, None)))]);
        assert_eq!(tracker.update(&now, t), vec![(3, start(100, None))]);
        assert_eq!(tracker.update(&now, t), vec![]);
        now.insert(3, Some(agent(100, Some("s1"))));
        assert_eq!(tracker.update(&now, t), vec![(3, start(100, Some("s1")))]);
        assert_eq!(tracker.update(&now, t + AGAIN), vec![]);
        tracker.said_end(3, "s1");
        assert_eq!(tracker.update(&now, t), vec![]);
        now.clear();
        assert_eq!(tracker.update(&now, t), vec![(3, end("s1"))]);
        assert_eq!(tracker.update(&now, t), vec![]);
    }

    #[test]
    fn a_killed_agent_is_the_wabes_to_find() {
        // No `SessionEnd`: killed, crashed, hung up. An end from imkr would
        // count as a clean one; the Wabe sees the process gone itself.
        let mut tracker = Tracker::default();
        let t = Instant::now();
        let mut now = HashMap::from([(3, Some(agent(100, Some("s1"))))]);
        tracker.update(&now, t);
        now.insert(3, None);
        assert_eq!(tracker.update(&now, t), vec![]);
        // Nor does it hand its session to the next agent there.
        now.insert(3, Some(agent(101, Some("s1"))));
        assert_eq!(tracker.update(&now, t), vec![(3, start(101, None))]);
    }

    #[test]
    fn without_a_session_it_is_reported_once_more() {
        let mut tracker = Tracker::default();
        let t = Instant::now();
        let now = HashMap::from([(1, Some(agent(7, None)))]);
        tracker.update(&now, t);
        assert_eq!(tracker.update(&now, t + AGAIN / 2), vec![]);
        assert_eq!(tracker.update(&now, t + AGAIN), vec![(1, start(7, None))]);
        assert_eq!(tracker.update(&now, t + AGAIN * 5), vec![]);
        // Its end is not known to the Wabe by an id: nothing to say.
        assert_eq!(tracker.update(&HashMap::new(), t), vec![]);
    }

    #[test]
    fn the_next_agent_does_not_take_the_last_ones_session() {
        let mut tracker = Tracker::default();
        let t = Instant::now();
        let mut now = HashMap::from([(2, Some(agent(10, Some("old"))))]);
        tracker.update(&now, t);
        tracker.said_end(2, "old");
        // A new process in the same pane; the pane still holds the old id.
        now.insert(2, Some(agent(11, Some("old"))));
        assert_eq!(
            tracker.update(&now, t),
            vec![(2, end("old")), (2, start(11, None))]
        );
        now.insert(2, Some(agent(11, Some("new"))));
        assert_eq!(tracker.update(&now, t), vec![(2, start(11, Some("new")))]);
    }

    #[test]
    fn a_resumed_session_in_the_same_pane_starts_again() {
        let mut tracker = Tracker::default();
        let t = Instant::now();
        // Its hooks report the id again and again while it runs.
        let mut now = HashMap::from([(5, Some(agent_after(30, Some("s"), 1)))]);
        tracker.update(&now, t);
        now.insert(5, Some(agent_after(30, Some("s"), 9)));
        assert_eq!(tracker.update(&now, t), vec![]);
        now.insert(5, Some(agent_after(30, Some("s"), 10)));
        tracker.said_end(5, "s");
        assert_eq!(tracker.update(&now, t), vec![]);
        // Its shell is back in front; the pane keeps the id.
        now.insert(5, None);
        assert_eq!(tracker.update(&now, t), vec![(5, end("s"))]);
        assert_eq!(tracker.update(&now, t), vec![]);
        // `claude --resume s` in that pane: a new process, and its hook
        // reports the same id once more.
        now.insert(5, Some(agent_after(31, Some("s"), 10)));
        assert_eq!(tracker.update(&now, t), vec![(5, start(31, None))]);
        now.insert(5, Some(agent_after(31, Some("s"), 11)));
        assert_eq!(tracker.update(&now, t), vec![(5, start(31, Some("s")))]);
        // The end said before is the last agent's: killed, this one is
        // not reported as ended.
        now.insert(5, None);
        assert_eq!(tracker.update(&now, t), vec![]);
    }

    #[test]
    fn resume_inside_the_agent_switches_its_session() {
        let mut tracker = Tracker::default();
        let t = Instant::now();
        let mut now = HashMap::from([(6, Some(agent_after(40, Some("a"), 1)))]);
        tracker.update(&now, t);
        now.insert(6, Some(agent_after(40, Some("b"), 2)));
        assert_eq!(
            tracker.update(&now, t),
            vec![(6, end("a")), (6, start(40, Some("b")))]
        );
        // `/resume a` in the same process.
        now.insert(6, Some(agent_after(40, Some("a"), 3)));
        assert_eq!(
            tracker.update(&now, t),
            vec![(6, end("b")), (6, start(40, Some("a")))]
        );
    }

    #[test]
    fn clear_ends_one_session_and_starts_the_next() {
        let mut tracker = Tracker::default();
        let t = Instant::now();
        let mut now = HashMap::from([(4, Some(agent(20, Some("a"))))]);
        tracker.update(&now, t);
        now.insert(4, Some(agent(20, Some("b"))));
        assert_eq!(
            tracker.update(&now, t),
            vec![(4, end("a")), (4, start(20, Some("b")))]
        );
    }

    fn report() -> Report {
        Report {
            event: Event::Start,
            tool: "claude".into(),
            provider_session: Some("5b0c9e7e-2a41-4d7a-9a5f-0f3b8e6c1d22".into()),
            pid: Some(48211),
            proc_start: Some(912_345),
            dir: Some("/home/u/Development/wabe".into()),
            imkr_address: "claude@codingmachine:wabe/3".into(),
            imkr_principal: Some("codingmachine:wabe/0".into()),
            account_name: Some("crewtex".into()),
            imkr_clients: None,
        }
    }

    #[test]
    fn a_report_is_the_protocols_example() {
        // The example of `session.report` in the Wabe's docs/protocol.md
        // (0.8.0, protocol 2), field for field.
        let example = r#"{"id":1,"op":"session.report","event":"start","tool":"claude","provider_session":"5b0c9e7e-2a41-4d7a-9a5f-0f3b8e6c1d22","pid":48211,"proc_start":912345,"dir":"/home/u/Development/wabe","imkr_address":"claude@codingmachine:wabe/3","imkr_principal":"codingmachine:wabe/0","account_name":"crewtex"}"#;
        let line = report().line(1);
        assert!(line.ends_with('\n'));
        let sent: serde_json::Value = serde_json::from_str(&line).unwrap();
        let wanted: serde_json::Value = serde_json::from_str(example).unwrap();
        assert_eq!(sent, wanted);
    }

    #[test]
    fn an_end_names_no_process() {
        let end = Report {
            event: Event::End,
            pid: None,
            proc_start: None,
            dir: None,
            imkr_principal: None,
            account_name: None,
            ..report()
        };
        let sent: serde_json::Value = serde_json::from_str(&end.line(7)).unwrap();
        assert_eq!(
            sent,
            serde_json::json!({
                "id": 7,
                "op": "session.report",
                "event": "end",
                "tool": "claude",
                "provider_session": "5b0c9e7e-2a41-4d7a-9a5f-0f3b8e6c1d22",
                "imkr_address": "claude@codingmachine:wabe/3",
            })
        );
    }

    /// A socket path in this test process's own folder.
    fn socket_at(name: &str) -> PathBuf {
        let dir = crate::testdir::root().join("wabe").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wabe.sock");
        let _ = std::fs::remove_file(&path);
        path
    }

    /// A Wabe that shakes hands and answers every request, sending what it
    /// read, one connection after another, to the returned receiver.
    fn answering_wabe(path: &std::path::Path) -> Receiver<(usize, String)> {
        wabe_answering_with(path, r#"{"wabe":2,"daemon":"0.8.0","features":[]}"#)
    }

    /// `answering_wabe` with `hello` as its handshake answer.
    fn wabe_answering_with(
        path: &std::path::Path,
        hello: &'static str,
    ) -> Receiver<(usize, String)> {
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { return };
                let reader = BufReader::new(stream.try_clone().unwrap());
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let answer = match value.get("id") {
                        Some(id) => format!("{{\"id\":{id},\"ok\":{{\"session\":null}}}}\n"),
                        None => format!("{hello}\n"),
                    };
                    let _ = stream.write_all(answer.as_bytes());
                    if tx.send((n, line)).is_err() {
                        return;
                    }
                }
            }
        });
        rx
    }

    #[test]
    fn an_answer_sent_right_before_the_wabe_closes_is_read() {
        let (stream, mut wabe) = UnixStream::pair().unwrap();
        let mut conn = Connection {
            reader: BufReader::new(stream.try_clone().unwrap()),
            stream,
            used: Instant::now(),
        };
        wabe.write_all(b"{\"id\":1,\"ok\":{}}\n").unwrap();
        drop(wabe);
        let deadline = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            answer(&mut conn, deadline).unwrap(),
            "{\"id\":1,\"ok\":{}}\n"
        );
        // And no more after it.
        let end = answer(&mut conn, deadline).unwrap_err();
        assert_eq!(end.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn reports_reach_the_wabe_on_one_connection() {
        let path = socket_at("answering");
        let seen = answering_wabe(&path);
        let reporter = Reporter::start(Some(path));
        reporter.send(report());
        reporter.send(Report {
            event: Event::End,
            ..report()
        });
        let wait = Duration::from_secs(10);
        let lines: Vec<(usize, serde_json::Value)> = (0..3)
            .map(|_| {
                let (n, line) = seen.recv_timeout(wait).unwrap();
                (n, serde_json::from_str(&line).unwrap())
            })
            .collect();
        assert!(
            lines.iter().all(|(n, _)| *n == 0),
            "one connection: {lines:?}"
        );
        assert_eq!(lines[0].1["program"], "imkr");
        assert_eq!(lines[1].1["id"], 1);
        assert_eq!(lines[1].1["event"], "start");
        assert_eq!(lines[2].1["id"], 2);
        assert_eq!(lines[2].1["event"], "end");
    }

    /// A Wabe at `path` that takes reports only while `trusts` is set, as
    /// the real one answers; every request it reads goes to the receiver.
    fn doubting_wabe(
        path: &std::path::Path,
        trusts: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Receiver<serde_json::Value> {
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        let trusts = std::sync::Arc::clone(trusts);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                let reader = BufReader::new(stream.try_clone().unwrap());
                for line in reader.lines().map_while(Result::ok) {
                    let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let answer = match value.get("id") {
                        None => r#"{"wabe":2,"daemon":"0.8.0","features":[]}"#.to_owned(),
                        Some(id) if trusts.load(std::sync::atomic::Ordering::SeqCst) => {
                            format!(r#"{{"id":{id},"ok":{{"session":null}}}}"#)
                        }
                        Some(id) => format!(
                            r#"{{"id":{id},"error":{{"code":"field","message":"imkr_address"}}}}"#
                        ),
                    };
                    if value.get("id").is_some() && tx.send(value).is_err() {
                        return;
                    }
                    let _ = stream.write_all(format!("{answer}\n").as_bytes());
                }
            }
        });
        rx
    }

    /// `start` of session `id` in `pane`, its agent this test process.
    fn start_of(pane: u32, id: &str) -> Report {
        let pid = std::process::id();
        Report {
            provider_session: Some(id.into()),
            pid: Some(pid),
            proc_start: crate::platform::started_at(pid),
            imkr_address: format!("claude@host:s/{pane}"),
            ..report()
        }
    }

    fn end_of(pane: u32, id: &str) -> Report {
        Report {
            event: Event::End,
            provider_session: Some(id.into()),
            imkr_address: format!("claude@host:s/{pane}"),
            tool: "claude".into(),
            ..Report::default()
        }
    }

    /// Event and session of every request read so far.
    fn told(seen: &Receiver<serde_json::Value>) -> Vec<String> {
        seen.try_iter()
            .map(|r| {
                let word = |key: &str| r[key].as_str().unwrap_or("-").to_owned();
                format!("{} {}", word("event"), word("provider_session"))
            })
            .collect()
    }

    /// A Wabe that trusts imkr or not, imkr's end of it, and what it read.
    struct Doubt {
        trusts: std::sync::Arc<std::sync::atomic::AtomicBool>,
        wabe: Wabe,
        seen: Receiver<serde_json::Value>,
    }

    fn doubt(name: &str) -> Doubt {
        let path = socket_at(name);
        let trusts = std::sync::Arc::default();
        let seen = doubting_wabe(&path, &trusts);
        Doubt {
            trusts,
            wabe: Wabe::at(path),
            seen,
        }
    }

    impl Doubt {
        fn trust(&self) {
            self.trusts.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn a_refused_start_is_sent_again_until_it_is_taken() {
        // `imkr spawn` called by an agent: the Wabe trusts the server only
        // once it no longer runs below that agent.
        let path = socket_at("refusing");
        let trusts = std::sync::Arc::default();
        let seen = doubting_wabe(&path, &trusts);
        let reporter = Reporter::start(Some(path));
        reporter.send(start_of(0, "a"));
        let wait = Duration::from_secs(20);
        let first = seen.recv_timeout(wait).unwrap();
        trusts.store(true, std::sync::atomic::Ordering::SeqCst);
        let again = seen.recv_timeout(wait).expect("sent again");
        assert_eq!(again["provider_session"], "a");
        assert_eq!(again["imkr_address"], first["imkr_address"]);
        assert_eq!(again["imkr_principal"], first["imkr_principal"]);
        // Taken: not once more.
        assert!(seen.recv_timeout(FIRST * 3).is_err());
    }

    #[test]
    fn a_start_reaches_a_wabe_that_comes_later() {
        let path = socket_at("later");
        let reporter = Reporter::start(Some(path.clone()));
        reporter.send(start_of(0, "a"));
        reporter.flush(Duration::from_secs(10));
        let seen = answering_wabe(&path);
        let wait = Duration::from_secs(20);
        let (_, hello) = seen.recv_timeout(wait).expect("asked again");
        assert!(hello.contains(r#""program":"imkr""#), "{hello}");
        let (_, start) = seen.recv_timeout(wait).unwrap();
        assert!(start.contains(r#""event":"start""#), "{start}");
    }

    #[test]
    fn an_end_waits_for_a_slow_handshake() {
        // It is sent once: given up after `LIMIT`, it would be lost, and
        // the Wabe would take the agent for killed.
        let path = socket_at("slow");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let (tx, seen) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            lines.next();
            std::thread::sleep(LIMIT * 2);
            let _ = stream.write_all(b"{\"wabe\":2,\"daemon\":\"0.8.0\",\"features\":[]}\n");
            if let Some(Ok(line)) = lines.next() {
                let _ = tx.send(line);
            }
        });
        Reporter::start(Some(path)).send(end_of(0, "a"));
        let end = seen.recv_timeout(Duration::from_secs(10)).expect("the end");
        assert!(end.contains(r#""event":"end""#), "{end}");
    }

    #[test]
    fn an_end_takes_back_the_start_that_waits() {
        let mut d = doubt("ended");
        let mut waiting = Waiting::default();
        waiting.report(&mut d.wabe, start_of(0, "a"));
        assert!(waiting.due.is_some());
        waiting.report(&mut d.wabe, end_of(0, "a"));
        assert!(waiting.due.is_none(), "nothing waits");
        d.trust();
        waiting.send_again(&mut d.wabe);
        // Neither is sent again: the start would open the session again,
        // the end stretch it until now.
        assert_eq!(told(&d.seen), ["start a", "end a"]);
    }

    #[test]
    fn after_a_switch_only_the_new_session_is_told() {
        let mut d = doubt("switched");
        let mut waiting = Waiting::default();
        waiting.report(&mut d.wabe, start_of(0, "a"));
        waiting.report(&mut d.wabe, end_of(0, "a"));
        waiting.report(&mut d.wabe, start_of(0, "b"));
        told(&d.seen);
        d.trust();
        waiting.send_again(&mut d.wabe);
        assert_eq!(told(&d.seen), ["start b"]);
        assert!(waiting.due.is_none());
    }

    /// Linux only: on macOS `platform::started_at` knows no process, so a
    /// killed agent looks like one that still runs.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_killed_agents_start_is_not_sent_again() {
        // Nobody reports its end; its process is looked up each time.
        let mut d = doubt("killed");
        let mut agent = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let mut waiting = Waiting::default();
        let start = Report {
            pid: Some(agent.id()),
            proc_start: crate::platform::started_at(agent.id()),
            ..start_of(0, "a")
        };
        waiting.report(&mut d.wabe, start);
        assert!(waiting.due.is_some());
        agent.kill().unwrap();
        agent.wait().unwrap();
        d.trust();
        waiting.send_again(&mut d.wabe);
        assert_eq!(told(&d.seen), ["start a"]);
        assert!(waiting.due.is_none());
    }

    #[test]
    fn the_pause_grows_to_its_cap_and_a_pane_waits_once() {
        let mut wabe = Wabe::at(socket_at("away"));
        let mut waiting = Waiting::default();
        for id in ["a", "b", "c"] {
            waiting.report(&mut wabe, start_of(0, id));
        }
        assert_eq!(waiting.starts.len(), 1, "the latest of the pane");
        let pauses: Vec<u64> = (0..8)
            .map(|_| {
                waiting.send_again(&mut wabe);
                waiting.pause.as_secs()
            })
            .collect();
        assert_eq!(pauses, [2, 4, 8, 16, 32, 60, 60, 60]);
    }

    #[test]
    fn one_start_taken_brings_the_others_at_once() {
        let mut d = doubt("others");
        let mut waiting = Waiting::default();
        waiting.report(&mut d.wabe, start_of(0, "a"));
        for _ in 0..5 {
            waiting.send_again(&mut d.wabe);
        }
        told(&d.seen);
        d.trust();
        waiting.report(&mut d.wabe, start_of(1, "b"));
        assert!(waiting.due.is_some_and(|due| due <= Instant::now()));
        waiting.send_again(&mut d.wabe);
        assert_eq!(told(&d.seen), ["start b", "start a"]);
        assert!(waiting.due.is_none());
    }

    #[test]
    fn the_clients_wait_for_their_sessions_start() {
        // `active` would open a session the Wabe does not know by its start.
        let mut d = doubt("clients-wait");
        let mut waiting = Waiting::default();
        waiting.report(&mut d.wabe, start_of(0, "a"));
        waiting.report(
            &mut d.wabe,
            Report {
                event: Event::Active,
                imkr_clients: Some(vec![LOCAL.into()]),
                ..end_of(0, "a")
            },
        );
        assert_eq!(told(&d.seen), ["start a"]);
        d.trust();
        waiting.send_again(&mut d.wabe);
        assert_eq!(told(&d.seen), ["start a", "active a"]);
    }

    /// A report of the clients, then an end: what reaches a Wabe that
    /// answers the handshake with `hello`.
    fn clients_reaching(name: &str, hello: &'static str) -> Vec<serde_json::Value> {
        let path = socket_at(name);
        let seen = wabe_answering_with(&path, hello);
        let reporter = Reporter::start(Some(path));
        reporter.send(Report {
            event: Event::Active,
            imkr_clients: Some(vec!["192.0.2.10".into(), LOCAL.into()]),
            ..report()
        });
        reporter.send(Report {
            event: Event::End,
            ..report()
        });
        let mut got = Vec::new();
        while let Ok((_, line)) = seen.recv_timeout(Duration::from_secs(10)) {
            let value: serde_json::Value = serde_json::from_str(&line).unwrap();
            let done = value["event"] == "end";
            got.push(value);
            if done {
                break;
            }
        }
        got
    }

    #[test]
    fn clients_go_to_every_wabe_of_protocol_2() {
        // Protocol 2 has `imkr_clients` from the start: `features` is
        // empty, and nothing waits for a word in it.
        let new = clients_reaching(
            "clients-new",
            r#"{"wabe":2,"daemon":"0.8.0","features":[]}"#,
        );
        assert_eq!(new.len(), 3, "{new:?}");
        assert_eq!(new[1]["event"], "active");
        assert_eq!(
            new[1]["imkr_clients"],
            serde_json::json!(["192.0.2.10", "local"])
        );
    }

    #[test]
    fn a_client_is_where_it_came_from() {
        assert_eq!(client_host(None, None), LOCAL);
        assert_eq!(
            client_host(Some("laptop"), Some("192.0.2.10 5000 22")),
            "laptop"
        );
        assert_eq!(client_host(None, Some("192.0.2.10 5000 22")), "192.0.2.10");
        assert_eq!(
            client_host(None, Some("2001:db8::1 5000 22")),
            "2001:db8::1"
        );
        // Not an address: nothing taken from it.
        assert_eq!(client_host(None, Some("$(rm -rf /) 1 2")), LOCAL);
        assert_eq!(client_host(Some(""), None), LOCAL);
    }

    #[test]
    fn without_a_wabe_reports_go_nowhere_at_once() {
        let path = socket_at("none");
        let started = Instant::now();
        assert!(open(&path, started + LIMIT).is_err());
        assert!(started.elapsed() < LIMIT);
    }

    /// Takes the time `open` needs against a Wabe that accepts and then
    /// sends `answer` a byte every `every`, or nothing without `answer`.
    fn open_against(name: &str, answer: Option<&'static str>, every: Duration) -> Duration {
        let path = socket_at(name);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            for byte in answer.unwrap_or_default().bytes() {
                std::thread::sleep(every);
                if stream.write_all(&[byte]).is_err() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        });
        let started = Instant::now();
        assert!(open(&path, started + LIMIT).is_err());
        started.elapsed()
    }

    // The bounds leave room for a loaded machine; without the limit each
    // case takes seconds.

    #[test]
    fn a_silent_wabe_costs_no_more_than_the_limit() {
        let took = open_against("silent", None, Duration::ZERO);
        assert!(took < LIMIT + Duration::from_millis(150), "{took:?}");
    }

    #[test]
    fn a_dripping_wabe_costs_no_more_than_the_limit() {
        let answer = Some("{\"wabe\":2,\"daemon\":\"0.8.0\",\"features\":[]}\n");
        let took = open_against("dripping", answer, Duration::from_millis(40));
        assert!(took < LIMIT + Duration::from_millis(150), "{took:?}");
    }

    #[test]
    fn a_full_queue_on_the_socket_costs_no_more_than_the_limit() {
        // A Wabe that never accepts: connections pile up until the kernel
        // queue is full. Then a plain connect would wait for good on Linux;
        // macOS refuses it at once.
        use std::os::fd::AsRawFd;
        let path = socket_at("full");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        // std listens with the system's limit (often 4096): a queue of one
        // fills at once.
        // SAFETY: listen again only changes the queue of a socket held open.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 1) }, 0);
        let mut held = Vec::new();
        for _ in 0..64 {
            let started = Instant::now();
            match crate::platform::connect_until(&path, started + LIMIT) {
                Ok(stream) => held.push(stream),
                Err(error) => {
                    let took = started.elapsed();
                    assert!(took < LIMIT + Duration::from_millis(150), "{took:?}");
                    if cfg!(target_os = "linux") {
                        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
                        assert!(took >= LIMIT, "{took:?}");
                    } else {
                        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused);
                    }
                    return;
                }
            }
        }
        panic!("the queue never filled: {} connections", held.len());
    }

    #[test]
    fn the_handshake_names_imkr() {
        // Protocol 2, as in the Wabe's docs/protocol.md: `program`, not
        // protocol 1's `programm`.
        let hello: serde_json::Value = serde_json::from_str(&hello()).unwrap();
        assert_eq!(
            hello,
            serde_json::json!({
                "wabe": 2,
                "program": "imkr",
                "version": env!("CARGO_PKG_VERSION"),
            })
        );
    }

    /// A Wabe before 0.8, which speaks only protocol 1: it refuses a hello
    /// of protocol 2 (`program` is a field it does not know) and would
    /// take one of protocol 1. Every line it reads goes to the receiver.
    fn wabe_of_protocol_1(path: &std::path::Path) -> Receiver<serde_json::Value> {
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                let reader = BufReader::new(stream.try_clone().unwrap());
                for line in reader.lines().map_while(Result::ok) {
                    let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let answer = if value["wabe"] == 1 && value.get("programm").is_some() {
                        r#"{"wabe":1,"dienst":"0.7.4","kann":["imkr_clients"]}"#.to_owned()
                    } else if let Some(id) = value.get("id") {
                        format!(r#"{{"id":{id},"ok":{{"sitzung":null}}}}"#)
                    } else {
                        r#"{"id":0,"fehler":{"code":"form","text":"unbekanntes Feld"}}"#.to_owned()
                    };
                    if tx.send(value).is_err() {
                        return;
                    }
                    let _ = stream.write_all(format!("{answer}\n").as_bytes());
                }
            }
        });
        rx
    }

    #[test]
    fn a_wabe_of_protocol_1_gets_nothing() {
        // No fall back to protocol 1: the Wabe drops it once nobody speaks
        // it. A start waits and asks again, in protocol 2 only.
        let path = socket_at("protocol-1");
        let seen = wabe_of_protocol_1(&path);
        let reporter = Reporter::start(Some(path));
        reporter.send(start_of(0, "a"));
        reporter.send(Report {
            event: Event::Active,
            imkr_clients: Some(vec![LOCAL.into()]),
            ..end_of(1, "b")
        });
        reporter.send(end_of(2, "c"));
        reporter.flush(Duration::from_secs(10));
        // The first round and the start's next one, a second later.
        std::thread::sleep(FIRST * 2);
        reporter.flush(Duration::from_secs(10));
        let lines: Vec<_> = seen.try_iter().collect();
        assert!(lines.len() >= 2, "asked again: {lines:?}");
        for line in &lines {
            assert_eq!(line["wabe"], 2, "{line}");
            assert_eq!(line["program"], "imkr", "{line}");
            assert!(line.get("id").is_none(), "no request: {line}");
        }
        assert!(OLD.is_completed(), "the log says why, once");
    }

    #[test]
    fn a_refused_field_asks_for_the_reporter_entry() {
        // `field` is what the Wabe answers an imkr it does not trust yet.
        let mut d = doubt("refused-field");
        assert_eq!(d.wabe.send(&start_of(0, "a")), Outcome::Refused);
        assert!(REFUSED.is_completed());
    }

    #[test]
    fn the_version_comes_out_of_wabe_version() {
        assert_eq!(parse_version("wabe 0.8.0\n"), Some(Version(0, 8, 0)));
        assert_eq!(parse_version("wabe 0.10.2"), Some(Version(0, 10, 2)));
        assert_eq!(parse_version("wabe 0.9.0-rc1"), Some(Version(0, 9, 0)));
        assert_eq!(parse_version("wabe 1.2.3+build"), Some(Version(1, 2, 3)));
        for said in [
            "",
            "wabe",
            "wabe 0.8",
            "wabe 0.8.0.1",
            "wabe x.8.0",
            "imkr 0.8.0",
        ] {
            assert_eq!(parse_version(said), None, "{said:?}");
        }
        // Compared as numbers, not text.
        assert!(Version(0, 10, 0) >= NEEDED && Version(0, 7, 4) < NEEDED);
    }
}
