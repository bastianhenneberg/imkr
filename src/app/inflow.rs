//! How much of one connection's input may wait in the server's queue.
//!
//! Every connection has a thread that reads its messages and queues them
//! for the main loop. When the main loop falls behind (a pane that does not
//! read its input blocks it) and the other side keeps sending (a terminal
//! whose input never ends), that queue would grow without end. The thread
//! instead waits while `LIMIT` bytes of the connection are queued; it stops
//! reading, the socket fills, the client's writes block and so does its
//! reading of the terminal: the sender is slowed down, not the machine
//! filled.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::{Condvar, Mutex};

use crate::locks::Recover;

/// Bytes of one connection that may wait in the queue. A single message
/// larger than this (a big paste, up to a frame's 16 MiB) still goes in,
/// alone.
pub(super) const LIMIT: usize = 1 << 20;

/// What a queued message costs beyond its bytes on the wire: the event
/// around it and the allocations, so a flood of tiny keys is bounded too.
pub(super) const OVERHEAD: usize = 256;

#[derive(Default)]
struct Queued {
    bytes: usize,
    /// The weight of each queued message, oldest first.
    weights: VecDeque<usize>,
    closed: bool,
}

/// The queued bytes of one connection.
#[derive(Default)]
pub(super) struct Inflow {
    queued: Mutex<Queued>,
    room: Condvar,
}

impl Inflow {
    /// Waits until a message of `bytes` fits, then counts it as queued.
    /// Returns false when the connection was closed meanwhile.
    pub(super) fn admit(&self, bytes: usize) -> bool {
        let weight = bytes + OVERHEAD;
        let mut queued = self.queued.lock_ok();
        while !queued.closed && queued.bytes > 0 && queued.bytes + weight > LIMIT {
            queued = self
                .room
                .wait(queued)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        if queued.closed {
            return false;
        }
        queued.bytes += weight;
        queued.weights.push_back(weight);
        true
    }

    /// The main loop took the oldest queued message.
    pub(super) fn taken(&self) {
        let mut queued = self.queued.lock_ok();
        if let Some(weight) = queued.weights.pop_front() {
            queued.bytes -= weight;
            self.room.notify_all();
        }
    }

    /// The connection is gone: a waiting reader gives up.
    pub(super) fn close(&self) {
        self.queued.lock_ok().closed = true;
        self.room.notify_all();
    }

    #[cfg(test)]
    pub(super) fn queued(&self) -> usize {
        self.queued.lock_ok().bytes
    }
}

/// Counts the bytes read through it.
pub(super) struct Counted<R> {
    pub(super) inner: R,
    pub(super) read: usize,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn a_full_queue_holds_the_reader_until_the_main_loop_takes() {
        let inflow = Arc::new(Inflow::default());
        let small = 1000;
        let fit = LIMIT / (small + OVERHEAD);
        for _ in 0..fit {
            assert!(inflow.admit(small));
        }
        let (done, admitted) = mpsc::channel();
        let reader = Arc::clone(&inflow);
        thread::spawn(move || {
            let _ = done.send(reader.admit(small));
        });
        assert!(
            admitted.recv_timeout(Duration::from_millis(300)).is_err(),
            "the reader went on with {} bytes queued",
            inflow.queued()
        );
        inflow.taken();
        assert_eq!(admitted.recv_timeout(Duration::from_secs(5)), Ok(true));
        assert!(inflow.queued() <= LIMIT);
    }

    /// A client that sends keys without end, to a server whose main loop
    /// takes none: what waits in the queue stays bounded, the client's
    /// writes block, and once the main loop takes, reading goes on.
    #[test]
    fn a_flooding_client_is_held_at_the_socket() {
        use crate::protocol::ClientMsg;
        use ratatui::crossterm::event::{Event, KeyCode, KeyEvent};
        use std::os::unix::net::UnixStream;
        use std::sync::atomic::{AtomicBool, Ordering};

        let (mut app, rx) = crate::app::App::for_test();
        let (mut client, server) = UnixStream::pair().unwrap();
        app.connect(server).unwrap();
        client
            .set_write_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let held = Arc::new(AtomicBool::new(false));
        let writer_held = Arc::clone(&held);
        let key = ClientMsg::Event(Event::Key(KeyEvent::from(KeyCode::Null)));
        let flood = thread::spawn(move || {
            // 64 MiB of keys at most, far past the limit and the socket.
            let mut frame = Vec::new();
            key.write_to(&mut frame).unwrap();
            for _ in 0..(64 << 20) / frame.len() {
                if key.write_to(&mut client).is_err() {
                    writer_held.store(true, Ordering::SeqCst);
                    break;
                }
            }
            client
        });
        let client = flood.join().unwrap();
        assert!(held.load(Ordering::SeqCst), "the client was never held");
        let queued: Vec<_> = rx.try_iter().collect();
        let bound = LIMIT / OVERHEAD + 1;
        assert!(
            queued.len() <= bound,
            "{} keys queued, more than {bound}",
            queued.len()
        );
        // The main loop takes them: the connection is read again.
        for event in queued {
            app.handle(event);
        }
        let more = rx.recv_timeout(Duration::from_secs(5));
        assert!(more.is_ok(), "reading did not go on");
        drop(client);
    }

    #[test]
    fn a_message_larger_than_the_limit_goes_in_alone() {
        let inflow = Inflow::default();
        assert!(inflow.admit(16 << 20));
        inflow.taken();
        assert_eq!(inflow.queued(), 0);
    }

    #[test]
    fn closing_frees_a_waiting_reader() {
        let inflow = Arc::new(Inflow::default());
        assert!(inflow.admit(LIMIT));
        let reader = Arc::clone(&inflow);
        let waiting = thread::spawn(move || reader.admit(1));
        thread::sleep(Duration::from_millis(50));
        inflow.close();
        assert!(!waiting.join().unwrap());
    }
}
