//! `imkr tap`: a pane's screen and input as a stream of JSON lines.

use crate::locks::Recover;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};

use crate::client;
use crate::clipboard;
use crate::layout::PaneId;
use crate::protocol::{self, Request};

use super::pane::find_pane;
use super::{parse_address, take_value};

/// How long `imkr tap` gathers output before passing it on: a few lines
/// per message instead of every read of the pty.
const TAP_EVERY: u64 = 150;

/// The most output `imkr tap` passes on at once, before base64. AI Brain's
/// Reverb drops messages over 100 KB without a word, and base64 adds a
/// third.
const TAP_MAX: usize = 64 * 1024;

/// The largest picture of a pane taken from a server, which may be another
/// machine's: far more than any terminal shows.
const SCREEN_MAX: usize = 4 * protocol::MAX_FRAME;

/// `imkr tap ADDRESS [--every MS] [--max BYTES]`: shows a pane to a program
/// rather than a terminal, for ai-brain-harness. Prints JSON lines:
/// `{"screen", "rows", "cols"}` first (history and screen, base64, more
/// than `--max` follows as `out`), then `{"out"}` with what came within
/// `--every` ms, `{"gap"}` with the bytes left out when more came than
/// `--max` (a fresh `screen` follows, as when the pane's size changes), and
/// `{"exit": true}` when the pane ends. Reads JSON lines on stdin:
/// `{"input": base64}` or `{"text": "…"}` are typed into the pane. Watches
/// only: the pane keeps its size and answers terminal queries itself.
pub fn tap(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let every = take_value(&mut rest, "--every")?
        .map(|ms| ms.parse::<u64>().context("--every takes milliseconds"))
        .transpose()?
        .unwrap_or(TAP_EVERY)
        .max(10);
    let max = take_value(&mut rest, "--max")?
        .map(|n| n.parse::<usize>().context("--max takes bytes"))
        .transpose()?
        .unwrap_or(TAP_MAX)
        .max(1024);
    let [address] = rest.as_slice() else {
        bail!("usage: imkr tap ADDRESS [--every MS] [--max BYTES]   (ADDRESS as for `imkr read`)");
    };
    let target = TapTarget::find(address)?;
    // One channel for every connection; each says which one it comes
    // from, so a connection that was cut cannot speak for the next.
    let (tx, rx) = std::sync::mpsc::channel::<TapEvent>();
    // Input goes to whichever connection is open, and waits for the next
    // one between two (or before the first).
    let writer = Arc::new(Mutex::new(TapInput::default()));
    read_tap_input(Arc::clone(&writer), tx.clone());
    let mut stdout = std::io::stdout().lock();
    let mut emit =
        |value: serde_json::Value| writeln!(stdout, "{value}").and_then(|()| stdout.flush());
    let mut current = 0u64;
    loop {
        current += 1;
        let opened = match target.open() {
            Ok(opened) => opened,
            Err(e) if current == 1 => return Err(e),
            Err(e) => {
                // Gone between two connections, or the server with it.
                let _ = emit(serde_json::json!({ "exit": true, "error": format!("{e:#}") }));
                return Ok(());
            }
        };
        let OpenTap {
            mut conn,
            socket,
            rows,
            cols,
            screen,
        } = opened;
        if !emit_screen(&mut emit, &screen, rows, cols, max) {
            return Ok(());
        }
        let reader = std::mem::replace(&mut conn.reader, Box::new(std::io::empty()));
        read_tap_output(reader, tx.clone(), current);
        writer.lock_ok().connect(std::mem::replace(
            &mut conn.writer,
            Box::new(std::io::sink()),
        ));
        // What a connection ends with: the pane, or only this connection
        // (a fresh one follows).
        let mut exited = false;
        loop {
            let (pending, done) = gather(&rx, current, every, &mut exited);
            if pending.len() > max {
                // Rather a gap that shows than a message Reverb drops; the
                // fresh screen of the next connection covers it.
                if emit(serde_json::json!({ "gap": pending.len() })).is_err() {
                    return Ok(());
                }
                break;
            }
            if !pending.is_empty()
                && emit(serde_json::json!({ "out": clipboard::base64(&pending) })).is_err()
            {
                return Ok(());
            }
            if done {
                break;
            }
        }
        writer.lock_ok().out = None;
        if let Some(socket) = socket {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        drop(conn);
        if exited {
            let _ = emit(serde_json::json!({ "exit": true }));
            return Ok(());
        }
        // Not at once: a pane that keeps cutting off would spin.
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Reads the JSON lines on stdin in a thread of its own: input goes to
/// `writer`, a request for a fresh screen to `tx`.
fn read_tap_input(writer: Arc<Mutex<TapInput>>, tx: Sender<TapEvent>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let Ok(line) = line else { break };
            match tap_line(&line) {
                Some(TapLine::Input(bytes)) => writer.lock_ok().send(bytes),
                Some(TapLine::Screen) => {
                    let _ = tx.send(TapEvent::Screen);
                }
                None if line.trim().is_empty() => {}
                None => eprintln!("imkr tap: not input: {line}"),
            }
        }
    });
}

