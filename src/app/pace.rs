//! How much image data may be on the way to a client at once.
//!
//! What the server has written is not what the client has: between them lie
//! the socket, `imkr proxy`, ssh and the network, and on a slow line all of
//! them fill up. An echo written after that waits until they are empty. So
//! the server marks the parts of its images, the client confirms each mark
//! once it has written what came before, and only a window of unconfirmed
//! bytes is on the way. The window follows the time a mark takes: it grows
//! while that stays near the shortest seen, and shrinks once parts queue up.

use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The window at the start, and never less: 64 ms of a line of 256 KB/s.
const SMALLEST: usize = 16 << 10;

/// The largest window. What a client that stopped confirming can have been
/// sent, and well below what its outbox takes.
const LARGEST: usize = 1 << 20;

/// How long parts may queue on the way, and with them the echo of a key.
const QUEUED: Duration = Duration::from_millis(50);

/// After this long with nothing on the way the line is measured anew.
const IDLE: Duration = Duration::from_secs(1);

/// A part on its way to the client.
struct Part {
    mark: u32,
    bytes: usize,
    sent: Instant,
    /// The window was full with it. Only then does a quick confirmation say
    /// that more would fit.
    filled: bool,
}

pub(super) struct Pace {
    window: usize,
    /// The shortest time a mark took on this line.
    shortest: Option<Duration>,
    unconfirmed: VecDeque<Part>,
    next: u32,
    /// The first mark sent with the window as it is now: what was sent
    /// before says nothing about it.
    judged_from: u32,
    last_sent: Option<Instant>,
}

/// The first mark. Not always the same: after an update a client still
/// confirms marks of the server before, which are not to be taken for ours.
fn first_mark() -> u32 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let micros = now.map_or(0, |now| now.as_micros());
    // Far from where marks start over.
    u32::try_from(micros & 0x3fff_ffff).unwrap_or(0)
}

impl Default for Pace {
    fn default() -> Self {
        let first = first_mark();
        Self {
            window: SMALLEST,
            shortest: None,
            unconfirmed: VecDeque::new(),
            next: first,
            judged_from: first,
            last_sent: None,
        }
    }
}

impl Pace {
    /// How large the next part may be, `None` while the window is full.
    pub(super) fn room(&mut self, now: Instant) -> Option<usize> {
        let rested = self.last_sent.is_some_and(|at| now - at > IDLE);
        if rested && self.unconfirmed.is_empty() {
            self.window = SMALLEST;
            self.shortest = None;
        }
        (!self.full()).then_some(self.window / 4)
    }

    /// Full with less than a part's room left, so that the last one is not
    /// a tiny one.
    fn full(&self) -> bool {
        let under_way: usize = self.unconfirmed.iter().map(|p| p.bytes).sum();
        under_way + self.window / 4 > self.window
    }

    /// A part of `bytes` goes out. The mark to send after it.
    pub(super) fn sent(&mut self, bytes: usize, now: Instant) -> u32 {
        let mark = self.next;
        self.next = self.next.wrapping_add(1);
        self.last_sent = Some(now);
        self.unconfirmed.push_back(Part {
            mark,
            bytes,
            sent: now,
            filled: false,
        });
        let full = self.full();
        if let Some(part) = self.unconfirmed.back_mut() {
            part.filled = full;
        }
        mark
    }

    /// Whether the client has not confirmed `mark` yet, by itself or with a
    /// later one.
    pub(super) fn waits_for(&self, mark: u32) -> bool {
        self.unconfirmed.iter().any(|p| p.mark == mark)
    }

    /// The client has written all up to `mark`. One that is not on the way
    /// (to the server before an update) says nothing.
    pub(super) fn confirmed(&mut self, mark: u32, now: Instant) {
        let Some(at) = self.unconfirmed.iter().position(|p| p.mark == mark) else {
            return;
        };
        let Some(part) = self.unconfirmed.drain(..=at).next_back() else {
            return;
        };
        let took = (now - part.sent).max(Duration::from_micros(1));
        let shortest = self.shortest.map_or(took, |s| s.min(took));
        self.shortest = Some(shortest);
        if mark < self.judged_from {
            return;
        }
        // At the size that queues parts for exactly `QUEUED` this is 1.
        let factor = (shortest + QUEUED).as_secs_f64() / took.as_secs_f64();
        if factor < 1.0 || part.filled {
            self.window = scaled(self.window, factor.clamp(0.5, 2.0));
            self.judged_from = self.next;
        }
    }
}

