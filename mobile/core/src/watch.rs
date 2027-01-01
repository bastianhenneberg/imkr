//! Watching a pane live: `GET /api/watch` on `imkr remote` sends the pane's
//! screen once, then only what changed (at most about ten times a second),
//! as Server-Sent Events. [`PaneWatch`] keeps the lines, applies each
//! change and hands the app whole screens, so a spinner or someone typing
//! shows as it happens. The app keeps it open only while the pane is on
//! screen; the same for Android and the Apple app.

use std::fmt::Write as _;
use std::io::BufReader;
use std::io::Read;
use std::net::{Shutdown, TcpStream};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde::Deserialize;

use crate::client::{ClientError, Paired, PaneFit, endpoint, reason};
use crate::http::{self, Failure};
use crate::live::next_frame;
use crate::screen::{Link, PaneScreen, Run, screen, with_links};

const CONNECT: Duration = Duration::from_secs(10);
/// The machine sends a comment at least every 15 s (`WATCH_HEARTBEAT` in
/// imkr's src/remote.rs): longer without a word, the connection is gone.
const SILENCE: Duration = Duration::from_secs(40);
/// The longest line of the stream: a whole screen of 2000 lines with their
/// looks is far below.
const MAX_LINE: u64 = 4 * 1024 * 1024;
/// The most lines asked for, as `ImkrClient::read` asks.
const LINES: u32 = 200;

/// What came for the watched pane.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PaneUpdate {
    /// The pane's screen as it is now.
    Screen { screen: PaneScreen },
    /// The pane cannot be read now (the session ended, the machine it is
    /// on does not answer): the machine's words. Screens follow when it
    /// can again.
    Problem { detail: String },
}

/// One pane of a paired machine, watched live.
#[derive(uniffi::Object)]
pub struct PaneWatch {
    paired: Paired,
    /// The query of `/api/watch`.
    query: String,
    state: Mutex<Watching>,
    /// The open stream: only [`PaneWatch::next`] takes it.
    open: Mutex<Option<Open>>,
}

/// Whether a stream was stopped, and its socket while open, to end it
/// from another thread.
#[derive(Default)]
pub(crate) struct Watching {
    pub stopped: bool,
    socket: Option<TcpStream>,
}

struct Open {
    reader: BufReader<Box<dyn Read + Send>>,
    /// The pane's lines as the machine sent them so far.
    lines: Vec<Line>,
}

/// A line on the wire: `[text, [run, …]]`, with links `[text, [run, …],
/// [link, …]]` (asked for with `links=1`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Line(String, Vec<Run>, #[serde(default)] Vec<Link>);

/// A change on the wire (imkr's `styled::Patch`): drop `drop` lines from
/// the top, keep `keep`, then `lines`, then the last `tail`. `cursor`
/// and `screen` come whole each time, from an imkr that knows them.
#[derive(Deserialize)]
struct Patch {
    drop: usize,
    keep: usize,
    tail: usize,
    lines: Vec<Line>,
    #[serde(default)]
    cursor: Option<(usize, usize)>,
    /// The line the screen begins at, whole each time, from an imkr that
    /// knows it.
    #[serde(default)]
    screen: Option<usize>,
}

impl std::fmt::Debug for PaneWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaneWatch")
            .field("host", &self.paired.host)
            .field("query", &self.query)
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl PaneWatch {
    /// Watches pane `pane` of `session` on the machine of `paired` (on the
    /// machine `host` behind it, if given); with `fit` the pane keeps this
    /// device's size while watched. Connects at the first [`PaneWatch::next`].
    #[uniffi::constructor]
    pub fn new(
        paired: Paired,
        host: Option<String>,
        session: &str,
        pane: u64,
        fit: Option<PaneFit>,
    ) -> Self {
        // As shown: the rows as the pane shows them, and its cursor; each
        // line with its links (an older imkr does not know them).
        let mut query = format!(
            "session={}&pane={pane}&lines={LINES}&as_shown=1&links=1",
            encode(session)
        );
        if let Some(host) = host {
            let _ = write!(query, "&host={}", encode(&host));
        }
        if let Some(fit) = fit {
            let _ = write!(query, "&cols={}&rows={}", fit.cols, fit.rows);
        }
        Self {
            paired,
            query,
            state: Mutex::new(Watching::default()),
            open: Mutex::new(None),
        }
    }

    /// Waits for the pane's next screen, connecting first if it has to.
    /// `None` after [`PaneWatch::stop`]. An error ends the connection: the
    /// next call connects again and starts with the whole screen. A machine
    /// too old to watch answers `Server` with status 404: read instead.
    pub fn next(&self) -> Result<Option<PaneUpdate>, ClientError> {
        let mut open = lock(&self.open);
        if lock(&self.state).stopped {
            return Ok(None);
        }
        if open.is_none() {
            // Stopped while connecting: let go on purpose, nothing to tell.
            let Some(stream) = self.connect()? else {
                return Ok(None);
            };
            *open = Some(stream);
        }
        let Some(stream) = open.as_mut() else {
            return Ok(None);
        };
        let update = read(stream);
        if update.is_err() {
            *open = None;
            if lost_stream(&self.state) {
                return Ok(None);
            }
        }
        update.map(Some)
    }

    /// Ends watching; a waiting or later [`PaneWatch::next`] gives `None`.
    pub fn stop(&self) {
        stop_stream(&self.state);
    }
}

