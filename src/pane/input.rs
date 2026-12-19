//! What is typed into a pane, on its way to the program.
//!
//! The main loop never writes to a pty itself: a program that reads no
//! input (stopped, hung, `sleep` in raw mode) lets the pty's buffer fill,
//! and a blocking write then held the whole server — every pane, client and
//! CLI request — until it read again. `Pane::write` puts the bytes in this
//! queue and returns; a thread of the pane's own writes them as the program
//! takes them.
//!
//! The queue is bounded by `LIMIT`. Input that does not fit is refused as a
//! whole, never cut: a pane with that much unread input does not read, and
//! the sender is told so (`NotTaken`) instead of the memory growing.
//!
//! The thread writes without blocking (`O_NONBLOCK` on the master) and
//! waits in `poll`, so it can be stopped at any moment: when the pane moves
//! to another session or server not a byte more may reach the pty from
//! here. Before the descriptor is handed on the flag is taken off again,
//! for a server that reads it blocking.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::locks::Recover;

/// Bytes that may wait for one pane: a whole frame (a paste of up to
/// 16 MiB) goes in at once.
pub const LIMIT: usize = crate::protocol::MAX_FRAME;

/// The most written to the pty at once, and the size up to which small
/// input is gathered in one chunk.
const PIECE: usize = 64 << 10;

/// How long a stopping writer may still write what waits, e.g. a message
/// typed in just before an update.
pub const DRAIN: Duration = Duration::from_millis(200);

/// Input a pane refused: `queued` bytes wait already, its program does not
/// read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotTaken {
    pub queued: usize,
}

impl std::fmt::Display for NotTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the pane does not read its input ({} bytes wait), nothing typed",
            self.queued
        )
    }
}

impl std::error::Error for NotTaken {}

#[derive(Default)]
struct Queue {
    chunks: VecDeque<Vec<u8>>,
    /// Bytes of the first chunk already written.
    done: usize,
    bytes: usize,
    /// Set to stop the thread, with the time until which it may still
    /// write what waits.
    stop: Option<Instant>,
    /// The pty is gone: writing it failed for good.
    broken: bool,
}

impl Queue {
    fn drop_all(&mut self) -> usize {
        let dropped = self.bytes;
        self.chunks.clear();
        self.done = 0;
        self.bytes = 0;
        dropped
    }
}

/// The queue of one pane, shared with its reader (answers to the
/// program's terminal queries go the same way, in order).
pub struct Input {
    queue: Mutex<Queue>,
    /// Written to wake the thread: new input, or stop.
    wake: File,
    /// Its read end, which the thread waits on.
    woken: File,
}

impl Input {
    pub fn new() -> io::Result<Arc<Self>> {
        let (read, write) = std::io::pipe()?;
        let wake = File::from(OwnedFd::from(write));
        // A full pipe already wakes the thread: a wake that does not fit is
        // not needed.
        set_nonblocking(wake.as_raw_fd(), true)?;
        set_nonblocking(read.as_raw_fd(), true)?;
        Ok(Arc::new(Self {
            queue: Mutex::default(),
            wake,
            woken: File::from(OwnedFd::from(read)),
        }))
    }

    /// Queues `bytes` for the program, all or nothing.
    pub fn push(&self, bytes: &[u8]) -> Result<(), NotTaken> {
        if bytes.is_empty() {
            return Ok(());
        }
        let mut queue = self.queue.lock_ok();
        if queue.broken {
            return Err(NotTaken {
                queued: queue.bytes,
            });
        }
        // One message larger than the room still goes into an empty queue.
        if queue.bytes > 0 && queue.bytes + bytes.len() > LIMIT {
            return Err(NotTaken {
                queued: queue.bytes,
            });
        }
        queue.bytes += bytes.len();
        // Small input joins the last chunk: a flood of single keys is not
        // millions of allocations, each larger than its byte. Not the
        // first chunk, which is being written: its written part is freed
        // only once all of it is.
        let joins = queue.chunks.len() > 1
            && queue
                .chunks
                .back()
                .is_some_and(|last| last.len() + bytes.len() <= PIECE);
        match queue.chunks.back_mut() {
            Some(last) if joins => last.extend_from_slice(bytes),
            _ => queue.chunks.push_back(bytes.to_vec()),
        }
        drop(queue);
        self.wake();
        Ok(())
    }