/// The first line of a connection: its screen, and what of it does not
/// fit in `max` as `out` lines. Whether all of it went out.
fn emit_screen(
    emit: &mut impl FnMut(serde_json::Value) -> std::io::Result<()>,
    screen: &[u8],
    rows: u64,
    cols: u64,
    max: usize,
) -> bool {
    // Only a screen without history can still be larger; it goes on
    // as `out`, as there is nothing left to leave out.
    let mut chunks = fit_screen(screen, max).chunks(max);
    let head = chunks.next().unwrap_or_default();
    let mut sent = emit(serde_json::json!({
        "screen": clipboard::base64(head), "rows": rows, "cols": cols,
    }))
    .is_ok();
    for chunk in chunks {
        sent = sent && emit(serde_json::json!({ "out": clipboard::base64(chunk) })).is_ok();
    }
    sent
}

/// Reads what the server sends for connection `current` in a thread of
/// its own, until the pane or the connection ends.
fn read_tap_output(mut reader: Box<dyn Read + Send>, tx: Sender<TapEvent>, current: u64) {
    std::thread::spawn(move || {
        loop {
            let event = match protocol::ServerMsg::read_from(&mut reader) {
                Ok(Some(protocol::ServerMsg::Output(bytes))) => TapEvent::Out(current, bytes),
                Ok(Some(protocol::ServerMsg::Exited)) => TapEvent::Exited(current),
                Ok(Some(_)) => continue,
                // Cut off: the pane's size changed, the server was
                // updated or this fell behind.
                Ok(None) | Err(_) => TapEvent::Lost(current),
            };
            let ended = !matches!(event, TapEvent::Out(..));
            if tx.send(event).is_err() || ended {
                break;
            }
        }
    });
}

/// Waits for output of connection `current`, then gathers what comes
/// within `every` ms. The bytes, and whether the connection is done;
/// `exited` is set when the pane ended.
fn gather(rx: &Receiver<TapEvent>, current: u64, every: u64, exited: &mut bool) -> (Vec<u8>, bool) {
    let mut pending = Vec::new();
    let mut until: Option<std::time::Instant> = None;
    let mut done = false;
    loop {
        let event = match until {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(until) => {
                rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
            }
        };
        match event {
            Ok(TapEvent::Out(from, bytes)) if from == current => {
                pending.extend_from_slice(&bytes);
                until.get_or_insert_with(|| {
                    std::time::Instant::now() + std::time::Duration::from_millis(every)
                });
            }
            Ok(TapEvent::Exited(from)) if from == current => {
                *exited = true;
                done = true;
            }
            Ok(TapEvent::Lost(from)) if from == current => done = true,
            Ok(TapEvent::Screen) | Err(RecvTimeoutError::Disconnected) => done = true,
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
        }
        if done || until.is_some_and(|until| std::time::Instant::now() >= until) {
            return (pending, done);
        }
    }
}