/// `window` times `factor`, within the bounds.
fn scaled(window: usize, factor: f64) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "at most twice `LARGEST`, and never negative"
    )]
    let scaled = (window as f64 * factor) as usize;
    scaled.clamp(SMALLEST, LARGEST)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends as fast as `pace` lets it over a line of `rate` bytes a second
    /// that takes `trip` there and back, for `secs`. What went through, and
    /// the longest a part waited behind others in the last half.
    fn over_a_line(pace: &mut Pace, rate: f64, trip: Duration, secs: u64) -> (usize, Duration) {
        let start = Instant::now();
        let end = start + Duration::from_secs(secs);
        let half = start + Duration::from_secs(secs) / 2;
        let (mut now, mut line_free) = (start, start);
        let mut under_way: VecDeque<(u32, Instant)> = VecDeque::new();
        let (mut through, mut longest) = (0, Duration::ZERO);
        while now < end {
            while let Some(bytes) = pace.room(now) {
                let mark = pace.sent(bytes, now);
                let starts = line_free.max(now);
                if now > half {
                    longest = longest.max(starts - now);
                }
                #[expect(clippy::cast_precision_loss, reason = "a part is small")]
                let takes = Duration::from_secs_f64(bytes as f64 / rate);
                line_free = starts + takes;
                under_way.push_back((mark, line_free + trip));
                through += bytes;
            }
            let (mark, at) = under_way.pop_front().unwrap();
            now = at;
            pace.confirmed(mark, now);
        }
        (through, longest)
    }

    #[test]
    fn on_a_slow_line_little_waits_and_the_line_is_used() {
        let mut pace = Pace::default();
        let (through, waited) =
            over_a_line(&mut pace, 256.0 * 1024.0, Duration::from_millis(30), 20);
        assert!(waited < Duration::from_millis(120), "{waited:?}");
        assert!(through > 20 * 256 * 1024 * 8 / 10, "{} KiB", through >> 10);
    }

    #[test]
    fn a_fast_line_with_a_long_way_gets_a_large_window() {
        let mut pace = Pace::default();
        over_a_line(&mut pace, 50e6, Duration::from_millis(100), 5);
        assert_eq!(pace.window, LARGEST);
    }

    /// A client that takes its first marks at once and then none.
    #[test]
    fn who_confirms_nothing_gets_no_more_than_the_window() {
        let mut pace = Pace::default();
        over_a_line(&mut pace, 1e9, Duration::from_micros(50), 1);
        let now = Instant::now() + Duration::from_secs(2);
        let mut sent = 0;
        for n in 0..1000 {
            let now = now + Duration::from_secs(n);
            while let Some(bytes) = pace.room(now) {
                pace.sent(bytes, now);
                sent += bytes;
            }
        }
        assert!(sent <= LARGEST, "{sent} bytes");
        assert_eq!(pace.room(now), None);
    }

    /// The same bytes take long now: a fast line that became a slow one.
    #[test]
    fn the_window_shrinks_when_parts_queue_up() {
        let mut pace = Pace::default();
        over_a_line(&mut pace, 1e9, Duration::from_micros(50), 1);
        assert_eq!(pace.window, LARGEST);
        let (_, waited) = over_a_line(&mut pace, 256.0 * 1024.0, Duration::from_millis(30), 20);
        assert!(waited < Duration::from_millis(120), "{waited:?}");
    }

    #[test]
    fn a_mark_that_is_not_on_the_way_changes_nothing() {
        let mut pace = Pace::default();
        let now = Instant::now();
        while let Some(bytes) = pace.room(now) {
            pace.sent(bytes, now);
        }
        pace.confirmed(pace.next, now);
        assert_eq!(pace.room(now), None);
    }

    /// An update: the client confirms to this server what the one before
    /// sent it.
    #[test]
    fn a_mark_of_the_server_before_says_nothing() {
        let now = Instant::now();
        let filled = || {
            let mut pace = Pace::default();
            let mut marks = Vec::new();
            while let Some(bytes) = pace.room(now) {
                marks.push(pace.sent(bytes, now));
            }
            (pace, marks)
        };
        let (_, before) = filled();
        std::thread::sleep(Duration::from_millis(5));
        let (mut pace, _) = filled();
        for mark in before {
            pace.confirmed(mark, now + Duration::from_secs(5));
        }
        assert_eq!(pace.room(now), None);
    }
}