impl PaneWatch {
    /// The open stream; `None` if [`PaneWatch::stop`] came while connecting.
    fn connect(&self) -> Result<Option<Open>, ClientError> {
        let target = format!("/api/watch?{}", self.query);
        let reader = open_stream(
            &self.paired,
            &target,
            SILENCE,
            "the machine's imkr is too old to watch a pane",
            &self.state,
        )?;
        Ok(reader.map(|reader| Open {
            reader,
            lines: Vec::new(),
        }))
    }
}

/// Opens the stream of Server-Sent Events at `target` on the machine of
/// `paired`, waiting at most `silence` for each read; keeps its socket in
/// `watching` for `stop_stream`. `None` if stopped while connecting. A
/// machine without it (404) is `Server` with status 404 and `too_old`.
pub(crate) fn open_stream(
    paired: &Paired,
    target: &str,
    silence: Duration,
    too_old: &str,
    watching: &Mutex<Watching>,
) -> Result<Option<BufReader<Box<dyn Read + Send>>>, ClientError> {
    let at = endpoint(&paired.host, paired.port, paired.fingerprint.as_deref())?;
    let head = format!(
        "GET {target} HTTP/1.1\r\nHost: {}\r\nAccept: text/event-stream\r\n\
         Authorization: Bearer {}\r\n\r\n",
        at.addr, paired.token
    );
    let unreachable = |reason: String| ClientError::Unreachable {
        host: paired.host.clone(),
        port: paired.port,
        reason,
    };
    let opened = http::open(at.addr, at.transport, CONNECT, silence, head.as_bytes()).map_err(
        |failure| match failure {
            Failure::Io(e) => unreachable(reason(&e)),
            Failure::WrongCertificate => ClientError::WrongCertificate {
                host: paired.host.clone(),
            },
            Failure::TooLarge { status, .. } | Failure::NotUnderstood { status, .. } => {
                not_understood(status)
            }
        },
    )?;
    match opened.status {
        200 => {}
        401 => return Err(ClientError::NotPaired),
        status => {
            return Err(ClientError::Server {
                status,
                detail: if status == 404 {
                    too_old.to_owned()
                } else {
                    format!("the machine answered {status}")
                },
            });
        }
    }
    let socket = opened
        .socket
        .try_clone()
        .map_err(|e| unreachable(reason(&e)))?;
    let mut state = lock(watching);
    if state.stopped {
        let _ = socket.shutdown(Shutdown::Both);
        return Ok(None);
    }
    state.socket = Some(socket);
    Ok(Some(opened.reader))
}

/// Ends the stream `watching` keeps: a waiting read ends, and no other opens.
pub(crate) fn stop_stream(watching: &Mutex<Watching>) {
    let mut state = lock(watching);
    state.stopped = true;
    if let Some(socket) = state.socket.take() {
        let _ = socket.shutdown(Shutdown::Both);
    }
}

/// After a read that failed: the stream is gone; whether it was stopped.
pub(crate) fn lost_stream(watching: &Mutex<Watching>) -> bool {
    let mut state = lock(watching);
    state.socket = None;
    state.stopped
}