/// What draws a tapped pane, in at most `max` bytes if it can be: the
/// history (plain text lines, before the first escape code) shortened
/// from the start, the screen itself kept whole.
fn fit_screen(screen: &[u8], max: usize) -> &[u8] {
    let Some(over) = screen.len().checked_sub(max).filter(|over| *over > 0) else {
        return screen;
    };
    let history = screen
        .iter()
        .position(|b| *b == 0x1b)
        .unwrap_or(screen.len());
    let cut = screen[over.min(history)..history]
        .iter()
        .position(|b| *b == b'\n')
        .map_or(history, |at| over.min(history) + at + 1);
    &screen[cut..]
}

/// What reaches `imkr tap`'s loop: output, the end of a connection (by its
/// number) or a request for a fresh screen.
enum TapEvent {
    Out(u64, Vec<u8>),
    Exited(u64),
    Lost(u64),
    Screen,
}

/// A line on `imkr tap`'s stdin.
#[derive(Debug, PartialEq)]
enum TapLine {
    /// Typed into the pane.
    Input(Vec<u8>),
    /// A fresh screen, after the other side lost track.
    Screen,
}

/// Where `imkr tap` types: the open connection, or what waits for one.
#[derive(Default)]
struct TapInput {
    out: Option<Box<dyn Write + Send>>,
    waiting: Vec<u8>,
}

impl TapInput {
    fn send(&mut self, bytes: Vec<u8>) {
        self.waiting.extend_from_slice(&bytes);
        self.flush();
    }

    fn connect(&mut self, out: Box<dyn Write + Send>) {
        self.out = Some(out);
        self.flush();
    }

    fn flush(&mut self) {
        let Some(out) = self.out.as_mut() else { return };
        if self.waiting.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.waiting);
        if protocol::ClientMsg::Input(bytes.clone())
            .write_to(out)
            .and_then(|()| out.flush())
            .is_err()
        {
            // Cut off meanwhile: the next connection types it.
            self.out = None;
            self.waiting = bytes;
        }
    }
}

/// A line on `imkr tap`'s stdin: `{"input": base64}` or `{"text": "…"}`
/// to type, `{"screen": true}` for a fresh screen.
fn tap_line(line: &str) -> Option<TapLine> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if value["screen"] == true {
        return Some(TapLine::Screen);
    }
    if let Some(text) = value["text"].as_str() {
        return Some(TapLine::Input(text.as_bytes().to_vec()));
    }
    clipboard::unbase64(value["input"].as_str()?).map(TapLine::Input)
}

/// The pane `imkr tap` shows, found once: a fresh connection after a cut
/// goes to the same pane, not to another that took its name.
struct TapTarget {
    machine: Option<String>,
    session: Option<String>,
    pane: PaneId,
}

/// A connection showing a pane, with its size and what draws it now.
struct OpenTap {
    conn: client::Conn,
    /// The local socket, to end the connection with while a thread reads.
    socket: Option<std::os::unix::net::UnixStream>,
    rows: u64,
    cols: u64,
    screen: Vec<u8>,
}

impl TapTarget {
    fn find(address: &str) -> Result<Self> {
        let (machine, session, who) = parse_address(address)?;
        let panes = match &machine {
            Some(host) => {
                let session = session.as_deref().unwrap_or(protocol::DEFAULT_SESSION);
                let text = client::remote_output(host, &["-s", session, "list", "--json"], "")?;
                serde_json::from_str(&text).context("no pane list from there")?
            }
            None => client::request_at(&tap_socket(session.as_deref())?, Request::List)?,
        };
        let pane = find_pane(&panes, &who).with_context(|| format!("no pane {address}"))?;
        Ok(TapTarget {
            machine,
            session,
            pane,
        })
    }

