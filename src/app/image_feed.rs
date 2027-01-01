//! The images one client's terminal needs, given out in parts.
//!
//! As one block, 18 MiB of images kept the echo of every key waiting for
//! more than a minute on a slow line (#12237). Now each part is some whole
//! graphics commands, and the screen is drawn in between. What the protocol
//! asks for (kitty's "remote client" section): between the first and the
//! last command of an image there is text, but no other graphics command.
//! So what else there is to do waits for the end of an image, or ends it
//! early: any command that deletes aborts it, and it starts again later.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use crate::graphics::{self, Transmission};

use super::Placements;
use super::images::ImagesNow;

/// How much image data that its pane no longer keeps waits for a client,
/// the newest first. What the pane keeps is shared with it.
const ONLY_HERE: usize = 4 << 20;

/// The same as a number of images: tiny ones are work too.
const ONLY_HERE_IMAGES: usize = 4096;

/// How long an image that should show is missing before the screen says so.
const SAY_AFTER: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct ImageFeed {
    /// No images are shown: the setting is off, or the terminal cannot.
    off: bool,
    /// The terminal is to drop all it has, and what it was being sent.
    reset: bool,
    /// Every image the panes keep is to be queued again.
    refill: bool,
    /// Images the terminal needs, oldest first, one version of each.
    queue: VecDeque<Arc<Transmission>>,
    /// The image being sent, and how many of its bytes were.
    sending: Option<(Arc<Transmission>, usize)>,
    /// The terminal got part of an image and waits for the rest, which may
    /// not come: `sending` can be given up before the terminal is told.
    waits: bool,
    /// The image that was broken off for others to be put right, until it
    /// is through: once only, or a small one that keeps moving would hold
    /// it up for good.
    broken_off: Option<u32>,
    /// Images the terminal has whole.
    held: HashSet<u32>,
    /// Images no program can show anymore, which the terminal still has.
    gone: Vec<u32>,
    /// What the terminal shows, and where.
    shown: Placements,
    /// What it should show.
    wanted: Placements,
    /// `shown` is not what it should be.
    differs: bool,
    /// Since when images that should show are still to come.
    missing: HashMap<u32, Instant>,
}

impl ImageFeed {
    /// The terminal has none of the images, or none that can be relied on.
    pub(super) fn restart(&mut self) {
        *self = Self {
            reset: true,
            refill: true,
            differs: true,
            waits: self.waits,
            wanted: std::mem::take(&mut self.wanted),
            missing: std::mem::take(&mut self.missing),
            ..Self::default()
        };
    }

    /// Shows images or not. Off, the terminal loses those it has, and the
    /// rest of one is not sent on; on again, every image comes again.
    pub(super) fn turn(&mut self, on: bool) {
        if self.off == on {
            self.wanted.clear();
            self.restart();
            self.off = !on;
        }
    }

    /// Takes in what the panes have now. For every client at every frame,
    /// also one that is not drawn for: what is new is told only once.
    pub(super) fn take_in(&mut self, now: &ImagesNow) {
        if self.off {
            return;
        }
        if std::mem::take(&mut self.refill) {
            self.queue = now.kept.iter().cloned().collect();
            return;
        }
        let known = |image: u32| now.known.as_ref().is_none_or(|k| k.contains(&image));
        if now.known.is_some() {
            if let Some((image, _)) = self.sending.take_if(|(t, _)| !known(t.image)) {
                self.gone.push(image.image);
            }
            self.gone
                .extend(self.held.extract_if(|&image| !known(image)));
            self.queue.retain(|t| known(t.image));
        }
        if now.fresh.is_empty() {
            return;
        }
        // Of each image only the newest, and only so many.
        let kept: HashMap<u32, _> = now.kept.iter().map(|t| (t.image, t)).collect();
        let (mut images, mut bytes, mut number) = (HashSet::new(), 0, 0);
        let newest_first = self.queue.drain(..).chain(now.fresh.iter().cloned()).rev();
        let mut queue: VecDeque<_> = newest_first
            .filter(|t| known(t.image) && images.insert(t.image))
            .filter(|t| {
                if kept.get(&t.image).is_some_and(|k| Arc::ptr_eq(k, t)) {
                    return true;
                }
                bytes += t.len();
                number += 1;
                bytes <= ONLY_HERE && number <= ONLY_HERE_IMAGES
            })
            .collect();
        queue.make_contiguous().reverse();
        self.queue = queue;
    }

