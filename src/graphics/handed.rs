//! A pane's images as `imkr update` hands them over, so that the next
//! server shows them and the program can go on with them.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};

use super::{Command, NEXT_ID, PaneGraphics, Placement, Transmission, Unfinished};

/// The most image data that goes along, of all panes together: it is
/// written to memory in most places, and the session stands still until the
/// next server has read it.
pub const MOST: usize = 64 << 20;

/// What `pixel_size` needs of the payload.
const HEAD: usize = 32;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Handed {
    enabled: bool,
    cell: (u16, u16),
    /// The program's ids and the client's.
    ids: Vec<(u32, u32)>,
    /// Oldest first.
    kept: Vec<Image>,
    placements: Vec<Placement>,
    unfinished: Option<HandedUnfinished>,
    /// What the program has not been answered yet.
    replies: Vec<Text>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Image {
    id: u32,
    commands: Text,
}

#[derive(Debug, Serialize, Deserialize)]
struct HandedUnfinished {
    image: Image,
    first: Text,
    show: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Text(#[serde(with = "crate::upgrade::as_text")] Vec<u8>);

impl Image {
    fn of(transmission: &Transmission) -> Self {
        Self {
            id: transmission.image,
            commands: Text(transmission.bytes.clone()),
        }
    }

    fn transmission(&self) -> Transmission {
        let bytes = self.commands.0.clone();
        let end = b"\x1b\\";
        let ends = bytes.windows(end.len()).enumerate();
        Transmission {
            image: self.id,
            ends: ends
                .filter(|(_, window)| window == end)
                .map(|(at, _)| at + end.len())
                .collect(),
            bytes,
        }
    }
}

/// What `hand_over` takes the images of a pane from.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub graphics: &'a PaneGraphics,
    /// The rows above its screen.
    pub history: usize,
    /// Some of the image the program is still sending is lost: it cannot be
    /// finished.
    pub broken_off: bool,
}

/// The images of `panes`, as many as fit into `most` bytes: what shows on a
/// screen first, then the newest of each pane. Also how many did not fit.
pub fn hand_over(panes: &[Source], most: usize) -> (Vec<Handed>, usize) {
    let mut room = most;
    let mut left_out = 0;
    let mut take = |len: usize| {
        let fits = len <= room;
        if fits {
            room -= len;
        } else {
            left_out += 1;
        }
        fits
    };
    // One the program is still sending cannot be had from it again.
    let unfinished: Vec<_> = panes
        .iter()
        .map(|pane| {
            let unfinished = pane.graphics.unfinished.as_ref();
            let unfinished = unfinished.filter(|_| !pane.broken_off)?;
            take(unfinished.transmission.room()).then(|| unfinished.handed())
        })
        .collect();
    let mut images: Vec<_> = panes
        .iter()
        .enumerate()
        .flat_map(|(pane, source)| {
            let Source {
                graphics, history, ..
            } = *source;
            let kept = graphics.kept.iter().rev().enumerate();
            kept.map(move |(age, image)| {
                let on_screen = |p: &&Placement| p.row + usize::from(p.rows) > history;
                let places = graphics
                    .placements
                    .iter()
                    .filter(|p| p.image == image.image);
                (
                    Reverse(places.filter(on_screen).count().min(1)),
                    age,
                    pane,
                    image,
                )
            })
        })
        .collect();
    images.sort_by_key(|&(shown, age, pane, _)| (shown, age, pane));
    images.retain(|(.., image)| take(image.room()));
    let handed = panes
        .iter()
        .zip(unfinished)
        .map(|(Source { graphics, .. }, unfinished)| {
            let goes =
                |image: &Arc<Transmission>| images.iter().any(|(.., i)| Arc::ptr_eq(i, image));
            let kept: Vec<_> = graphics
                .kept
                .iter()
                .filter(|image| goes(image))
                .map(|image| Image::of(image))
                .collect();
            // The program is told of the others that there is no such image.
            let known: HashSet<u32> = kept
                .iter()
                .map(|image| image.id)
                .chain(unfinished.iter().map(|u| u.image.id))
                .collect();
            Handed {
                enabled: graphics.enabled,
                cell: graphics.cell,
                ids: graphics
                    .ids
                    .iter()
                    .map(|(&theirs, &ours)| (theirs, ours))
                    .filter(|(_, ours)| known.contains(ours))
                    .collect(),
                placements: graphics
                    .placements
                    .iter()
                    .filter(|p| kept.iter().any(|image| image.id == p.image))
                    .copied()
                    .collect(),
                kept,
                unfinished,
                replies: graphics.replies.iter().cloned().map(Text).collect(),
            }
        })
        .collect();
    (handed, left_out)
}

/// Makes sure no new image gets an id one of `handed` has. To be called
/// before any pane is read: each may be sent an image at once.
pub fn keep_ids_free<'a>(handed: impl IntoIterator<Item = &'a Handed>) {
    let images = handed.into_iter().flat_map(|handed| {
        let unfinished = handed.unfinished.iter().map(|u| &u.image);
        handed.kept.iter().chain(unfinished)
    });
    if let Some(last) = images.map(|image| image.id).max() {
        NEXT_ID.fetch_max(last.saturating_add(1), Ordering::Relaxed);
    }
}

impl Unfinished {
    fn handed(&self) -> HandedUnfinished {
        let mut first = self.first.clone();
        first.payload.truncate(HEAD);
        HandedUnfinished {
            image: Image::of(&self.transmission),
            first: Text(first.body(&[])),
            show: self.show,
        }
    }
}

impl Handed {
    /// Without the images, for where they cannot go along.
    pub fn drop_images(&mut self) {
        *self = Self {
            enabled: self.enabled,
            cell: self.cell,
            replies: std::mem::take(&mut self.replies),
            ..Self::default()
        };
    }

    /// The images again, in a pane with `history` rows above its screen
    /// where there were `before`. What was in rows that are gone is not
    /// shown.
    pub fn graphics(&self, before: usize, history: usize) -> PaneGraphics {
        let kept = self.kept.iter().map(|image| Arc::new(image.transmission()));
        let placements = self.placements.iter().filter_map(|placement| {
            Some(Placement {
                row: (placement.row + history).checked_sub(before)?,
                ..*placement
            })
        });
        PaneGraphics {
            enabled: self.enabled,
            cell: self.cell,
            ids: self.ids.iter().copied().collect(),
            names: self.ids.iter().map(|&(id, image)| (image, id)).collect(),
            dropped: false,
            // Between the two commands that break an image off it is only
            // sent on for nothing.
            ended_empty: None,
            unfinished: self.unfinished.as_ref().map(|unfinished| Unfinished {
                transmission: unfinished.image.transmission(),
                first: Command::parse(&unfinished.first.0),
                show: unfinished.show,
            }),
            placements: placements.collect(),
            fresh: Vec::new(),
            replies: self.replies.iter().map(|reply| reply.0.clone()).collect(),
            kept: kept.collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Chunk, MAX_PAYLOAD, Scanner};
    use super::*;

    /// A program and its images, and the answers it got.
    #[derive(Default)]
    struct Shown {
        scanner: Scanner,
        graphics: PaneGraphics,
        answers: Vec<Vec<u8>>,
    }

    /// The images, their places and the answers.
    type Seen = (Vec<Vec<String>>, Vec<(usize, Placement)>, Vec<Vec<u8>>);

    impl Shown {
        fn new() -> Self {
            let mut shown = Self::default();
            shown.graphics.enabled = true;
            shown.graphics.cell = (10, 20);
            shown
        }

        fn feed(&mut self, bytes: &[u8], cursor: (usize, u16)) {
            for chunk in self.scanner.feed(bytes) {
                if let Chunk::Graphics(body) = chunk {
                    self.graphics.handle(&body, cursor);
                }
            }
        }

        fn handed(&self, most: usize) -> Handed {
            hand_over(&[self.source(0)], most).0.remove(0)
        }

        fn source(&self, history: usize) -> Source<'_> {
            Source {
                graphics: &self.graphics,
                history,
                broken_off: false,
            }
        }

        /// As the next server has it, through the file.
        fn updated(mut self) -> Self {
            let file = serde_json::to_string(&(&self.scanner, self.handed(MOST))).unwrap();
            let (scanner, handed): (Scanner, Handed) = serde_json::from_str(&file).unwrap();
            // Answers written before are not written again.
            self.graphics = handed.graphics(0, 0);
            self.scanner = scanner;
            self
        }

        /// All there is, with images named by their order: their ids differ
        /// between two programs here.
        fn seen(mut self) -> Seen {
            self.answers.append(&mut self.graphics.replies);
            let kept = &self.graphics.kept;
            let at = |image| kept.iter().position(|t| t.image == image).unwrap();
            let bytes = |t: &Transmission| {
                assert_eq!(t.ends.last(), Some(&t.len()));
                let starts = std::iter::once(&0).chain(&t.ends);
                let commands = starts.zip(&t.ends).map(|(&from, &to)| {
                    let text = String::from_utf8(t.bytes[from..to].to_vec()).unwrap();
                    text.replace(&format!("i={},", t.image), "i=,")
                });
                commands.collect()
            };
            let places = self.graphics.placements.iter();
            (
                kept.iter().map(|t| bytes(t)).collect(),
                places
                    .map(|p| (at(p.image), Placement { image: 0, ..*p }))
                    .collect(),
                self.answers,
            )
        }
    }

    /// After an update the program can still free an image by its own id.
    #[test]
    fn an_image_handed_over_can_be_deleted_by_its_program() {
        let mut shown = Shown::new();
        shown.feed(b"\x1b_Ga=T,f=24,s=10,v=10,i=7;AAAA\x1b\\", (0, 0));
        let image = shown.graphics.kept[0].image;
        let mut graphics = shown.handed(MOST).graphics(0, 0);
        assert!(graphics.known().contains(&image));
        graphics.handle(b"a=d,d=I,i=7", (0, 0));
        assert!(graphics.dropped && !graphics.known().contains(&image));
    }

    /// An update anywhere in what a program sends: all images, their places
    /// and the answers are as without one.
    #[test]
    fn images_are_the_same_after_an_update_at_any_byte() {
        let long = "A".repeat(20);
        let sent = [
            "\x1b_Ga=q,i=1,f=24,s=1,v=1;AAAA\x1b\\".to_owned(),
            format!("\x1b_Ga=T,i=5,f=24,s=30,v=40,p=3,m=1;{long}\x1b\\"),
            format!("\x1b_Gm=1;{long}\x1b\\\x1b_Gm=0;AAAA\x1b\\"),
            "text\x1b_Ga=t,I=7,f=24,s=10,v=20;BBBB\x1b\\".to_owned(),
            "\x1b_Ga=p,I=7,c=4,r=2\x1b\\\x1b_Ga=T,f=24,s=10,v=20;CCCC\x1b\\".to_owned(),
            "\x1b_Ga=p,i=5,p=9\x1b\\\x1b_Ga=p,i=99\x1b\\\x1b_Ga=d,d=i,i=5,p=3\x1b\\".to_owned(),
        ]
        .concat();
        let sent = sent.as_bytes();
        let mut whole = Shown::new();
        whole.feed(sent, (2, 3));
        let whole = whole.seen();
        assert_eq!((whole.0.len(), whole.1.len(), whole.2.len()), (3, 2, 6));
        for at in 0..=sent.len() {
            let mut shown = Shown::new();
            shown.feed(&sent[..at], (2, 3));
            let mut shown = shown.updated();
            shown.feed(&sent[at..], (2, 3));
            assert_eq!(shown.seen(), whole, "updated at {at}");
        }
    }

    fn image(shown: &mut Shown, id: u32, payload: usize, row: usize) {
        let action = if row == usize::MAX { "t" } else { "T" };
        let data = "A".repeat(payload);
        let command = format!("\x1b_Ga={action},i={id},q=2,f=24,s=10,v=20;{data}\x1b\\");
        shown.feed(command.as_bytes(), (row, 0));
    }

    /// With less room than images: what shows goes first, then the newest,
    /// and the program is told that the others are gone.
    #[test]
    fn images_beyond_the_limit_stay_behind_the_oldest_unseen_first() {
        let mut shown = Shown::new();
        image(&mut shown, 1, 1000, 12); // on the screen
        image(&mut shown, 2, 1000, 3); // in the history
        image(&mut shown, 3, 1000, usize::MAX);
        image(&mut shown, 4, 1000, usize::MAX);
        let graphics = [shown.source(10)];
        let (all, left_out) = hand_over(&graphics, MOST);
        assert_eq!((all[0].kept.len(), left_out), (4, 0));
        let (some, left_out) = hand_over(&graphics, 2500);
        assert_eq!(left_out, 2);
        let mut next = some[0].graphics(10, 10);
        assert_eq!(next.placements.len(), 1);
        let asked = |next: &mut PaneGraphics, id: u32| {
            next.handle(format!("a=p,i={id}").as_bytes(), (0, 0));
            String::from_utf8(next.replies.pop().unwrap()).unwrap()
        };
        let there: Vec<u32> = (1..=4)
            .filter(|&id| asked(&mut next, id).contains(";OK"))
            .collect();
        assert_eq!(there, [1, 4]);
        // Smaller ones still go where a large one does not fit.
        image(&mut shown, 5, 3 * MAX_PAYLOAD, usize::MAX);
        let (some, left_out) = hand_over(&[shown.source(10)], 2500);
        assert_eq!((some[0].kept.len(), left_out), (2, 3));
    }

    /// An image sent in tiny parts is mostly escape characters, which take
    /// six times as much in the file.
    #[test]
    fn an_image_counts_for_what_it_takes_in_the_file() {
        let mut shown = Shown::new();
        image(&mut shown, 1, 400, usize::MAX);
        shown.feed(b"\x1b_Ga=t,i=2,f=24,s=10,v=20,m=1;\x1b\\", (0, 0));
        for _ in 0..400 {
            shown.feed(b"\x1b_Gm=1;A\x1b\\", (0, 0));
        }
        for finished in [false, true] {
            if finished {
                shown.feed(b"\x1b_Gm=0;A\x1b\\", (0, 0));
            }
            let written = |most| serde_json::to_vec(&shown.handed(most)).unwrap().len();
            let all = written(MOST);
            for most in [all / 2, all - 600, all] {
                assert!(written(most) <= most + 300, "{} for {most}", written(most));
            }
        }
    }

    /// The limit is for all panes, and what shows in one goes before what
    /// does not in another.
    #[test]
    fn the_limit_is_shared_by_all_panes() {
        let (mut one, mut two) = (Shown::new(), Shown::new());
        image(&mut one, 1, 1000, usize::MAX);
        image(&mut two, 1, 1000, 0);
        let (some, left_out) = hand_over(&[one.source(0), two.source(0)], 1500);
        let kept: Vec<_> = some.iter().map(|handed| handed.kept.len()).collect();
        assert_eq!((kept, left_out), (vec![0, 1], 1));
    }

    /// An image whose next part was dropped cannot be finished: it takes no
    /// room, and the program is told that there is none.
    #[test]
    fn an_image_that_cannot_be_finished_takes_no_room() {
        let (mut one, mut two) = (Shown::new(), Shown::new());
        image(&mut one, 1, 10, usize::MAX);
        let begun = format!(
            "\x1b_Ga=t,i=2,f=24,s=10,v=20,m=1;{}\x1b\\",
            "A".repeat(1000)
        );
        one.feed(begun.as_bytes(), (0, 0));
        image(&mut two, 1, 1000, 0);
        let broken = Source {
            broken_off: true,
            ..one.source(0)
        };
        let (some, left_out) = hand_over(&[broken, two.source(0)], 1500);
        assert_eq!((some[1].kept.len(), left_out), (1, 0));
        let mut next = some[0].graphics(0, 0);
        assert_eq!(next.known().len(), 1);
        next.handle(b"m=0;AAAA", (0, 0));
        assert_eq!(next.fresh.len(), 0);
    }

    #[test]
    fn a_new_image_gets_no_id_that_was_handed_over() {
        let mut shown = Shown::new();
        image(&mut shown, 1, 10, 0);
        let mut handed = shown.handed(MOST);
        handed.kept[0].id += 1_000_000;
        let taken = handed.kept[0].id;
        keep_ids_free([&handed]);
        assert!(super::super::next_id() > taken);
    }

    /// The next server may have fewer rows of history, or more.
    #[test]
    fn places_count_from_the_screen() {
        let mut shown = Shown::new();
        image(&mut shown, 1, 10, 2);
        image(&mut shown, 2, 10, 12);
        let handed = shown.handed(MOST);
        let rows = |history| -> Vec<usize> {
            let graphics = handed.graphics(10, history);
            graphics.placements.iter().map(|p| p.row).collect()
        };
        assert_eq!(rows(10), [2, 12]);
        assert_eq!(rows(11), [3, 13]);
        assert_eq!(rows(5), [7]);
    }
}