    /// Bytes waiting for the program.
    pub fn queued(&self) -> usize {
        self.queue.lock_ok().bytes
    }

    #[cfg(test)]
    pub fn break_for_test(&self) {
        self.queue.lock_ok().broken = true;
    }

    /// Throws away what waits, returns how many bytes.
    pub fn drop_all(&self) -> usize {
        self.queue.lock_ok().drop_all()
    }

    fn wake(&self) {
        let _ = (&self.wake).write(&[1]);
    }

    fn drain_wakes(&self) {
        let mut buf = [0u8; 64];
        while matches!((&self.woken).read(&mut buf), Ok(n) if n > 0) {}
    }
}

/// The thread writing a pane's queue to its pty.
pub struct Writer {
    input: Arc<Input>,
    thread: Option<JoinHandle<()>>,
    /// The thread may wait in a blocking write (`Sink::Plain`): it is not
    /// waited for when stopped.
    blocking: bool,
}

/// Where the thread writes.
pub enum Sink {
    /// A copy of the pty master: written without blocking.
    Pty(File),
    /// A writer without a descriptor: written blocking, the thread cannot
    /// be stopped while a write waits.
    Plain(Box<dyn Write + Send>),
}

impl Writer {
    /// Starts writing `input` to `sink`.
    pub fn start(input: Arc<Input>, sink: Sink) -> io::Result<Self> {
        if let Sink::Pty(file) = &sink {
            set_nonblocking(file.as_raw_fd(), true)?;
        }
        {
            let mut queue = input.queue.lock_ok();
            queue.stop = None;
        }
        let blocking = matches!(sink, Sink::Plain(_));
        let shared = Arc::clone(&input);
        let thread =
            thread::Builder::new()
                .name("pty-writer".into())
                .spawn(move || match sink {
                    Sink::Pty(file) => write_pty(&shared, &file),
                    Sink::Plain(writer) => write_plain(&shared, writer),
                })?;
        Ok(Self {
            input,
            thread: Some(thread),
            blocking,
        })
    }

    /// Stops the thread once what waits is written, or after `drain` at
    /// the latest; what is left stays queued. Not a byte is written to the
    /// pty from here after it returns.
    pub fn stop(&mut self, drain: Duration) {
        {
            let mut queue = self.input.queue.lock_ok();
            queue.stop = Some(Instant::now() + drain);
        }
        self.input.wake();
        if let Some(thread) = self.thread.take()
            && !self.blocking
        {
            let _ = thread.join();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.stop(Duration::ZERO);
        }
    }
}

/// What the thread does next.
enum Step {
    /// Write this much of the first chunk.
    Write(Vec<u8>),
    /// Nothing waits: sleep until woken.
    Idle,
    Stop,
}

fn next_step(input: &Input) -> Step {
    let queue = input.queue.lock_ok();
    if let Some(until) = queue.stop
        && (queue.bytes == 0 || Instant::now() >= until)
    {
        return Step::Stop;
    }
    match queue.chunks.front() {
        // A piece at most: the queue is not held while the pty is written.
        Some(chunk) => {
            let end = chunk.len().min(queue.done + PIECE);
            Step::Write(chunk[queue.done..end].to_vec())
        }
        None => Step::Idle,
    }
}

fn written(input: &Input, n: usize) {
    let mut queue = input.queue.lock_ok();
    queue.done += n;
    queue.bytes -= n;
    if queue.chunks.front().is_some_and(|c| queue.done >= c.len()) {
        queue.chunks.pop_front();
        queue.done = 0;
    }
}