    /// Where images go in the window the client shows.
    pub(super) fn want(&mut self, wanted: Placements, now: Instant) {
        self.differs |= self.wanted != wanted;
        self.wanted = wanted;
        let images = self.wanted.keys().map(|&(image, _)| image);
        let missing: HashSet<u32> = images.filter(|i| !self.held.contains(i)).collect();
        self.missing.retain(|image, _| missing.contains(image));
        if missing.is_empty() {
            return;
        }
        for (image, _) in self.coming() {
            if missing.contains(&image) {
                self.missing.entry(image).or_insert(now);
            }
        }
        // What should show comes before the others.
        let shows = |t: &Arc<Transmission>| missing.contains(&t.image);
        if self.queue.iter().skip_while(|t| shows(t)).any(shows) {
            let (first, then): (VecDeque<_>, VecDeque<_>) = self.queue.drain(..).partition(shows);
            self.queue = first.into_iter().chain(then).collect();
        }
    }

    /// The images still to come, and how much of each was sent, of how much.
    fn coming(&self) -> HashMap<u32, (usize, usize)> {
        let queued = self.queue.iter().map(|t| (t.image, (0, t.len())));
        let sending = self.sending.iter().map(|(t, at)| (t.image, (*at, t.len())));
        // Of one that is there twice what is sent now counts.
        queued.chain(sending).collect()
    }

    /// What to say in the place of each image that is long in coming.
    pub(super) fn notes(&self, now: Instant) -> Vec<(Rect, String)> {
        let is_late = |since: &Instant| now - *since >= SAY_AFTER;
        if !self.missing.values().any(is_late) {
            return Vec::new();
        }
        let coming = self.coming();
        let late = |image| {
            let since = self.missing.get(image)?;
            is_late(since).then(|| coming.get(image).copied())?
        };
        let places = self.wanted.iter();
        places
            .filter_map(|((image, _), &(x, y, cols, rows))| {
                let (sent, all) = late(image)?;
                Some((Rect::new(x, y, cols, rows), note(sent, all)))
            })
            .collect()
    }

