//! What imkr's client shows its session on: instead of a terminal a grid,
//! which the window paints. The client writes and waits on threads of its
//! own, and one more unpacks pictures; the window only ever takes the lock
//! to read.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use futures::channel::mpsc::UnboundedSender;
use imkr::embed::Surface;
use imkr::embed::clipboard::{Osc52Scanner, copied};
use imkr::embed::event::Event;
use imkr::embed::graphics::{Chunk, Scanner};
use imkr::embed::grid::Parser;

use crate::pictures::{Pictures, Place, Shown};

/// Of a picture's command that has not ended. imkr sends pictures in pieces
/// of 4 KB; the rest of a longer one is not worth keeping.
const LONGEST_COMMAND: usize = 1 << 20;

/// What the window hears from the client.
#[derive(Debug, PartialEq, Eq)]
pub enum Told {
    /// There is another picture. Not said again before the window looked.
    Picture,
    /// Text for the clipboard, copied in the session.
    Copied(String),
    /// The client ended; with a reason if the user did not want that.
    Ended(Option<String>),
}

/// The size the window has, in cells and a cell's in the screen's pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    pub cols: u16,
    pub rows: u16,
    pub cell: (u16, u16),
}

pub struct Screen {
    seen: Arc<Seen>,
    /// Wakes the thread that unpacks, and ends it with the screen.
    unpack: SyncSender<()>,
    room: Mutex<Room>,
    /// Gone once the client gave the screen back: then nothing more is
    /// typed, and a `next_event` that waits ends.
    typed: Mutex<Option<Sender<Event>>>,
    events: Mutex<Receiver<Event>>,
    /// How many of them nobody took yet.
    waiting: AtomicUsize,
}

/// What the window paints, and how it hears of it.
struct Seen {
    grid: Mutex<Grid>,
    window: UnboundedSender<Told>,
    /// The window was told of a picture it has not looked at.
    told: AtomicBool,
}

struct Grid {
    parser: Parser,
    copies: Osc52Scanner,
    commands: Scanner,
    pictures: Pictures,
    /// When the picture shown last was complete.
    drawn: Instant,
}

/// A lock whose holder panicked still holds a grid to paint.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Screen {
    pub fn new(room: Room, window: UnboundedSender<Told>) -> Self {
        let (typed, events) = channel();
        // One is enough: whoever is woken looks at all there is.
        let (unpack, woken) = sync_channel(1);
        let seen = Arc::new(Seen {
            grid: Mutex::new(Grid {
                parser: Parser::new(room.rows, room.cols, 0),
                copies: Osc52Scanner::default(),
                commands: Scanner::default(),
                pictures: Pictures::default(),
                drawn: Instant::now(),
            }),
            window,
            told: AtomicBool::new(false),
        });
        // Held only while it works, so the pictures go with the screen.
        let held = Arc::downgrade(&seen);
        thread::spawn(move || {
            while woken.recv().is_ok() {
                let Some(seen) = held.upgrade() else {
                    return;
                };
                seen.unpack();
            }
        });
        Self {
            seen,
            unpack,
            room: Mutex::new(room),
            typed: Mutex::new(Some(typed)),
            events: Mutex::new(events),
            waiting: AtomicUsize::new(0),
        }
    }

    /// Hands `event` to the session. Without one left it goes nowhere.
    pub fn send(&self, event: Event) {
        if let Some(typed) = &*lock(&self.typed) {
            // Before it is there to be taken.
            self.waiting.fetch_add(1, Ordering::Release);
            let _ = typed.send(event);
        }
    }

    /// The window has `room` now. Whether that is news.
    pub fn resize(&self, room: Room) -> bool {
        if std::mem::replace(&mut *lock(&self.room), room) == room {
            return false;
        }
        lock(&self.seen.grid).parser.set_size(room.rows, room.cols);
        self.send(Event::Resize(room.cols, room.rows));
        true
    }

    /// Reads the picture as it is now, and when it was complete.
    pub fn look<T>(&self, read: impl FnOnce(&Parser, Instant) -> T) -> T {
        // Before the lock: a picture that comes after it is told again.
        self.seen.told.store(false, Ordering::Release);
        let grid = lock(&self.seen.grid);
        read(&grid.parser, grid.drawn)
    }

    /// The pictures to paint over it, and where.
    pub fn pictures(&self) -> Vec<(Place, Shown)> {
        let grid = lock(&self.seen.grid);
        grid.pictures.shown(grid.parser.size())
    }

    /// The client ended, for `reason` if the user did not want it.
    pub fn ended(&self, reason: Option<String>) {
        let _ = self.seen.window.unbounded_send(Told::Ended(reason));
    }

    fn show(&self, written: &[u8]) {
        let (copies, pictures) = {
            let mut grid = lock(&self.seen.grid);
            let pictures = grid.write(written);
            // What a terminal would answer. Nobody asks here, and it must
            // not pile up.
            drop(grid.parser.answers());
            grid.drawn = Instant::now();
            (grid.copies.feed(written), pictures)
        };
        if pictures {
            let _ = self.unpack.try_send(());
        }
        for text in copies.iter().filter_map(|copy| copied(copy)) {
            if !text.is_empty() {
                let _ = self.seen.window.unbounded_send(Told::Copied(text));
            }
        }
        self.seen.tell();
    }
}