/// The time left until the stop, if one is set: how long a wait may last.
fn wait_limit(input: &Input) -> Option<Duration> {
    let queue = input.queue.lock_ok();
    queue
        .stop
        .map(|until| until.saturating_duration_since(Instant::now()))
}

fn write_pty(input: &Input, mut pty: &File) {
    loop {
        match next_step(input) {
            Step::Stop => return,
            Step::Idle => {
                wait(input, None);
            }
            Step::Write(piece) => match pty.write(&piece) {
                Ok(n) => written(input, n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // A full pty whose program has gone reports a hang-up, not
                // room: waiting for room again would spin.
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        && wait(input, Some(pty.as_raw_fd())) => {}
                Err(_) => {
                    // The pty is gone, or the program with it: nothing
                    // will ever be read.
                    let mut queue = input.queue.lock_ok();
                    queue.broken = true;
                    queue.drop_all();
                    drop(queue);
                    // Until stopped.
                    while !matches!(next_step(input), Step::Stop) {
                        wait(input, None);
                    }
                    return;
                }
            },
        }
    }
}

fn write_plain(input: &Input, mut writer: Box<dyn Write + Send>) {
    loop {
        match next_step(input) {
            Step::Stop => return,
            Step::Idle => {
                wait(input, None);
            }
            Step::Write(piece) => {
                if writer
                    .write_all(&piece)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    let mut queue = input.queue.lock_ok();
                    queue.broken = true;
                    queue.drop_all();
                    return;
                }
                written(input, piece.len());
            }
        }
    }
}

/// Waits until the thread is woken or, with `pty`, the pty takes input
/// again; no longer than a set stop allows. False when the pty hung up or
/// failed instead.
fn wait(input: &Input, pty: Option<RawFd>) -> bool {
    let mut fds = [
        libc::pollfd {
            fd: input.woken.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: pty.unwrap_or(-1),
            events: libc::POLLOUT,
            revents: 0,
        },
    ];
    let timeout = wait_limit(input).map_or(-1, |left| {
        i32::try_from(left.as_millis().max(1)).unwrap_or(i32::MAX)
    });
    let count = if pty.is_some() { 2 } else { 1 };
    // SAFETY: fds is a valid array of at least `count` pollfds.
    let _ = unsafe { libc::poll(fds.as_mut_ptr(), count, timeout) };
    if fds[0].revents != 0 {
        input.drain_wakes();
    }
    let gone = libc::POLLHUP | libc::POLLERR | libc::POLLNVAL;
    fds[1].revents & libc::POLLOUT != 0 || fds[1].revents & gone == 0
}

/// Sets or clears `O_NONBLOCK` on the open file behind `fd`, which every
/// copy of it shares.
pub fn set_nonblocking(fd: RawFd, on: bool) -> io::Result<()> {
    // SAFETY: fcntl with F_GETFL/F_SETFL only reads and sets flags of a
    // descriptor the caller keeps open.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        let flags = if on {
            flags | libc::O_NONBLOCK
        } else {
            flags & !libc::O_NONBLOCK
        };
        if libc::fcntl(fd, libc::F_SETFL, flags) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flood of single keys into a pane that reads nothing: what waits
    /// is gathered into few chunks, so the memory it takes is the bytes
    /// and not an allocation per key (measured: 2 MB of keys held 130 MB).
    #[test]
    fn single_keys_are_gathered_into_few_chunks() {
        let input = Input::new().unwrap();
        let keys = 1 << 20;
        for _ in 0..keys {
            input.push(b"k").unwrap();
        }
        let queue = input.queue.lock_ok();
        assert_eq!(queue.bytes, keys);
        assert!(
            queue.chunks.len() <= keys / PIECE + 2,
            "{} chunks for {keys} keys",
            queue.chunks.len()
        );
        assert!(queue.chunks.iter().flatten().all(|&b| b == b'k'));
    }
}