/// The next update on `open`, its lines changed with it.
fn read(open: &mut Open) -> Result<PaneUpdate, ClientError> {
    loop {
        let frame =
            next_frame(&mut open.reader, MAX_LINE).map_err(|reason| ClientError::Server {
                status: 200,
                detail: format!("watching ended: {reason}"),
            })?;
        match frame.event.as_str() {
            "screen" => {
                let patch: Patch =
                    serde_json::from_str(&frame.data).map_err(|_| not_understood(200))?;
                let (cursor, top) = (patch.cursor, patch.screen);
                open.lines = apply(&open.lines, patch).ok_or_else(|| not_understood(200))?;
                let text = open
                    .lines
                    .iter()
                    .map(|Line(line, ..)| line.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                let styles: Vec<Vec<Run>> = open
                    .lines
                    .iter()
                    .map(|Line(_, runs, _)| runs.clone())
                    .collect();
                let links: Vec<Vec<Link>> = open
                    .lines
                    .iter()
                    .map(|Line(.., links)| links.clone())
                    .collect();
                return Ok(PaneUpdate::Screen {
                    screen: with_links(screen(text, &styles, cursor, top), &links),
                });
            }
            "problem" => {
                #[derive(Deserialize)]
                struct Said {
                    error: String,
                }
                let said: Said =
                    serde_json::from_str(&frame.data).map_err(|_| not_understood(200))?;
                return Ok(PaneUpdate::Problem { detail: said.error });
            }
            // What a newer imkr sends besides: not for this app.
            _ => {}
        }
    }
}

/// `old` changed by `patch`; `None` if it does not fit what is there.
fn apply(old: &[Line], patch: Patch) -> Option<Vec<Line>> {
    let rest = old.get(patch.drop..)?;
    if patch.keep.checked_add(patch.tail)? > rest.len() {
        return None;
    }
    let mut lines = rest[..patch.keep].to_vec();
    lines.extend(patch.lines);
    lines.extend_from_slice(&rest[rest.len() - patch.tail..]);
    Some(lines)
}

pub(crate) fn not_understood(status: u16) -> ClientError {
    ClientError::Server {
        status,
        detail: "an answer this app does not understand".to_owned(),
    }
}

/// `text` for a query: what is not a letter, digit or `-._~` as `%XX`.
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::PaneCursor;
    use std::io::{BufRead, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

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

    /// A machine that answers one watch with `body`, after `head`, and
    /// hands back the request it got. It holds the connection until the
    /// returned sender says to go.
    fn machine(
        head: &'static str,
        body: String,
    ) -> (
        u16,
        std::thread::JoinHandle<String>,
        std::sync::mpsc::Sender<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (go, wait) = std::sync::mpsc::channel();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut asked = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                asked.push_str(&line);
            }
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(body.as_bytes()).unwrap();
            stream.flush().unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(5));
            asked
        });
        (port, served, go)
    }

    const STREAM: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";

    fn text(update: Option<PaneUpdate>) -> String {
        match update {
            Some(PaneUpdate::Screen { screen }) => screen.text,
            other => panic!("{other:?}"),
        }
    }

    /// The frames imkr's `/api/watch` sends (src/styled.rs `patch`): the
    /// whole screen, a spinner's line, a line scrolled off the top.
    #[test]
    fn changes_are_applied_to_the_lines_so_far() {
        let body = [
            r#"{"drop":0,"keep":0,"tail":0,"lines":[["a",[]],["✻ Working",[[0,1,174,null,0]]],["> ",[]]]}"#,
            r#"{"drop":0,"keep":1,"tail":1,"lines":[["✶ Working",[[0,1,174,null,0]]]]}"#,
            r#"{"drop":1,"keep":2,"tail":0,"lines":[["b",[]]]}"#,
        ]
        .iter()
        .fold(String::new(), |mut body, data| {
            let _ = write!(body, "event: screen\ndata: {data}\n\n:\n\n");
            body
        });
        let (port, served, go) = machine(STREAM, body);
        let watch = PaneWatch::new(
            paired(port),
            Some("lap top".into()),
            "work/2",
            3,
            Some(PaneFit { cols: 48, rows: 20 }),
        );
        let first = watch.next().unwrap();
        let Some(PaneUpdate::Screen { screen }) = &first else {
            panic!("{first:?}")
        };
        assert_eq!(screen.text, "a\n✻ Working\n> ");
        assert_eq!((screen.spans[0].start, screen.spans[0].end), (2, 3));
        assert_eq!(screen.spans[0].color, Some(0xFFD7_8787));
        assert_eq!(text(watch.next().unwrap()), "a\n✶ Working\n> ");
        assert_eq!(text(watch.next().unwrap()), "✶ Working\n> \nb");
        go.send(()).unwrap();
        let asked = served.join().unwrap();
        assert!(
            asked.starts_with(
                "GET /api/watch?session=work%2F2&pane=3&lines=200&as_shown=1&links=1&host=lap%20top&cols=48&rows=20 \
                 HTTP/1.1\r\n"
            ),
            "{asked}"
        );
        assert!(asked.contains(&format!("Authorization: Bearer {TOKEN}\r\n")));
    }

    /// A line with links has them third; the screen has them at UTF-16
    /// offsets of its text, and keeps them while the line stays. A link
    /// that wraps is on each of its lines, each with the whole URL.
    #[test]
    fn lines_bring_their_links() {
        let url = "https://example.com/a?q=1";
        let body = [
            format!(
                r#"{{"drop":0,"keep":0,"tail":0,"lines":[["😀 see th",[],[[5,8,"{url}"]]],["e docs",[],[[0,6,"{url}"]]],["> ",[]]]}}"#
            ),
            r#"{"drop":0,"keep":2,"tail":0,"lines":[["> x",[]]]}"#.to_owned(),
        ]
        .iter()
        .fold(String::new(), |mut body, data| {
            let _ = write!(body, "event: screen\ndata: {data}\n\n");
            body
        });
        let (port, _served, go) = machine(STREAM, body);
        let watch = PaneWatch::new(paired(port), None, "work", 1, None);
        let link = |start, end| crate::screen::PaneLink {
            start,
            end,
            url: url.to_owned(),
        };
        for _ in 0..2 {
            let update = watch.next().unwrap();
            let Some(PaneUpdate::Screen { screen }) = &update else {
                panic!("{update:?}")
            };
            assert_eq!(
                screen.links,
                [link(6, 9), link(10, 16)],
                "{:?}",
                screen.text
            );
        }
        go.send(()).unwrap();
    }

    /// Each frame says where the cursor is and where the screen begins,
    /// also one that changes nothing else (the cursor moved along a line,
    /// Ctrl-L on a screen that was its prompt alone); a frame of an older
    /// imkr says neither.
    #[test]
    fn each_frame_says_where_the_cursor_is() {
        let body = [
            r#"{"drop":0,"keep":0,"tail":0,"lines":[["out",[]],["$ ",[]]],"cursor":[1,2],"screen":0}"#,
            r#"{"drop":0,"keep":2,"tail":0,"lines":[],"cursor":[1,5],"screen":1}"#,
            r#"{"drop":0,"keep":2,"tail":0,"lines":[]}"#,
        ]
        .iter()
        .fold(String::new(), |mut body, data| {
            let _ = write!(body, "event: screen\ndata: {data}\n\n");
            body
        });
        let (port, _served, go) = machine(STREAM, body);
        let watch = PaneWatch::new(paired(port), None, "work", 1, None);
        let shown = |update: Option<PaneUpdate>| match update {
            Some(PaneUpdate::Screen { screen }) => (screen.cursor, screen.screen_top),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            shown(watch.next().unwrap()),
            (Some(PaneCursor { offset: 6, past: 0 }), Some(0))
        );
        assert_eq!(
            shown(watch.next().unwrap()),
            (Some(PaneCursor { offset: 6, past: 3 }), Some(1))
        );
        assert_eq!(shown(watch.next().unwrap()), (None, None));
        go.send(()).unwrap();
    }

    #[test]
    fn a_problem_is_said_and_screens_go_on() {
        let body = "event: problem\ndata: {\"error\":\"session work does not run\"}\n\n\
                    event: screen\ndata: {\"drop\":0,\"keep\":0,\"tail\":0,\"lines\":[[\"$ \",[]]]}\n\n"
            .to_owned();
        let (port, _served, go) = machine(STREAM, body);
        let watch = PaneWatch::new(paired(port), None, "work", 1, None);
        assert_eq!(
            watch.next().unwrap(),
            Some(PaneUpdate::Problem {
                detail: "session work does not run".into()
            })
        );
        assert_eq!(text(watch.next().unwrap()), "$ ");
        go.send(()).unwrap();
    }

    /// An older imkr has no `/api/watch`: the app reads instead.
    #[test]
    fn an_older_machine_says_404_and_a_stranger_not_paired() {
        let (port, _served, _go) = machine(
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n",
            String::new(),
        );
        let watch = PaneWatch::new(paired(port), None, "work", 1, None);
        assert!(
            matches!(watch.next(), Err(ClientError::Server { status: 404, .. })),
            "too old"
        );
        let (port, _served, _go) = machine(
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n",
            String::new(),
        );
        let watch = PaneWatch::new(paired(port), None, "work", 1, None);
        assert_eq!(watch.next(), Err(ClientError::NotPaired));
    }

    /// A change that does not fit the lines there ends the connection
    /// instead of showing a wrong screen; the next call starts afresh.
    #[test]
    fn a_change_that_does_not_fit_ends_the_connection() {
        let body =
            "event: screen\ndata: {\"drop\":0,\"keep\":5,\"tail\":0,\"lines\":[]}\n\n".to_owned();
        let (port, _served, go) = machine(STREAM, body);
        let watch = PaneWatch::new(paired(port), None, "work", 1, None);
        assert!(matches!(watch.next(), Err(ClientError::Server { .. })));
        assert!(lock(&watch.open).is_none());
        go.send(()).unwrap();
    }

    /// `stop` from another thread ends a `next` that waits for the machine.
    #[test]
    fn stop_ends_a_waiting_next() {
        let (port, _served, go) = machine(STREAM, String::new());
        let watch = Arc::new(PaneWatch::new(paired(port), None, "work", 1, None));
        let waiting = {
            let watch = Arc::clone(&watch);
            std::thread::spawn(move || watch.next())
        };
        std::thread::sleep(Duration::from_millis(200));
        let stopped = std::time::Instant::now();
        watch.stop();
        assert_eq!(waiting.join().unwrap(), Ok(None));
        // At once, not when the machine closes or falls silent.
        assert!(
            stopped.elapsed() < Duration::from_secs(1),
            "{:?}",
            stopped.elapsed()
        );
        assert_eq!(watch.next(), Ok(None));
        go.send(()).unwrap();
    }

    /// `stop` while `next` is still connecting (the app's view changed
    /// size again, a keyboard folding away) ends it as quietly as a waiting
    /// one: nothing to tell the user, no "cannot reach … stopped".
    #[test]
    fn stop_while_connecting_is_no_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (asked, connecting) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            asked.send(()).unwrap();
            // A slow network: the answer comes after the app stopped.
            let _ = wait.recv_timeout(Duration::from_secs(5));
            let _ = stream.write_all(STREAM.as_bytes());
        });
        let watch = Arc::new(PaneWatch::new(paired(port), None, "work", 1, None));
        let waiting = {
            let watch = Arc::clone(&watch);
            std::thread::spawn(move || watch.next())
        };
        connecting.recv_timeout(Duration::from_secs(5)).unwrap();
        watch.stop();
        go.send(()).unwrap();
        assert_eq!(waiting.join().unwrap(), Ok(None));
        served.join().unwrap();
    }

    /// The counterpart: a machine that is not there is still said, as
    /// before, when nobody stopped watching.
    #[test]
    fn a_machine_that_is_gone_is_still_unreachable() {
        let (port, _held) = crate::refused_port();
        let watch = PaneWatch::new(paired(port), None, "work", 1, None);
        assert!(
            matches!(watch.next(), Err(ClientError::Unreachable { .. })),
            "refused"
        );
    }

    #[test]
    fn patches_apply_only_where_they_fit() {
        let lines = |names: &[&str]| -> Vec<Line> {
            names
                .iter()
                .map(|n| Line((*n).to_owned(), Vec::new(), Vec::new()))
                .collect()
        };
        let patch = |drop, keep, tail, new: &[&str]| Patch {
            drop,
            keep,
            tail,
            lines: lines(new),
            cursor: None,
            screen: None,
        };
        let old = lines(&["a", "b", "c"]);
        assert_eq!(
            apply(&old, patch(1, 1, 1, &["x"])),
            Some(lines(&["b", "x", "c"]))
        );
        assert_eq!(apply(&old, patch(4, 0, 0, &[])), None);
        assert_eq!(apply(&old, patch(1, 2, 1, &[])), None);
        assert_eq!(apply(&old, patch(0, usize::MAX, 1, &[])), None);
    }
}