impl Seen {
    /// Unpacks what is to be seen, one after the other. It takes a while, and
    /// what the session writes meanwhile is shown: what is next is asked
    /// anew each time.
    fn unpack(&self) {
        loop {
            let job = lock(&self.grid).pictures.next_job();
            if let Some(job) = &job {
                let unpacked = job.run();
                lock(&self.grid).pictures.done(job, unpacked);
            }
            // Also that there is no room for one.
            self.tell();
            if job.is_none() {
                return;
            }
        }
    }

    fn tell(&self) {
        if !self.told.swap(true, Ordering::AcqRel) {
            let _ = self.window.unbounded_send(Told::Picture);
        }
    }
}

impl Grid {
    /// Whether there was anything about pictures in it.
    fn write(&mut self, written: &[u8]) -> bool {
        let mut pictures = false;
        for chunk in self.commands.feed(written) {
            match chunk {
                Chunk::Text(text) => {
                    self.parser.process(&text);
                    if clears(&text) {
                        self.pictures.cleared();
                    }
                }
                Chunk::Graphics(command) => {
                    pictures = true;
                    let cursor = self.parser.cursor_position();
                    self.pictures.command(&command, cursor);
                }
            }
        }
        self.commands.shorten(LONGEST_COMMAND);
        if pictures {
            self.pictures.settle();
        }
        pictures
    }
}

/// Whether `text` clears the screen, which takes pictures along.
fn clears(text: &[u8]) -> bool {
    text.windows(4).any(|four| four == b"\x1b[2J")
}

impl Surface for Screen {
    fn open(&self) -> io::Result<()> {
        Ok(())
    }

    fn close(&self) {
        *lock(&self.typed) = None;
    }

    fn output(&self) -> Box<dyn Write + '_> {
        Box::new(Output {
            screen: self,
            written: Vec::new(),
        })
    }

    fn size(&self) -> io::Result<(u16, u16)> {
        let room = lock(&self.room);
        Ok((room.cols, room.rows))
    }

    fn cell(&self) -> Option<(u16, u16)> {
        Some(lock(&self.room).cell)
    }

    fn graphics(&self) -> bool {
        true
    }

    fn next_event(&self) -> io::Result<Event> {
        let event = lock(&self.events).recv().map_err(io::Error::other)?;
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        Ok(event)
    }

    /// Typed for the picture there was then: on the way to another session
    /// it must not answer what imkr asks.
    fn behind(&self) -> bool {
        self.waiting.load(Ordering::Acquire) > 0
    }

    fn can_ask(&self) -> bool {
        false
    }

    fn ask(&self, _question: &str) -> io::Result<Option<String>> {
        Ok(None)
    }
}

