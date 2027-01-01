//! What the server still has to send on one connection.
//!
//! The main loop used to write to a client's socket itself. A client that
//! stops reading (a laptop asleep behind an ssh that still stands) fills the
//! socket, the write blocks, and with it the whole session, for every client
//! (#2054). Now a thread of the connection's own writes, and the main loop
//! only queues. It looks at `behind` before it draws, so a slow client gets
//! fewer frames rather than old ones; one that takes nothing for `STALLED`
//! is disconnected.

use std::io::{self, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::locks::Recover;
use crate::protocol::{MAX_FRAME, ServerMsg};

/// Bytes waiting from which on a client is behind and not drawn for. The
/// socket holds a few frames beyond that, so a client that reads never gets
/// here.
const BEHIND: usize = 32 << 10;

/// Bytes that may wait before the client is given up. A single message
/// larger than this (an image) still goes in.
const LIMIT: usize = 4 << 20;

/// The most that goes into one `ServerMsg::Output`; more is sent as several.
/// As much as a client reads, and no less: an `imkr tap` older than
/// `Request::Tap`'s `screen` takes the first message for the whole picture.
const OUTPUT_FRAME: usize = MAX_FRAME;

/// How long a client may take nothing at all before it is given up.
const STALLED: Duration = Duration::from_secs(30);

/// How long one write waits for the client before the thread looks at
/// `STALLED` again.
const WRITE_WITHIN: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Waiting {
    bytes: usize,
    /// The main loop skipped a frame and wants to know when to draw it.
    skipped: bool,
    /// The connection is over: written to no more.
    broken: bool,
}

#[derive(Default)]
struct Flow {
    waiting: Mutex<Waiting>,
    written: Condvar,
}

impl Flow {
    /// `n` bytes went out. Whether a skipped frame can be drawn now.
    fn wrote(&self, n: usize) -> bool {
        let mut waiting = self.waiting.lock_ok();
        waiting.bytes -= n;
        if waiting.bytes == 0 {
            self.written.notify_all();
        }
        waiting.bytes < BEHIND && std::mem::take(&mut waiting.skipped)
    }

    fn break_off(&self) {
        self.waiting.lock_ok().broken = true;
        self.written.notify_all();
    }
}

/// The way to one client. The thread behind it ends once every clone is
/// gone and what was queued is written.
#[derive(Clone)]
pub(super) struct Outbox {
    frames: Sender<Vec<u8>>,
    flow: Arc<Flow>,
}

impl Outbox {
    /// An outbox writing to `stream`. `ready` is called when a client that
    /// was `behind` can be drawn for again.
    pub(super) fn new(stream: UnixStream, ready: impl Fn() + Send + 'static) -> io::Result<Self> {
        Self::giving_up_after(STALLED, stream, ready)
    }

    fn giving_up_after(
        stalled: Duration,
        stream: UnixStream,
        ready: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (frames, queue) = channel();
        let flow = Arc::new(Flow::default());
        let writing = Arc::clone(&flow);
        std::thread::Builder::new()
            .name("outbox".into())
            .spawn(move || write_out(&stream, &queue, &writing, stalled, ready))?;
        Ok(Self { frames, flow })
    }

    /// Queues `msg`, after everything queued before it. Fails when the
    /// client is gone or too much waits for it already.
    pub(super) fn push(&self, msg: &ServerMsg) -> io::Result<()> {
        self.queue(msg, LIMIT)
    }

    /// Queues `msg` however much waits. Only for what is small, must not be
    /// missed and is sent once, or once per frame: nothing else bounds it.
    /// Fails only when the client is gone.
    pub(super) fn push_control(&self, msg: &ServerMsg) -> io::Result<()> {
        self.queue(msg, usize::MAX)
    }

    fn queue(&self, msg: &ServerMsg, limit: usize) -> io::Result<()> {
        let frame = encoded(msg)?;
        let mut waiting = self.flow.waiting.lock_ok();
        if waiting.broken || waiting.bytes > limit {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        waiting.bytes += frame.len();
        self.frames
            .send(frame)
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    /// Queues `msg` and waits until it is written, for a thread that may:
    /// it is slowed down to what the other side takes.
    pub(super) fn send(&self, msg: &ServerMsg) -> io::Result<()> {
        self.push(msg)?;
        // The other side is given up after `STALLED` without a byte taken,
        // so this ends.
        while !self.drain(WRITE_WITHIN) {
            if self.flow.waiting.lock_ok().broken {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
        }
        Ok(())
    }

    /// Whether the client has not taken what it was sent before: a frame
    /// drawn now would only wait. `ready` is called once that is over.
    pub(super) fn behind(&self) -> bool {
        let mut waiting = self.flow.waiting.lock_ok();
        let behind = waiting.bytes >= BEHIND;
        waiting.skipped |= behind;
        behind
    }

    /// Whether so much waits that `push` takes nothing more: no reason to
    /// give the client up, which may just have been sent a large copy.
    /// `ready` is called once it can be drawn for again.
    pub(super) fn full(&self) -> bool {
        let mut waiting = self.flow.waiting.lock_ok();
        let full = waiting.bytes > LIMIT && !waiting.broken;
        waiting.skipped |= full;
        full
    }

    /// Waits until everything queued is written, at most `within`. Whether
    /// it is.
    pub(super) fn drain(&self, within: Duration) -> bool {
        let waiting = self.flow.waiting.lock_ok();
        let (waiting, _) = self
            .flow
            .written
            .wait_timeout_while(waiting, within, |w| w.bytes > 0 && !w.broken)
            .unwrap_or_else(PoisonError::into_inner);
        waiting.bytes == 0
    }
}

/// `msg` as it goes over the wire, see `OUTPUT_FRAME`.
fn encoded(msg: &ServerMsg) -> io::Result<Vec<u8>> {
    let mut wire = Vec::new();
    match msg {
        ServerMsg::Output(bytes) if bytes.len() > OUTPUT_FRAME => {
            for part in bytes.chunks(OUTPUT_FRAME) {
                ServerMsg::Output(part.to_vec()).write_to(&mut wire)?;
            }
        }
        _ => msg.write_to(&mut wire)?,
    }
    Ok(wire)
}

/// The thread of an outbox: writes each frame of `queue`, until there are
/// no more or the client is given up. Then the connection is shut, which
/// ends its reader as well and tells the main loop. A client may be gone
/// before the first frame: macOS then refuses the timeout already.
fn write_out(
    stream: &UnixStream,
    queue: &Receiver<Vec<u8>>,
    flow: &Flow,
    stalled: Duration,
    ready: impl Fn(),
) {
    let written = stream
        .set_write_timeout(Some(WRITE_WITHIN.min(stalled)))
        .and_then(|()| {
            queue
                .iter()
                .try_for_each(|frame| write_frame(stream, &frame, flow, stalled, &ready))
        });
    if written.is_err() {
        flow.break_off();
        let _ = stream.shutdown(Shutdown::Both);
    }
}

/// Writes `frame` bit by bit as the client takes it, failing when it takes
/// nothing for `stalled`.
fn write_frame(
    mut stream: &UnixStream,
    mut frame: &[u8],
    flow: &Flow,
    stalled: Duration,
    ready: &impl Fn(),
) -> io::Result<()> {
    let mut moved = Instant::now();
    while !frame.is_empty() {
        match stream.write(frame) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                frame = &frame[n..];
                moved = Instant::now();
                if flow.wrote(n) {
                    ready();
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && moved.elapsed() < stalled => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    /// More than any socket holds.
    fn large() -> ServerMsg {
        ServerMsg::Output(vec![b'x'; 2 << 20])
    }

    #[test]
    fn a_client_that_reads_nothing_does_not_hold_the_sender() {
        let (_client, server) = UnixStream::pair().unwrap();
        let outbox = Outbox::new(server, || {}).unwrap();
        let start = Instant::now();
        outbox.push(&large()).unwrap();
        assert!(outbox.behind());
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn messages_arrive_whole_and_in_order_also_after_the_outbox_is_gone() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let outbox = Outbox::new(server, || {}).unwrap();
        // More than a client takes as one message.
        let sent: Vec<u8> = (0..=MAX_FRAME).map(|n| n.to_le_bytes()[1]).collect();
        outbox.push(&ServerMsg::Output(sent.clone())).unwrap();
        assert!(outbox.push(&ServerMsg::Detached).is_err());
        outbox.push_control(&ServerMsg::Detached).unwrap();
        drop(outbox);
        let mut read = Vec::new();
        while let Some(ServerMsg::Output(bytes)) = ServerMsg::read_from(&mut client).unwrap() {
            read.extend(bytes);
        }
        // `Detached` ended the loop, and nothing follows it.
        assert!(read == sent);
        assert!(ServerMsg::read_from(&mut client).unwrap().is_none());
    }

    #[test]
    fn a_client_that_catches_up_is_drawn_for_again() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let (ready, called) = channel();
        let outbox = Outbox::new(server, move || ready.send(()).unwrap()).unwrap();
        outbox.push(&large()).unwrap();
        assert!(outbox.behind());
        client.read_exact(&mut vec![0; 2 << 20]).unwrap();
        assert!(outbox.drain(Duration::from_secs(10)));
        assert!(!outbox.behind());
        // The writing thread calls only after it said that all is written.
        assert!(called.recv_timeout(Duration::from_secs(10)).is_ok());
        // Once: with the outbox its thread ends, and with it the channel.
        drop(outbox);
        assert!(called.recv().is_err());
    }

    /// What was held back for a full outbox would else never come.
    #[test]
    fn a_client_whose_outbox_was_full_is_drawn_for_again() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let (ready, called) = channel();
        let outbox = Outbox::new(server, move || ready.send(()).unwrap()).unwrap();
        assert!(!outbox.full());
        let sent = std::iter::repeat_with(|| outbox.push(&large()).unwrap());
        sent.take_while(|()| !outbox.full()).count();
        assert!(outbox.push(&large()).is_err());
        let reading = std::thread::spawn(move || client.read_to_end(&mut Vec::new()));
        assert!(called.recv_timeout(Duration::from_secs(10)).is_ok());
        assert!(!outbox.full());
        drop(outbox);
        reading.join().unwrap().unwrap();
    }

    #[test]
    fn a_client_that_takes_nothing_for_long_is_disconnected() {
        let (mut client, server) = UnixStream::pair().unwrap();
        // The app keeps the connection too: dropping one end ends nothing.
        let _kept = server.try_clone().unwrap();
        let outbox = Outbox::giving_up_after(Duration::from_millis(100), server, || {}).unwrap();
        outbox.push(&large()).unwrap();
        assert!(!outbox.drain(Duration::from_secs(10)));
        assert!(outbox.push(&ServerMsg::Detached).is_err());
        // What the socket held, then the end.
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        client.read_to_end(&mut Vec::new()).unwrap();
    }

    #[test]
    fn what_waits_for_a_client_is_bounded() {
        let (_client, server) = UnixStream::pair().unwrap();
        let outbox = Outbox::new(server, || {}).unwrap();
        let taken = (0..10)
            .take_while(|_| outbox.push(&large()).is_ok())
            .count();
        assert!((2..=4).contains(&taken), "{taken} messages of 2 MiB");
    }
}