    /// The next commands for the terminal, with about `room` bytes of image
    /// data; with none only what can be done without. Empty when there is
    /// nothing to do.
    pub(super) fn next_part(&mut self, room: usize) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some((image, at)) = &self.sending {
            let (image, sent, left) = (image.image, *at, image.len() - at);
            if left > room && self.nothing_stays() {
                self.put_back();
            } else if left > room.max(sent)
                && self.broken_off != Some(image)
                && self.something_is_off()
            {
                self.broken_off = Some(image);
                self.put_back();
            }
        }
        if self.sending.is_none() && std::mem::take(&mut self.waits) {
            out.extend_from_slice(graphics::ABORT);
        }
        if std::mem::take(&mut self.reset) {
            out.extend_from_slice(graphics::DELETE_SHOWN);
        }
        loop {
            if let Some((image, at)) = &mut self.sending {
                let room = room.saturating_sub(out.len());
                if room == 0 {
                    return out;
                }
                let part = image.part(*at, room);
                out.extend_from_slice(part);
                *at += part.len();
                self.waits = *at < image.len();
                if self.waits {
                    return out;
                }
                let image = image.image;
                self.held.insert(image);
                self.broken_off.take_if(|broken| *broken == image);
                self.sending = None;
                self.place_image(image, &mut out);
            }
            for image in std::mem::take(&mut self.gone) {
                out.extend(graphics::delete_image(image));
                self.lost_its_places(image);
            }
            if std::mem::take(&mut self.differs) {
                self.place(&mut out);
            }
            if out.len() >= room {
                return out;
            }
            let Some(next) = self.queue.pop_front() else {
                return out;
            };
            // With its new data an image loses its places.
            self.held.remove(&next.image);
            self.lost_its_places(next.image);
            self.sending = Some((next, 0));
        }
    }

    /// Whether all that is shown has to go: a menu opened over it, or the
    /// client shows another window. That cannot wait for the end of an
    /// image. It ends one early only when something was shown, so always
    /// some image gets through before the next time.
    fn nothing_stays(&self) -> bool {
        !self.shown.is_empty() && !self.shown.keys().any(|k| self.wanted.contains_key(k))
    }

    /// Whether an image shows that should not, or not there. It is put right
    /// at once if what remains of the image being sent is more than what is
    /// sent twice for it, else after that.
    fn something_is_off(&self) -> bool {
        let mut shown = self.shown.iter();
        shown.any(|(key, at)| self.wanted.get(key) != Some(at))
    }

    /// The image being sent starts again later.
    fn put_back(&mut self) {
        if let Some((image, _)) = self.sending.take()
            && !self.queue.iter().any(|t| t.image == image.image)
        {
            self.queue.push_front(image);
        }
    }

    /// Moves the images the terminal has to where they should be.
    fn place(&mut self, out: &mut Vec<u8>) {
        let (wanted, held) = (&self.wanted, &self.held);
        self.shown.retain(|&(image, id), _| {
            let stays = wanted.contains_key(&(image, id)) && held.contains(&image);
            if !stays {
                out.extend(format!("\x1b_Ga=d,d=i,i={image},p={id},q=2\x1b\\").into_bytes());
            }
            stays
        });
        for (&key, &at) in wanted.iter().filter(|((image, _), _)| held.contains(image)) {
            if self.shown.insert(key, at) != Some(at) {
                out.extend(put(key, at));
            }
        }
    }

    /// Shows an image that just came where it should be.
    fn place_image(&mut self, image: u32, out: &mut Vec<u8>) {
        for (&key, &at) in self.wanted.range(places_of(image)) {
            out.extend(put(key, at));
            self.shown.insert(key, at);
        }
    }

    fn lost_its_places(&mut self, image: u32) {
        let places = self.shown.range(places_of(image));
        for key in places.map(|(&key, _)| key).collect::<Vec<_>>() {
            self.shown.remove(&key);
        }
    }

    #[cfg(test)]
    pub(super) fn all_sent(&self) -> bool {
        !self.refill && self.queue.is_empty() && self.sending.is_none()
    }

    /// The client leaves: what the terminal needs so that it does not wait
    /// for the rest of an image.
    pub(super) fn close(&mut self) -> Option<&'static [u8]> {
        self.queue.clear();
        self.sending = None;
        std::mem::take(&mut self.waits).then_some(graphics::ABORT)
    }
}

/// The keys of an image's places.
fn places_of(image: u32) -> std::ops::RangeInclusive<(u32, u32)> {
    (image, 0)..=(image, u32::MAX)
}

/// Saves the cursor, places the image without moving it, and restores it.
fn put((image, id): (u32, u32), (x, y, cols, rows): (u16, u16, u16, u16)) -> Vec<u8> {
    format!(
        "\x1b7\x1b[{};{}H\x1b_Ga=p,i={image},p={id},c={cols},r={rows},C=1,q=2\x1b\\\x1b8",
        y + 1,
        x + 1
    )
    .into_bytes()
}