    fn open(&self) -> Result<OpenTap> {
        let (mut conn, socket) = if let Some(host) = &self.machine {
            (
                client::Conn::remote(
                    host,
                    Some(self.session.as_deref().unwrap_or(protocol::DEFAULT_SESSION)),
                    false,
                )?,
                None,
            )
        } else {
            let path = tap_socket(self.session.as_deref())?;
            let unix = std::os::unix::net::UnixStream::connect(&path)
                .context("the session does not run")?;
            let socket = unix.try_clone()?;
            (client::Conn::local(unix, &path)?, Some(socket))
        };
        protocol::ClientMsg::Request(Request::Tap {
            pane: self.pane,
            watch: true,
            size: None,
        })
        .write_to(&mut conn.writer)?;
        conn.writer.flush()?;
        let reply = match protocol::ServerMsg::read_from(&mut conn.reader)? {
            Some(protocol::ServerMsg::Reply(Ok(reply))) => reply,
            Some(protocol::ServerMsg::Reply(Err(message))) => bail!(message),
            _ => bail!("the server does not show panes elsewhere, update it"),
        };
        let screen = read_screen(&mut conn.reader, reply["screen"].as_u64())
            .with_context(|| format!("pane {}", self.pane))?;
        Ok(OpenTap {
            conn,
            socket,
            rows: reply["rows"].as_u64().unwrap_or_default(),
            cols: reply["cols"].as_u64().unwrap_or_default(),
            screen,
        })
    }
}

/// Reads what draws the pane now, which a tap sends before anything else:
/// `len` bytes, however many messages they come in, or one message from a
/// server that does not say.
fn read_screen(reader: &mut impl Read, len: Option<u64>) -> Result<Vec<u8>> {
    let len = usize::try_from(len.unwrap_or_default())?;
    if len > SCREEN_MAX {
        bail!("its picture is too large ({} MiB)", len >> 20);
    }
    let mut screen = Vec::new();
    loop {
        match protocol::ServerMsg::read_from(reader)? {
            Some(protocol::ServerMsg::Output(bytes)) => screen.extend(bytes),
            Some(protocol::ServerMsg::Exited) | None => bail!("it ended"),
            Some(_) => continue,
        }
        if screen.len() >= len {
            return Ok(screen);
        }
    }
}

/// The socket of session `session` here, or of this one.
fn tap_socket(session: Option<&str>) -> Result<PathBuf> {
    match session {
        Some(name) if protocol::sessions().iter().any(|s| s == name) => {
            protocol::session_socket(name)
        }
        Some(name) => bail!("no session {name} here"),
        None => protocol::socket_path(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_leaves_out_the_oldest_history_first() {
        let screen = b"one\r\ntwo\r\nthree\r\n\x1b[H\x1b[2Jscreen";
        assert_eq!(fit_screen(screen, 100), screen);
        // Whole lines go, the newest stay.
        assert_eq!(fit_screen(screen, 25), b"three\r\n\x1b[H\x1b[2Jscreen");
        assert_eq!(fit_screen(screen, 18), b"\x1b[H\x1b[2Jscreen");
        // The screen itself is never cut.
        assert_eq!(fit_screen(screen, 5), b"\x1b[H\x1b[2Jscreen");
    }

    #[test]
    fn a_picture_is_read_whole_and_nothing_after_it() {
        use protocol::ServerMsg::{Exited, Output};
        let mut wire = Vec::new();
        for msg in [Output(b"scr".to_vec()), Output(b"een".to_vec()), Exited] {
            msg.write_to(&mut wire).unwrap();
        }
        let read = |len| read_screen(&mut wire.as_slice(), len);
        assert_eq!(read(Some(6)).unwrap(), b"screen");
        assert_eq!(read(Some(3)).unwrap(), b"scr");
        // An older server sends one message and does not say.
        assert_eq!(read(None).unwrap(), b"scr");
        assert!(read(Some(7)).is_err(), "the pane ended before all of it");
        assert!(read(Some(u64::MAX)).is_err());
    }

    #[test]
    fn tap_takes_input_as_base64_or_text() {
        let input = clipboard::base64(b"\x1b[A\r");
        assert_eq!(
            tap_line(&format!(r#"{{"input":"{input}"}}"#)),
            Some(TapLine::Input(b"\x1b[A\r".to_vec()))
        );
        assert_eq!(
            tap_line(r#"{"text":"ls\r"}"#),
            Some(TapLine::Input(b"ls\r".to_vec()))
        );
        assert_eq!(tap_line(r#"{"screen":true}"#), Some(TapLine::Screen));
        assert_eq!(tap_line(r#"{"input":"not base64!"}"#), None);
        assert_eq!(tap_line("ls"), None);
    }
}