/// Gathers what the client writes until the picture is whole.
struct Output<'a> {
    screen: &'a Screen,
    written: Vec<u8>,
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.written.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.written.is_empty() {
            self.screen.show(&self.written);
            self.written.clear();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Room, Screen, Told};
    use crate::pictures::{Place, Shown};
    use base64::Engine;
    use base64::prelude::BASE64_STANDARD;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use futures::channel::mpsc::{UnboundedReceiver, unbounded};
    use imkr::embed::Surface;
    use imkr::embed::event::Event;
    use std::io::Write;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const ROOM: Room = Room {
        cols: 20,
        rows: 4,
        cell: (9, 18),
    };

    fn screen() -> (Arc<Screen>, UnboundedReceiver<Told>) {
        let (tell, told) = unbounded();
        (Arc::new(Screen::new(ROOM, tell)), told)
    }

    fn written(screen: &Screen, bytes: &[u8]) {
        let mut out = screen.output();
        out.write_all(bytes).unwrap();
        out.flush().unwrap();
    }

    /// What there is to see once something is.
    fn unpacked(screen: &Screen) -> Vec<(Place, Shown)> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let pictures = screen.pictures();
            if !pictures.is_empty() {
                return pictures;
            }
            assert!(Instant::now() < until, "no picture");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A session with a large picture in one pane goes on in the others.
    #[test]
    fn nothing_waits_for_a_picture_to_be_unpacked() {
        let (screen, mut told) = screen();
        // 64 MiB, which takes a while.
        let packed = {
            let mut out = ZlibEncoder::new(Vec::new(), Compression::fast());
            out.write_all(&vec![0; 4096 * 4096 * 4]).unwrap();
            BASE64_STANDARD.encode(out.finish().unwrap())
        };
        let sent = format!("\x1b_Ga=t,i=1,f=32,s=4096,v=4096,o=z;{packed}\x1b\\");
        written(&screen, sent.as_bytes());
        written(&screen, b"\x1b_Ga=p,i=1,p=1,c=2,r=1,C=1\x1b\\");
        written(&screen, b"goes on");
        assert_eq!(screen.look(|grid, _| grid.contents()).trim(), "goes on");
        assert!(screen.pictures().is_empty(), "it was waited for");
        while told.try_recv().is_ok() {}
        assert!(matches!(unpacked(&screen)[..], [(_, Shown::Picture(_))]));
        let until = Instant::now() + Duration::from_secs(5);
        while told.try_recv().is_err() {
            assert!(Instant::now() < until, "the window does not know");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Written faster than it is unpacked, looked at meanwhile, and however
    /// that falls out: what was written last is what is seen in the end.
    #[test]
    fn the_last_of_many_pictures_is_seen_in_the_end() {
        let (screen, _told) = screen();
        for round in 0..60_u8 {
            for value in [round, 255 - round] {
                let side = 64 + 8 * usize::from(round % 16);
                let data = BASE64_STANDARD.encode(vec![value; side * side * 3]);
                let id = value % 3 + 1;
                let sent = format!(
                    "\x1b_Ga=t,i={id},f=24,s={side},v={side};{data}\x1b\\\x1b_Ga=d\x1b\\\
                     \x1b_Ga=p,i={id},p=1,c=2,r=1,C=1\x1b\\"
                );
                written(&screen, sent.as_bytes());
                let _ = screen.pictures();
            }
            let last = 255 - round;
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                let pictures = screen.pictures();
                let seen = pictures.first().map(|(_, shown)| match shown {
                    Shown::Picture(picture) => picture.as_bytes(0).unwrap()[0],
                    Shown::Refused(why) => panic!("{why:?}"),
                });
                if seen == Some(last) {
                    break;
                }
                assert!(Instant::now() < until, "round {round}: {seen:?}");
                std::thread::yield_now();
            }
        }
    }

    /// A window that is closed leaves no thread and no pictures behind.
    #[test]
    fn what_unpacks_ends_with_the_screen() {
        let (screen, _told) = screen();
        let data = BASE64_STANDARD.encode(vec![7; 3]);
        let sent = format!("\x1b_Ga=T,i=1,f=24,s=1,v=1,c=2,r=1;{data}\x1b\\");
        written(&screen, sent.as_bytes());
        let seen = Arc::downgrade(&screen.seen);
        drop(screen);
        let until = Instant::now() + Duration::from_secs(5);
        while seen.strong_count() > 0 {
            assert!(Instant::now() < until, "it is still held");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_picture_is_taken_out_of_what_is_written() {
        let (screen, _told) = screen();
        written(&screen, b"\x1b[3;4Hbefore\x1b_Ga=t,i=7,f=24,s=1,v=1,q=2;AQ");
        assert!(screen.pictures().is_empty());
        written(
            &screen,
            b"ID\x1b\\\x1b7\x1b[2;5H\x1b_Ga=p,i=7,p=1,c=2,r=1,C=1,q=2\x1b\\\x1b8after",
        );
        let text = screen.look(|grid, _| grid.contents());
        assert_eq!(text.trim_start_matches('\n'), "   beforeafter");
        let pictures = unpacked(&screen);
        let (place, shown) = &pictures[0];
        assert_eq!((place.row, place.col, place.cols, place.rows), (1, 4, 2, 1));
        assert!(matches!(shown, Shown::Picture(_)), "{shown:?}");
        // imkr clears the screen and draws it anew, pictures included.
        written(&screen, b"\x1b[H\x1b[2J");
        assert!(screen.pictures().is_empty());
    }

    /// Nothing of a command is shown before its end, which may never come.
    #[test]
    fn a_command_without_end_is_not_kept() {
        let (screen, _told) = screen();
        let held = || super::lock(&screen.seen.grid).commands.room();
        written(&screen, b"\x1b_Ga=t,i=1,f=100;");
        let piece = vec![b'A'; 300 << 10];
        for _ in 0..10 {
            written(&screen, &piece);
            assert!(held() <= super::LONGEST_COMMAND * 2, "{}", held());
        }
        written(&screen, b"AAAA\x1b\\goes on");
        assert_eq!(screen.look(|grid, _| grid.contents()).trim(), "goes on");
    }

    /// Waits for an event elsewhere, and says whether there was none.
    fn ends(screen: &Arc<Screen>) -> std::sync::mpsc::Receiver<bool> {
        let (say, said) = std::sync::mpsc::channel();
        let waiting = Arc::clone(screen);
        std::thread::spawn(move || say.send(waiting.next_event().is_err()));
        said
    }

    /// A program that prints without end must not queue up a picture each.
    #[test]
    fn the_window_is_told_once_until_it_looks() {
        let (screen, mut told) = screen();
        let mut out = screen.output();
        out.write_all(b"half a pic").unwrap();
        assert!(told.try_recv().is_err(), "not whole yet");
        out.write_all(b"ture").unwrap();
        out.flush().unwrap();
        written(&screen, b"\r\nmore");
        assert_eq!(told.try_recv().unwrap(), Told::Picture);
        assert!(told.try_recv().is_err(), "said twice");
        let shown = screen.look(|grid, _| grid.contents());
        assert_eq!(shown, "half a picture\nmore");
        written(&screen, b"!");
        assert_eq!(told.try_recv().unwrap(), Told::Picture);
    }

    #[test]
    fn a_copy_reaches_the_window_and_a_request_to_read_gets_nothing() {
        let (screen, mut told) = screen();
        // Split as the client may split it.
        written(&screen, b"\x1b]52;c;aGVs");
        written(&screen, b"bG8=\x07");
        assert_eq!(told.try_recv().unwrap(), Told::Picture);
        assert_eq!(told.try_recv().unwrap(), Told::Copied("hello".into()));
        written(
            &screen,
            b"\x1b]52;c;?\x07\x1b]52;c;\x07\x1b]10;?\x07\x1b[6n",
        );
        assert!(told.try_recv().is_err());
        // Nor is anything typed back into the session.
        let answer = ends(&screen);
        assert!(answer.recv_timeout(Duration::from_millis(100)).is_err());
        screen.close();
        assert!(answer.recv_timeout(Duration::from_secs(10)).unwrap());
    }

    #[test]
    fn a_new_size_is_sent_once() {
        let (screen, _told) = screen();
        assert!(!screen.resize(ROOM));
        let wide = Room { cols: 30, ..ROOM };
        assert!(screen.resize(wide));
        assert!(!screen.resize(wide));
        assert_eq!(screen.next_event().unwrap(), Event::Resize(30, 4));
        assert_eq!(screen.size().unwrap(), (30, 4));
        assert_eq!(screen.look(|grid, _| grid.size()), (4, 30));
        // Other pixels, the same cells: imkr asks for them on a resize.
        assert!(screen.resize(Room {
            cell: (18, 36),
            ..wide
        }));
        assert_eq!(screen.next_event().unwrap(), Event::Resize(30, 4));
        assert_eq!(screen.cell(), Some((18, 36)));
    }

    /// imkr dates what the user typed by this: nothing typed earlier may
    /// answer a question that came up since.
    #[test]
    fn what_waits_from_earlier_is_said() {
        let (screen, _told) = screen();
        assert!(!screen.behind());
        screen.send(Event::Paste("one".into()));
        screen.send(Event::Paste("two".into()));
        for left in [true, false] {
            assert!(screen.behind());
            screen.next_event().unwrap();
            assert_eq!(screen.behind(), left);
        }
        screen.close();
        screen.send(Event::Paste("three".into()));
        assert!(!screen.behind());
    }

    /// A `next_event` that waits ends with the client, or its thread and
    /// everything it holds would stay.
    #[test]
    fn closed_it_hears_nothing_more() {
        let (screen, _told) = screen();
        let answer = ends(&screen);
        screen.close();
        assert!(answer.recv_timeout(Duration::from_secs(10)).unwrap());
        screen.send(Event::Resize(1, 1));
        assert!(screen.next_event().is_err());
    }
}
