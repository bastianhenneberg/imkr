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

/// Input queued as one piece.
struct Chunk {
    bytes: Vec<u8>,
    /// How long after everything before it is in the pty and read by the
    /// program it may go in: an Enter after a paste, so the program reads
    /// it as a key of its own.
    apart: Duration,
}

#[derive(Default)]
struct Queue {
    chunks: VecDeque<Chunk>,
    /// Bytes of the first chunk already written.
    done: usize,
    bytes: usize,
    /// Set to stop the thread, with the time until which it may still
    /// write what waits.
    stop: Option<Instant>,
    /// The pty is gone: writing it failed for good.
    broken: bool,
    /// Counts up whenever what waits is thrown away: a write that was under
    /// way then does not count against what came after.
    generation: u64,
}

impl Queue {
    fn drop_all(&mut self) -> usize {
        let dropped = self.bytes;
        self.chunks.clear();
        self.done = 0;
        self.bytes = 0;
        self.generation += 1;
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
        self.push_apart(bytes, Duration::ZERO)
    }

    /// `push`, written no sooner than `apart` after what is queued before
    /// it went into the pty and the program read it, and in a write of its
    /// own.
    pub fn push_apart(&self, bytes: &[u8], apart: Duration) -> Result<(), NotTaken> {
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
        // Never input that is to go apart, nor onto it.
        let joins = apart.is_zero()
            && queue.chunks.len() > 1
            && queue.chunks.back().is_some_and(|last| {
                last.apart.is_zero() && last.bytes.len() + bytes.len() <= PIECE
            });
        match queue.chunks.back_mut() {
            Some(last) if joins => last.bytes.extend_from_slice(bytes),
            _ => queue.chunks.push_back(Chunk {
                bytes: bytes.to_vec(),
                apart,
            }),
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
    /// Write this much of the first chunk, of the queue's generation.
    Write(Vec<u8>, u64),
    /// The first chunk goes apart from what was written before it.
    Apart(Duration),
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
        Some(chunk) if queue.done == 0 && !chunk.apart.is_zero() => Step::Apart(chunk.apart),
        // A piece at most: the queue is not held while the pty is written.
        Some(chunk) => {
            let end = chunk.bytes.len().min(queue.done + PIECE);
            Step::Write(chunk.bytes[queue.done..end].to_vec(), queue.generation)
        }
        None => Step::Idle,
    }
}

/// The first chunk waited long enough after what went before it.
fn apart_done(input: &Input) {
    if let Some(chunk) = input.queue.lock_ok().chunks.front_mut() {
        chunk.apart = Duration::ZERO;
    }
}

fn written(input: &Input, n: usize, generation: u64) {
    let mut queue = input.queue.lock_ok();
    // Thrown away meanwhile: what was written is no longer counted.
    if queue.generation != generation {
        return;
    }
    queue.done += n;
    queue.bytes = queue.bytes.saturating_sub(n);
    if queue
        .chunks
        .front()
        .is_some_and(|c| queue.done >= c.bytes.len())
    {
        queue.chunks.pop_front();
        queue.done = 0;
    }
}

/// The first check whether the program has read what is in the pty, and
/// the longest wait between two while it does not: a program that reads
/// nothing is asked a few times a second, not hundreds.
const READ_OUT_CHECK: Duration = Duration::from_millis(5);
const READ_OUT_CHECK_MAX: Duration = Duration::from_millis(100);

/// Input typed apart waits until the program has READ what went before it,
/// not only until it went into the pty: the pty holds several KiB, and a
/// program slow to read a long text read its last bytes up to 14ms after
/// they were written — the Enter 20ms after the write then came 6ms after
/// the text, and the program took both as one paste (#1974).
#[derive(Default)]
struct ReadOut {
    /// Since when the pty has been seen empty, at every check.
    empty_since: Option<Instant>,
    /// The wait until the next check while it is not.
    check: Option<Duration>,
}

#[derive(Debug, PartialEq, Eq)]
enum Due {
    Now,
    /// Not before this: then it is asked again.
    At(Instant),
}

impl ReadOut {
    /// When input `apart` may go in, with `unread` bytes still in the pty
    /// (`None`: cannot be asked, `apart` after the last write as before).
    fn due(
        &mut self,
        unread: Option<usize>,
        last_write: Instant,
        apart: Duration,
        now: Instant,
    ) -> Due {
        let due = match unread {
            None => last_write + apart,
            Some(0) => {
                self.check = None;
                let since = *self.empty_since.get_or_insert(now);
                since.max(last_write) + apart
            }
            Some(_) => {
                self.empty_since = None;
                let check = self
                    .check
                    .map_or(READ_OUT_CHECK, |c| (c * 2).min(READ_OUT_CHECK_MAX));
                self.check = Some(check);
                return Due::At(now + check);
            }
        };
        if now >= due {
            Due::Now
        } else if unread.is_some() {
            // Empty must hold for all of `apart`: the kernel moves what was
            // written on to the program's side in steps of its own, and a
            // moment between two may look empty.
            Due::At(due.min(now + READ_OUT_CHECK))
        } else {
            Due::At(due)
        }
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
    let mut last_write = Instant::now();
    let mut read_out = ReadOut::default();
    loop {
        match next_step(input) {
            Step::Stop => return,
            Step::Idle => {
                wait(input, None, None);
            }
            Step::Apart(apart) => {
                let now = Instant::now();
                let unread = crate::platform::unread_input(pty.as_raw_fd());
                match read_out.due(unread, last_write, apart, now) {
                    Due::Now => {
                        apart_done(input);
                        read_out = ReadOut::default();
                    }
                    Due::At(due) => {
                        wait(input, None, Some(due));
                    }
                }
            }
            Step::Write(piece, generation) => match pty.write(&piece) {
                Ok(n) => {
                    last_write = Instant::now();
                    written(input, n, generation);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // A full pty whose program has gone reports a hang-up, not
                // room: waiting for room again would spin.
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        && wait(input, Some(pty.as_raw_fd()), None) => {}
                Err(_) => {
                    // The pty is gone, or the program with it: nothing
                    // will ever be read.
                    let mut queue = input.queue.lock_ok();
                    queue.broken = true;
                    queue.drop_all();
                    drop(queue);
                    // Until stopped.
                    while !matches!(next_step(input), Step::Stop) {
                        wait(input, None, None);
                    }
                    return;
                }
            },
        }
    }
}

fn write_plain(input: &Input, mut writer: Box<dyn Write + Send>) {
    let mut last_write = Instant::now();
    loop {
        match next_step(input) {
            Step::Stop => return,
            Step::Idle => {
                wait(input, None, None);
            }
            Step::Apart(apart) => {
                let due = last_write + apart;
                if Instant::now() < due {
                    wait(input, None, Some(due));
                } else {
                    apart_done(input);
                }
            }
            Step::Write(piece, generation) => {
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
                last_write = Instant::now();
                written(input, piece.len(), generation);
            }
        }
    }
}

/// Waits until the thread is woken or, with `pty`, the pty takes input
/// again; no longer than a set stop allows, nor past `until`. False when
/// the pty hung up or failed instead.
fn wait(input: &Input, pty: Option<RawFd>, until: Option<Instant>) -> bool {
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
    let left = match (wait_limit(input), until) {
        (Some(stop), Some(until)) => {
            Some(stop.min(until.saturating_duration_since(Instant::now())))
        }
        (stop, until) => {
            stop.or_else(|| until.map(|u| u.saturating_duration_since(Instant::now())))
        }
    };
    let timeout = left.map_or(-1, |left| {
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

    /// A write that was under way while what waits was thrown away
    /// (`Pane::release` beside a writer that cannot be stopped,
    /// `Sink::Plain`) counts against nothing that came after it.
    #[test]
    fn a_write_under_way_when_the_queue_is_dropped_counts_for_nothing() {
        let input = Input::new().unwrap();
        input.push(b"old input").unwrap();
        let Step::Write(piece, generation) = next_step(&input) else {
            panic!("nothing to write");
        };
        assert_eq!(input.drop_all(), 9);
        input.push(b"new").unwrap();
        written(&input, piece.len(), generation);
        assert_eq!(input.queued(), 3);
        let Step::Write(piece, _) = next_step(&input) else {
            panic!("nothing to write");
        };
        assert_eq!(piece, b"new");
    }

    /// An Enter typed apart is a chunk of its own: nothing before it or
    /// after it is joined to it.
    #[test]
    fn input_apart_is_its_own_chunk_and_waits() {
        let input = Input::new().unwrap();
        input.push(b"first").unwrap();
        input.push(b"second").unwrap();
        input.push_apart(b"\r", Duration::from_millis(20)).unwrap();
        input.push(b"third").unwrap();
        let queue = input.queue.lock_ok();
        let chunks: Vec<(&[u8], bool)> = queue
            .chunks
            .iter()
            .map(|c| (c.bytes.as_slice(), c.apart.is_zero()))
            .collect();
        assert_eq!(
            chunks,
            [
                (&b"first"[..], true),
                (&b"second"[..], true),
                (&b"\r"[..], false),
                (&b"third"[..], true)
            ]
        );
    }

    /// The Enter after a text waits until the program has read the text
    /// and the pty then stood empty for `apart`; a pty that fills again
    /// starts the wait over (#1974).
    #[test]
    fn input_apart_waits_for_the_text_to_be_read() {
        let ms = Duration::from_millis;
        let apart = ms(20);
        let t0 = Instant::now();
        let mut read_out = ReadOut::default();
        // Written at t0, 14 KiB still unread at t0 + 20 ms: not yet.
        assert_eq!(
            read_out.due(Some(14 << 10), t0, apart, t0 + ms(20)),
            Due::At(t0 + ms(25))
        );
        // Read out at t0 + 25 ms: 20 ms from then, asked again meanwhile.
        assert_eq!(
            read_out.due(Some(0), t0, apart, t0 + ms(25)),
            Due::At(t0 + ms(30))
        );
        assert_eq!(
            read_out.due(Some(0), t0, apart, t0 + ms(40)),
            Due::At(t0 + ms(45))
        );
        assert_eq!(read_out.due(Some(0), t0, apart, t0 + ms(45)), Due::Now);
        // Filled again in between: from the next time it is empty.
        let mut read_out = ReadOut::default();
        assert_eq!(
            read_out.due(Some(0), t0, apart, t0 + ms(1)),
            Due::At(t0 + ms(6))
        );
        assert!(matches!(
            read_out.due(Some(100), t0, apart, t0 + ms(6)),
            Due::At(_)
        ));
        assert_eq!(
            read_out.due(Some(0), t0, apart, t0 + ms(30)),
            Due::At(t0 + ms(35))
        );
        assert_eq!(read_out.due(Some(0), t0, apart, t0 + ms(50)), Due::Now);
        // A pty that cannot be asked: `apart` after the last write.
        let mut read_out = ReadOut::default();
        assert_eq!(
            read_out.due(None, t0, apart, t0 + ms(1)),
            Due::At(t0 + apart)
        );
        assert_eq!(read_out.due(None, t0, apart, t0 + apart), Due::Now);
    }

    /// A program that reads nothing is asked less and less often, down to
    /// a few times a second, and quickly again once it read.
    #[test]
    fn a_program_that_reads_nothing_is_asked_seldom() {
        let t0 = Instant::now();
        let apart = Duration::from_millis(20);
        let mut read_out = ReadOut::default();
        let mut now = t0;
        let mut waits = Vec::new();
        for _ in 0..8 {
            let Due::At(next) = read_out.due(Some(1), t0, apart, now) else {
                panic!("went in unread");
            };
            waits.push((next - now).as_millis());
            now = next;
        }
        assert_eq!(waits, [5, 10, 20, 40, 80, 100, 100, 100]);
        assert_eq!(
            read_out.due(Some(0), t0, apart, now),
            Due::At(now + READ_OUT_CHECK)
        );
    }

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
        assert!(
            queue
                .chunks
                .iter()
                .flat_map(|c| &c.bytes)
                .all(|&b| b == b'k')
        );
    }
}