/// `image: 1.2 of 3.0 MB`.
fn note(sent: usize, all: usize) -> String {
    let tenths = |bytes: usize| (bytes * 10) >> 20;
    let (sent_mb, all_mb) = (tenths(sent), tenths(all));
    if all_mb == 0 {
        return format!("image: {} of {} KB", sent >> 10, all >> 10);
    }
    let shown = |tenths: usize| format!("{}.{}", tenths / 10, tenths % 10);
    format!("image: {} of {} MB", shown(sent_mb), shown(all_mb))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::{Command, PaneGraphics};

    /// A terminal as strict as the protocol.
    #[derive(Default)]
    struct Terminal {
        images: HashMap<u32, Vec<u8>>,
        loading: Option<(u32, Vec<u8>)>,
        /// Images shown, by (image, placement).
        shows: HashSet<(u32, u32)>,
        /// How many images came whole.
        whole: usize,
    }

    impl Terminal {
        fn read(&mut self, commands: &[u8]) {
            let mut scanner = crate::graphics::Scanner::default();
            for chunk in scanner.feed(commands) {
                if let crate::graphics::Chunk::Graphics(body) = chunk {
                    self.command(&Command::parse(&body));
                }
            }
        }

        fn command(&mut self, cmd: &Command) {
            assert!(cmd.payload.len() <= 4096, "{} bytes", cmd.payload.len());
            assert!(!cmd.more() || cmd.payload.len().is_multiple_of(4));
            let image = cmd.number("i").unwrap_or_default();
            let place = (image, cmd.number("p").unwrap_or_default());
            match (cmd.action(), cmd.get("d")) {
                ("d", what) => {
                    // WezTerm does not end an image at a delete.
                    assert!(self.loading.is_none(), "deleted within an image");
                    match what {
                        Some("i") => drop(self.shows.remove(&place)),
                        Some("I") => {
                            self.images.remove(&image);
                            self.shows.retain(|s| s.0 != image);
                        }
                        Some("A") => self.shows.clear(),
                        what => panic!("{what:?}"),
                    }
                }
                ("p", _) => {
                    assert!(self.loading.is_none(), "placed within an image");
                    assert!(self.images.contains_key(&image), "no image {image}");
                    self.shows.insert(place);
                }
                // Ends one sent in part, and is nothing without one.
                ("t", _) if cmd.payload.is_empty() => {
                    assert_eq!((cmd.more(), cmd.get("q")), (false, Some("2")));
                    self.loading = None;
                }
                ("t", _) => {
                    if let Some((_, data)) = &mut self.loading {
                        assert!(cmd.keys.keys().all(|k| k == "m" || k == "q"), "{cmd:?}");
                        data.extend(&cmd.payload);
                    } else {
                        assert!(image > 0, "the rest of an image that was aborted");
                        self.images.remove(&image);
                        self.shows.retain(|s| s.0 != image);
                        self.loading = Some((image, cmd.payload.clone()));
                    }
                    if !cmd.more() {
                        self.images.extend(self.loading.take());
                        self.whole += 1;
                    }
                }
                (action, _) => panic!("{action}"),
            }
        }
    }

    /// A program's images, a client's feed and its terminal.
    struct World {
        program: PaneGraphics,
        feed: ImageFeed,
        terminal: Terminal,
        /// The placements are on the screen, not under a menu.
        open: bool,
    }

    impl World {
        fn new() -> Self {
            let mut program = PaneGraphics::default();
            program.enabled = true;
            program.cell = (10, 20);
            Self {
                program,
                feed: ImageFeed::default(),
                terminal: Terminal::default(),
                open: true,
            }
        }

        /// The program shows `data` as its image `id`; the terminal's id.
        fn shows(&mut self, id: u32, data: &[u8]) -> u32 {
            let mut body = format!("a=T,f=24,s=10,v=10,i={id};").into_bytes();
            body.extend(data);
            self.program.handle(&body, (0, 0));
            self.program.placements.last().unwrap().image
        }

        fn frame(&mut self) {
            let mut now = ImagesNow::default();
            if now.add(&mut self.program) {
                now.known = Some(self.program.known());
            }
            self.feed.take_in(&now);
            let places = self.program.placements.iter().filter(|_| self.open);
            let wanted = places.map(|p| ((p.image, p.id), (p.col, 0, p.cols, p.rows)));
            self.feed.want(wanted.collect(), Instant::now());
        }

        /// Sends one part; its size.
        fn part(&mut self, room: usize) -> usize {
            let part = self.feed.next_part(room);
            self.terminal.read(&part);
            part.len()
        }

        fn all(&mut self) {
            self.frame();
            while self.part(20_000) > 0 {}
        }
    }

    #[test]
    fn images_arrive_byte_for_byte_whatever_the_size_of_the_parts() {
        for room in [1, 5000, 1 << 16, 1 << 24] {
            let mut w = World::new();
            let sizes = [4, 4092, 4096, 4100, 300_000, 8];
            let data = |n: usize| -> Vec<u8> {
                let letters = (b'A'..=b'Z').cycle().skip(n);
                letters.take(sizes[n]).collect()
            };
            let images: Vec<u32> = (0..sizes.len())
                .map(|n| w.shows(u32::try_from(n).unwrap() + 1, &data(n)))
                .collect();
            w.frame();
            while w.part(room) > 0 {}
            for (n, image) in images.iter().enumerate() {
                assert!(w.terminal.images[image] == data(n), "{room}: image {n}");
            }
            assert_eq!(w.terminal.shows.len(), sizes.len());
        }
    }

    /// Padding ends a chunk of the program, it must not end up inside one.
    #[test]
    fn chunks_a_program_padded_stay_apart() {
        let mut w = World::new();
        let chunk = [vec![b'A'; 4099], b"=".to_vec()].concat();
        let start = [b"a=T,f=24,s=10,v=10,i=1,m=1;".to_vec(), chunk.clone()].concat();
        w.program.handle(&start, (0, 0));
        w.frame();
        assert_eq!(w.part(1 << 20), 0, "sent before it was whole");
        w.program
            .handle(&[b"m=0;".to_vec(), chunk.clone()].concat(), (0, 0));
        w.frame();
        let part = String::from_utf8(w.feed.next_part(1 << 20)).unwrap();
        assert_eq!(part.matches("AAA=\x1b\\").count(), 2, "{part}");
        w.terminal.read(part.as_bytes());
        let image = w.program.placements[0].image;
        assert!(w.terminal.images[&image] == [chunk.clone(), chunk].concat());
    }

    #[test]
    fn a_part_is_no_larger_than_asked_for() {
        let mut w = World::new();
        w.shows(1, &vec![b'A'; 1 << 20]);
        w.frame();
        for _ in 0..20 {
            let bytes = w.part(20_000);
            assert!((15_000..=20_000).contains(&bytes), "{bytes}");
        }
        assert_eq!(w.part(0), 0);
    }

    #[test]
    fn an_image_deleted_half_sent_is_not_sent_on() {
        let mut w = World::new();
        w.shows(1, &vec![b'A'; 1 << 20]);
        w.shows(2, &vec![b'B'; 1 << 20]);
        w.frame();
        w.part(20_000);
        w.program.handle(b"a=d,d=A", (0, 0));
        w.frame();
        let mut sent = 0;
        while let bytes @ 1.. = w.part(20_000) {
            sent += bytes;
        }
        assert!(sent < 1000, "{sent} bytes");
        assert!(w.terminal.loading.is_none() && w.terminal.images.is_empty());
    }

    /// A film on a slow line: what is under way gets through, and then the
    /// newest picture, not each one between.
    #[test]
    fn an_image_replaced_half_sent_is_finished_and_then_the_newest_sent() {
        let mut w = World::new();
        let image = w.shows(1, &vec![b'A'; 100_000]);
        w.frame();
        w.part(20_000);
        for letter in b'B'..=b'Y' {
            w.shows(1, &vec![letter; 100_000]);
            w.frame();
        }
        while w.part(20_000) > 0 {}
        assert_eq!(w.terminal.whole, 2);
        assert!(w.terminal.images[&image] == vec![b'Y'; 100_000]);
        assert_eq!(w.terminal.shows, [(image, 1)].into());
    }

    /// A small image scrolls while a large one comes: it must not stay over
    /// the text until that is through. But the large one gets through.
    #[test]
    fn an_image_that_moves_has_another_start_again_once() {
        let mut w = World::new();
        let small = w.shows(1, b"AAAA");
        w.all();
        let large = w.shows(2, &vec![b'B'; 200_000]);
        w.frame();
        w.part(20_000);
        w.program.placements[0].col = 9;
        w.frame();
        w.part(20_000);
        assert_eq!(w.feed.shown[&(small, 1)].0, 9);
        let mut sent = 20_000;
        for col in 10.. {
            w.program.placements[0].col = col;
            w.frame();
            let part = w.part(20_000);
            sent += part;
            if w.feed.held.contains(&large) {
                break;
            }
            assert_eq!(w.feed.shown[&(small, 1)].0, 9);
            assert!(sent < 220_000, "it starts again and again");
        }
        w.all();
        assert!(w.terminal.images[&large] == vec![b'B'; 200_000]);
        assert_eq!(w.terminal.shows.len(), 2);
    }

    /// One that was deleted goes as soon, with others staying.
    #[test]
    fn an_image_deleted_goes_while_another_comes() {
        let mut w = World::new();
        let small = w.shows(1, b"AAAA");
        w.shows(2, b"BBBB");
        w.all();
        w.shows(3, &vec![b'C'; 200_000]);
        w.frame();
        w.part(20_000);
        w.program.handle(b"a=d,d=I,i=1", (0, 0));
        w.frame();
        w.part(20_000);
        assert!(!w.terminal.shows.contains(&(small, 1)));
        w.all();
        assert_eq!(w.terminal.shows.len(), 2);
    }

    /// With most of the other one sent, waiting takes less than sending it
    /// again.
    #[test]
    fn an_image_that_moves_waits_for_the_end_of_one_nearly_through() {
        let mut w = World::new();
        let small = w.shows(1, b"AAAA");
        w.all();
        w.shows(2, &vec![b'B'; 200_000]);
        w.frame();
        w.part(120_000);
        w.program.placements[0].col = 9;
        w.frame();
        w.part(20_000);
        assert_eq!(w.feed.shown[&(small, 1)].0, 0);
        let mut rest = 0;
        while let bytes @ 1.. = w.part(20_000) {
            rest += bytes;
        }
        assert!(rest < 80_000, "{rest} bytes: it started again");
        assert_eq!(w.feed.shown[&(small, 1)].0, 9);
    }

    /// Else a picture covers the menu until another one is through.
    #[test]
    fn under_a_menu_images_go_at_once_and_the_one_under_way_starts_again() {
        let mut w = World::new();
        w.shows(1, b"AAAA");
        w.all();
        let large = w.shows(2, &vec![b'B'; 100_000]);
        w.frame();
        w.part(20_000);
        w.open = false;
        w.frame();
        w.part(0);
        assert!(w.terminal.shows.is_empty() && w.terminal.loading.is_none());
        w.all();
        assert!(w.terminal.images[&large] == vec![b'B'; 100_000]);
        w.open = true;
        w.all();
        assert_eq!(w.terminal.shows.len(), 2);
    }

    /// A new size, a new client, an update.
    #[test]
    fn after_a_restart_every_image_comes_again() {
        let mut w = World::new();
        let images = [1, 2].map(|id| w.shows(id, &vec![b'A'; 100_000]));
        w.frame();
        w.part(120_000);
        w.feed.restart();
        w.terminal.images.clear();
        w.all();
        assert!(images.iter().all(|i| w.terminal.images[i].len() == 100_000));
        assert_eq!(w.terminal.shows.len(), 2);
    }

    #[test]
    fn what_shows_comes_before_what_is_further_up() {
        let mut w = World::new();
        w.shows(1, &vec![b'A'; 100_000]);
        let image = w.shows(2, &vec![b'B'; 100_000]);
        w.program.placements.remove(0);
        w.frame();
        w.part(120_000);
        assert!(w.terminal.shows.contains(&(image, 1)));
    }

    #[test]
    fn many_images_at_once_all_arrive() {
        let mut w = World::new();
        for id in 1..=50 {
            w.shows(id, &vec![b'A'; 10_000]);
        }
        w.all();
        assert_eq!(w.terminal.shows.len(), 50);
    }

    #[test]
    fn what_only_waits_for_this_client_is_bounded() {
        let mut w = World::new();
        for id in 1..=100 {
            w.shows(id, &vec![b'A'; 1 << 20]);
            w.frame();
        }
        let waiting: usize = w.feed.queue.iter().map(|t| t.len()).sum();
        let kept: usize = w.program.kept.iter().map(|t| t.len()).sum();
        assert!(waiting <= kept + ONLY_HERE, "{} MiB", waiting >> 20);
    }

    /// Tiny images cost next to no bytes, but each is looked at.
    #[test]
    fn the_number_of_images_that_wait_for_this_client_is_bounded() {
        let mut w = World::new();
        w.program.cell = (1, 1);
        for id in 1..=20_000 {
            w.program
                .handle(format!("a=t,f=24,s=1,v=1,i={id};AAAA").as_bytes(), (0, 0));
        }
        let start = Instant::now();
        for _ in 0..50 {
            w.frame();
        }
        assert!(w.feed.queue.len() <= ONLY_HERE_IMAGES + w.program.kept.len());
        assert_eq!(
            w.feed.queue.back().unwrap().image,
            w.program.kept.last().unwrap().image
        );
        // One after the other took minutes.
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
    }

    /// An image nobody can show anymore leaves the terminal, and only a look
    /// after something went has to find out which.
    #[test]
    fn what_a_program_can_no_longer_show_is_looked_for_only_when_something_went() {
        let mut w = World::new();
        let first = w.shows(1, b"AAAA");
        for id in 2..=40 {
            w.shows(id, b"BBBB");
        }
        let mut now = ImagesNow::default();
        assert!(!now.add(&mut w.program), "still named by their ids");
        w.program.fresh = now.fresh;
        w.all();
        assert!(w.terminal.images.contains_key(&first));
        w.program.handle(b"a=d,d=I,i=1", (0, 0));
        w.all();
        assert!(!w.terminal.images.contains_key(&first));
        // Without an id it goes once it is neither kept nor shown.
        w.program.handle(b"a=t,f=24,s=10,v=10;CCCC", (0, 0));
        let nameless = w.program.kept.last().unwrap().image;
        w.all();
        assert!(w.terminal.images.contains_key(&nameless));
        for id in 100..=140 {
            w.shows(id, b"DDDD");
        }
        w.all();
        assert!(!w.terminal.images.contains_key(&nameless));
    }

    /// Without an id, no longer kept, and its last place cleared with the
    /// screen: nobody can show it anymore.
    #[test]
    fn an_image_whose_last_place_is_cleared_leaves_the_terminal() {
        let mut w = World::new();
        w.program.handle(b"a=T,f=24,s=10,v=10;AAAA", (0, 0));
        let nameless = w.program.placements[0].image;
        for id in 1..=40 {
            w.program
                .handle(format!("a=t,f=24,s=10,v=10,i={id};BBBB").as_bytes(), (0, 0));
        }
        w.all();
        assert!(w.terminal.images.contains_key(&nameless));
        w.program.clear_screen(0, true);
        w.all();
        assert!(!w.terminal.images.contains_key(&nameless));
    }

    #[test]
    fn an_image_long_in_coming_is_told_with_how_far_it_is() {
        let mut w = World::new();
        w.shows(1, &vec![b'A'; 3 << 20]);
        w.frame();
        let now = Instant::now();
        assert_eq!(w.feed.notes(now), []);
        w.part(1_300_000);
        let notes = w.feed.notes(now + SAY_AFTER);
        assert_eq!(
            notes,
            [(Rect::new(0, 0, 1, 1), "image: 1.2 of 3.0 MB".into())]
        );
        while w.part(1 << 20) > 0 {}
        assert_eq!(w.feed.notes(now + SAY_AFTER), []);
    }
}
