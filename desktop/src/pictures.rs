//! Pictures in the session, by kitty's graphics protocol: what imkr's server
//! sends of it. They come from programs, on any machine, so nothing is
//! unpacked before it is known to be small enough, and a command that names
//! a file instead of bringing its picture opens none.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use flate2::read::ZlibDecoder;
use gpui_kit::{DevicePixels, ImageId, RenderImage};
use image::codecs::png::PngDecoder;
use image::{DynamicImage, Frame, ImageDecoder, Limits, RgbaImage};
use imkr::embed::graphics::Command;

/// Pixels along an edge. Every graphics card takes that much.
const LONGEST_EDGE: u32 = 8192;
/// Of one picture, as it was sent and unpacked: 24 megapixels.
const MOST_OF_ONE: usize = 96 << 20;
/// Of all pictures, as they were sent.
const MOST_SENT: usize = 128 << 20;
/// Of all pictures, unpacked.
const MOST_UNPACKED: usize = 192 << 20;
/// What unpacking may take beside the pixels: a PNG can have more in it, a
/// colour profile or text. It counts as unpacked, or many small pictures
/// with much beside them would be unpacked for minutes.
const SPARE: usize = 512 << 10;
const MOST_PICTURES: usize = 2048;
const MOST_PLACES: usize = 1024;
/// How many times the screen may be painted over with pictures. Without a
/// graphics card each one costs, whether it is seen or under the others.
const LAYERS: usize = 4;

/// A piece may end with padding or without.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Why a picture is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    NamesAFile,
    TooLarge,
    Broken,
    NoRoom,
}

impl Refused {
    pub fn says(self) -> &'static str {
        match self {
            Self::NamesAFile => "image: a file, not opened",
            Self::TooLarge => "image: too large",
            Self::Broken => "image: cannot be read",
            Self::NoRoom => "image: too many at once",
        }
    }
}

/// The cells a picture fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub row: u16,
    pub col: u16,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, Debug)]
pub enum Shown {
    Picture(Arc<RenderImage>),
    Refused(Refused),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Png,
    /// Plain pixels of so many bytes.
    Pixels(usize),
}

/// A picture as it was sent, found small enough to be unpacked.
#[derive(Debug)]
pub struct Sent {
    data: Vec<u8>,
    format: Format,
    /// By zlib, over the format.
    packed: bool,
    size: (u32, u32),
}

/// One whose pieces still come.
struct Coming {
    image: u32,
    format: Option<Format>,
    packed: bool,
    /// Of plain pixels.
    size: Option<(u32, u32)>,
    data: Result<Vec<u8>, Refused>,
}

enum State {
    /// To be unpacked once it has a place.
    Packed,
    Unpacked(Arc<RenderImage>),
    Refused(Refused),
}

struct Picture {
    /// Tells it from a later one of the same number.
    nth: u64,
    /// When it last had a place, by the count of pictures shown.
    shown: u64,
    sent: Option<Arc<Sent>>,
    state: State,
}

/// A picture to unpack, which takes a while: not under a lock.
pub struct Job {
    image: u32,
    nth: u64,
    sent: Arc<Sent>,
    /// Where it was to be shown, and when, by the count of pictures shown.
    places: BTreeSet<Place>,
    since: u64,
}

#[derive(Default)]
pub struct Pictures {
    coming: Option<Coming>,
    /// By the number the server gave them.
    here: BTreeMap<u32, Picture>,
    /// By picture and place, as the server numbers them.
    places: BTreeMap<(u32, u32), Place>,
    /// What was last seen in the cells of each place. It stays there until
    /// the picture that replaces it is unpacked.
    seen: BTreeMap<Place, Arc<RenderImage>>,
    count: u64,
    /// When the screen was last cleared, by the same count.
    cleared: u64,
}

impl Pictures {
    /// Does what the command `body` says, with the cursor at `cursor`, as
    /// (row, column).
    pub fn command(&mut self, body: &[u8], cursor: (u16, u16)) {
        let command = Command::parse(body);
        match command.action() {
            "t" => self.receive(&command),
            "p" => self.place(&command, cursor),
            "d" => self.delete(&command),
            _ => {}
        }
    }

    /// The screen was cleared, which takes what is shown on it along.
    pub fn cleared(&mut self) {
        self.places.clear();
        self.seen.clear();
        self.count += 1;
        self.cleared = self.count;
    }

    /// What was written is read to its end, with what it puts in the place
    /// of something else.
    pub fn settle(&mut self) {
        let before = std::mem::take(&mut self.seen);
        for ((image, _), place) in &self.places {
            let seen = match self.here.get(image).map(|picture| &picture.state) {
                Some(State::Unpacked(picture)) => Some(picture),
                Some(State::Packed) => before.get(place),
                _ => None,
            };
            if let Some(seen) = seen {
                self.seen.insert(*place, Arc::clone(seen));
            }
        }
    }

    fn receive(&mut self, command: &Command) {
        let mut coming = match self.coming.take() {
            Some(coming) => coming,
            None => match Coming::new(command) {
                Some(coming) => {
                    // With new data a picture loses its places.
                    self.forget(coming.image);
                    coming
                }
                None => return,
            },
        };
        coming.add(&command.payload);
        if command.more() {
            self.coming = Some(coming);
            return;
        }
        self.add(coming.image, coming.whole());
    }

    fn add(&mut self, image: u32, whole: Result<Sent, Refused>) {
        self.count += 1;
        let (sent, state) = match whole {
            Ok(sent) => (Some(Arc::new(sent)), State::Packed),
            Err(why) => (None, State::Refused(why)),
        };
        let picture = Picture {
            nth: self.count,
            shown: 0,
            sent,
            state,
        };
        self.here.insert(image, picture);
        self.make_room(image);
    }

    /// Lets go of the oldest pictures until the rest, `new` among them, is
    /// no more than it may be.
    fn make_room(&mut self, new: u32) {
        loop {
            let data = |picture: &Picture| picture.sent.as_ref().map_or(0, |sent| sent.data.len());
            let too_many = self.here.len() > MOST_PICTURES;
            if !too_many && self.here.values().map(data).sum::<usize>() <= MOST_SENT {
                return;
            }
            let others = self.here.iter().filter(|(id, _)| **id != new);
            let others = others.filter(|(_, picture)| too_many || data(picture) > 0);
            let oldest = others.min_by_key(|(id, picture)| (self.has_a_place(**id), picture.nth));
            let Some(oldest) = oldest.map(|(id, _)| *id) else {
                return;
            };
            if too_many {
                self.forget(oldest);
            } else if let Some(picture) = self.here.get_mut(&oldest) {
                // The server takes it to be here and may still place it.
                picture.sent = None;
                picture.state = State::Refused(Refused::NoRoom);
            }
        }
    }

    fn has_a_place(&self, image: u32) -> bool {
        self.places.range(places_of(image)).next().is_some()
    }

    fn forget(&mut self, image: u32) {
        self.here.remove(&image);
        self.places.retain(|(of, _), _| *of != image);
    }

    fn place(&mut self, command: &Command, (row, col): (u16, u16)) {
        let cells = |key| Some(u16::try_from(command.number(key)?).unwrap_or(u16::MAX));
        let (Some(image), Some(cols), Some(rows)) = (command.number("i"), cells("c"), cells("r"))
        else {
            return;
        };
        let key = (image, command.number("p").unwrap_or_default());
        let full = self.places.len() >= MOST_PLACES && !self.places.contains_key(&key);
        if full || !self.here.contains_key(&image) {
            return;
        }
        let place = Place {
            row,
            col,
            cols,
            rows,
        };
        self.places.insert(key, place);
    }

    /// Ends one that is still coming too.
    fn delete(&mut self, command: &Command) {
        self.coming = None;
        let image = command.number("i");
        match (command.get("d"), image) {
            (None | Some("a"), _) => self.places.clear(),
            (Some("A"), _) => {
                self.places.clear();
                self.here.clear();
            }
            (Some("I"), Some(image)) => self.forget(image),
            (Some("i"), Some(image)) => match command.number("p") {
                Some(place) => drop(self.places.remove(&(image, place))),
                None => self.places.retain(|(of, _), _| *of != image),
            },
            _ => {}
        }
    }

    /// The next picture that has a place and is still to be unpacked, as
    /// things are now, if there is room for it. Pictures without a place
    /// make some, the ones not shown for longest first.
    pub fn next_job(&mut self) -> Option<Job> {
        self.count += 1;
        let mut wanted: Vec<u32> = self.places.keys().map(|(image, _)| *image).collect();
        wanted.dedup();
        for image in &wanted {
            if let Some(picture) = self.here.get_mut(image) {
                picture.shown = self.count;
            }
        }
        let mut taken = self.unpacked();
        for image in wanted {
            let Some(picture) = self.here.get(&image) else {
                continue;
            };
            let waits = matches!(
                picture.state,
                State::Packed | State::Refused(Refused::NoRoom)
            );
            let (Some(sent), true) = (picture.sent.clone(), waits) else {
                continue;
            };
            let nth = picture.nth;
            let needs = sent.unpacked() + SPARE;
            while taken + needs > MOST_UNPACKED && self.let_go() {
                taken = self.unpacked();
            }
            if taken + needs <= MOST_UNPACKED {
                let places = self.places.range(places_of(image));
                return Some(Job {
                    image,
                    nth,
                    sent,
                    places: places.map(|(_, place)| *place).collect(),
                    since: self.count,
                });
            }
            if let Some(picture) = self.here.get_mut(&image) {
                picture.state = State::Refused(Refused::NoRoom);
            }
        }
        None
    }

    /// Of `MOST_UNPACKED`. What is here is mostly seen too, and counts once.
    fn unpacked(&self) -> usize {
        let seen = self.seen.values().map(|picture| {
            let size = picture.size(0);
            let side = |side: DevicePixels| usize::try_from(side.0).unwrap_or_default();
            (picture.id, side(size.width) * side(size.height) * 4 + SPARE)
        });
        let here = self.here.values().filter_map(|picture| {
            let State::Unpacked(unpacked) = &picture.state else {
                return None;
            };
            Some((unpacked.id, picture.sent.as_ref()?.unpacked() + SPARE))
        });
        let all: HashMap<ImageId, usize> = seen.chain(here).collect();
        all.values().sum()
    }

    /// Of something unpacked that need not be. Whether there was any.
    fn let_go(&mut self) -> bool {
        let here = self.here.values_mut();
        let idle = here.filter(|picture| {
            picture.shown != self.count && matches!(picture.state, State::Unpacked(_))
        });
        if let Some(longest) = idle.min_by_key(|picture| picture.shown) {
            longest.state = State::Packed;
            return true;
        }
        !std::mem::take(&mut self.seen).is_empty()
    }

    /// `job` is done. Its picture may be replaced by now, and the next one
    /// too before it is unpacked: then this is the newest there is to see.
    pub fn done(&mut self, job: &Job, unpacked: Result<Arc<RenderImage>, Refused>) {
        if let Ok(unpacked) = &unpacked
            && job.since > self.cleared
        {
            for place in self.places.values() {
                if job.places.contains(place) {
                    self.seen.insert(*place, Arc::clone(unpacked));
                }
            }
        }
        if let Some(picture) = self.here.get_mut(&job.image)
            && picture.nth == job.nth
        {
            picture.state = match unpacked {
                Ok(unpacked) => State::Unpacked(unpacked),
                Err(why) => State::Refused(why),
            };
        }
        self.settle();
    }

    /// What to paint where on a `screen` of so many rows and columns, the
    /// one on top last. Of too much, what is further down is left out.
    pub fn shown(&self, screen: (u16, u16)) -> Vec<(Place, Shown)> {
        let mut room = usize::from(screen.0) * usize::from(screen.1) * LAYERS;
        let places = self.places.iter().rev();
        let mut shown: Vec<_> = places
            .filter_map(|((image, _), place)| {
                let shown = match &self.here.get(image)?.state {
                    State::Packed => Shown::Picture(Arc::clone(self.seen.get(place)?)),
                    State::Unpacked(picture) => Shown::Picture(Arc::clone(picture)),
                    State::Refused(why) => Shown::Refused(*why),
                };
                room = room.checked_sub(place.cells_on(screen))?;
                Some((*place, shown))
            })
            .collect();
        shown.reverse();
        shown
    }
}

impl Place {
    fn cells_on(self, (rows, cols): (u16, u16)) -> usize {
        let rows = self.rows.min(rows.saturating_sub(self.row));
        let cols = self.cols.min(cols.saturating_sub(self.col));
        usize::from(rows) * usize::from(cols)
    }
}

fn places_of(image: u32) -> std::ops::RangeInclusive<(u32, u32)> {
    (image, 0)..=(image, u32::MAX)
}

impl Coming {
    /// `None` for a piece of one whose beginning never came.
    fn new(first: &Command) -> Option<Self> {
        let image = first.number("i").filter(|image| *image > 0)?;
        Some(Self {
            image,
            format: match first.number("f") {
                Some(100) => Some(Format::Png),
                Some(24) => Some(Format::Pixels(3)),
                Some(32) | None => Some(Format::Pixels(4)),
                Some(_) => None,
            },
            packed: first.get("o") == Some("z"),
            size: first.number("s").zip(first.number("v")),
            data: if first.sends_data() {
                Ok(Vec::new())
            } else {
                Err(Refused::NamesAFile)
            },
        })
    }

    fn add(&mut self, payload: &[u8]) {
        let Ok(data) = &mut self.data else {
            return;
        };
        if data.len() + payload.len() / 4 * 3 > MOST_OF_ONE {
            self.data = Err(Refused::TooLarge);
        } else if BASE64.decode_vec(payload, data).is_err() {
            self.data = Err(Refused::Broken);
        }
    }

    /// Looks at no more of it than says how large it is.
    fn whole(self) -> Result<Sent, Refused> {
        let data = self.data?;
        let format = self.format.ok_or(Refused::Broken)?;
        let size = match format {
            Format::Png => png_size(&data, self.packed),
            Format::Pixels(_) => self.size,
        };
        let size = size
            .filter(|(width, height)| *width > 0 && *height > 0)
            .ok_or(Refused::Broken)?;
        let sent = Sent {
            data,
            format,
            packed: self.packed,
            size,
        };
        if size.0.max(size.1) > LONGEST_EDGE || sent.unpacked() > MOST_OF_ONE {
            return Err(Refused::TooLarge);
        }
        Ok(sent)
    }
}

/// From a PNG's first bytes: its signature, and its first chunk, which
/// begins with width and height.
fn png_size(data: &[u8], packed: bool) -> Option<(u32, u32)> {
    let mut head = [0; 24];
    if packed {
        ZlibDecoder::new(data).read_exact(&mut head).ok()?;
    } else {
        head.copy_from_slice(data.get(..24)?);
    }
    let (signature, rest) = head.split_at(8);
    let number = |at: usize| Some(u32::from_be_bytes(rest.get(at..at + 4)?.try_into().ok()?));
    (signature == b"\x89PNG\r\n\x1a\n").then(|| Some((number(8)?, number(12)?)))?
}

/// What `data` holds, if that is no more than `most` bytes.
fn inflated(data: impl Read, most: usize) -> Result<Vec<u8>, Refused> {
    let mut out = Vec::new();
    ZlibDecoder::new(data)
        .take(most as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| Refused::Broken)?;
    if out.len() > most {
        return Err(Refused::TooLarge);
    }
    Ok(out)
}

impl Sent {
    fn pixels(&self) -> usize {
        // No overflow: of two u32.
        (u64::from(self.size.0) * u64::from(self.size.1))
            .try_into()
            .unwrap_or(usize::MAX)
    }

    /// The bytes it takes unpacked.
    fn unpacked(&self) -> usize {
        self.pixels().saturating_mul(4)
    }

    /// What it may take to unpack it as a PNG: up to 8 bytes a pixel, and
    /// one before each row, of which an interlaced one has more.
    fn room(&self) -> usize {
        let rows = usize::try_from(self.size.1).unwrap_or(usize::MAX);
        let pixels = self.pixels().saturating_mul(8);
        let all = pixels.saturating_add(rows.saturating_mul(8));
        all.min(MOST_OF_ONE).saturating_add(SPARE)
    }

    fn unpack(&self) -> Result<RgbaImage, Refused> {
        match self.format {
            Format::Png if self.packed => {
                let data = inflated(self.data.as_slice(), self.room())?;
                from_png(&data, self.room())
            }
            Format::Png => from_png(&self.data, self.room()),
            Format::Pixels(bytes) => {
                let inflated = if self.packed {
                    Some(inflated(self.data.as_slice(), self.pixels() * bytes)?)
                } else {
                    None
                };
                let data = inflated.as_deref().unwrap_or(&self.data);
                if data.len() != self.pixels() * bytes {
                    return Err(Refused::Broken);
                }
                let rgba = if bytes == 4 {
                    data.to_vec()
                } else {
                    let (pixels, _) = data.as_chunks();
                    let pixels = pixels.iter();
                    pixels.flat_map(|[r, g, b]| [*r, *g, *b, 255]).collect()
                };
                RgbaImage::from_raw(self.size.0, self.size.1, rgba).ok_or(Refused::Broken)
            }
        }
    }
}

/// Reads `data` up to its pixels, with `room` for what stands before them.
/// A profile that takes more is left out.
fn opened(data: &[u8], room: usize) -> Result<PngDecoder<Cursor<&[u8]>>, Refused> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(LONGEST_EDGE);
    limits.max_image_height = Some(LONGEST_EDGE);
    limits.max_alloc = Some(room as u64);
    PngDecoder::with_limits(Cursor::new(data), limits).map_err(|_| Refused::Broken)
}

fn from_png(data: &[u8], room: usize) -> Result<RgbaImage, Refused> {
    let png = opened(data, room)?;
    // Twice as much with 16 bits a colour.
    if png.total_bytes() > MOST_OF_ONE as u64 {
        return Err(Refused::TooLarge);
    }
    let picture = DynamicImage::from_decoder(png).map_err(|_| Refused::Broken)?;
    Ok(picture.into_rgba8())
}

impl Job {
    /// What comes of it. A picture that makes the reader panic is broken as
    /// any other: the thread goes on with the next.
    pub fn run(&self) -> Result<Arc<RenderImage>, Refused> {
        catch_unwind(AssertUnwindSafe(|| self.unpack())).unwrap_or(Err(Refused::Broken))
    }

    /// The picture as GPUI takes it: blue first.
    fn unpack(&self) -> Result<Arc<RenderImage>, Refused> {
        let mut picture = self.sent.unpack()?;
        for pixel in picture.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(Arc::new(RenderImage::new(vec![Frame::new(picture)])))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BASE64, Format, LONGEST_EDGE, MOST_OF_ONE, MOST_PICTURES, MOST_PLACES, MOST_SENT,
        MOST_UNPACKED, Pictures, Place, Refused, SPARE, Sent, Shown, State,
    };
    use base64::Engine;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use gpui_kit::RenderImage;
    use image::{Frame, ImageDecoder, ImageFormat, Rgba, RgbaImage};
    use std::collections::HashSet;
    use std::io::{Cursor, Write};
    use std::sync::Arc;

    const SCREEN: (u16, u16) = (24, 80);

    /// Sends `data` as the picture `id`, in pieces as imkr does.
    fn send(pictures: &mut Pictures, keys: &str, data: &[u8]) {
        let payload = BASE64.encode(data);
        let mut pieces = payload.as_bytes().chunks(4096).peekable();
        let mut keys = format!("a=t,q=2,{keys},");
        loop {
            let piece = pieces.next().unwrap_or_default();
            let more = u8::from(pieces.peek().is_some());
            let command = [format!("{keys}m={more};").as_bytes(), piece].concat();
            pictures.command(&command, (0, 0));
            if more == 0 {
                return;
            }
            keys.clear();
        }
    }

    fn put(pictures: &mut Pictures, id: u32) {
        let command = format!("a=p,i={id},p=1,c=4,r=2,C=1,q=2");
        pictures.command(command.as_bytes(), (3, 5));
    }

    fn unpack(pictures: &mut Pictures) -> usize {
        pictures.settle();
        let mut count = 0;
        while let Some(job) = pictures.next_job() {
            pictures.done(&job, job.run());
            count += 1;
        }
        count
    }

    /// The first pixel of what is shown, blue first, or why there is none.
    fn shown(pictures: &Pictures) -> Vec<Result<[u8; 4], Refused>> {
        let shown = pictures.shown(SCREEN).into_iter();
        shown
            .map(|(_, shown)| match shown {
                Shown::Picture(picture) => {
                    Ok(picture.as_bytes(0).unwrap()[..4].try_into().unwrap())
                }
                Shown::Refused(why) => Err(why),
            })
            .collect()
    }

    /// What comes of one picture that is sent and placed.
    fn comes_of(keys: &str, data: &[u8]) -> Result<[u8; 4], Refused> {
        let mut pictures = Pictures::default();
        send(&mut pictures, keys, data);
        put(&mut pictures, 1);
        unpack(&mut pictures);
        let shown = shown(&pictures);
        assert_eq!(shown.len(), 1);
        shown[0]
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        RgbaImage::from_pixel(width, height, Rgba([1, 2, 3, 255]))
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut out = ZlibEncoder::new(Vec::new(), Compression::fast());
        out.write_all(data).unwrap();
        out.finish().unwrap()
    }

    /// `length` zeros, which take next to nothing.
    fn bomb(length: usize) -> Vec<u8> {
        let mut out = ZlibEncoder::new(Vec::new(), Compression::fast());
        let zeros = vec![0; 1 << 20];
        for _ in 0..length >> 20 {
            out.write_all(&zeros).unwrap();
        }
        out.finish().unwrap()
    }

    #[test]
    fn every_format_is_shown_where_it_was_placed() {
        let rgba = [1, 2, 3, 255].repeat(6);
        let rgb = [1, 2, 3].repeat(6);
        let png = png(100, 80);
        for (keys, data) in [
            ("i=1,f=32,s=3,v=2", &rgba),
            ("i=1,s=3,v=2,t=d", &rgba),
            ("i=1,f=24,s=3,v=2", &rgb),
            ("i=1,f=24,s=3,v=2,o=z", &zlib(&rgb)),
            ("i=1,f=100", &png),
            ("i=1,f=100,o=z", &zlib(&png)),
        ] {
            assert_eq!(comes_of(keys, data), Ok([3, 2, 1, 255]), "{keys}");
        }
        let mut pictures = Pictures::default();
        send(&mut pictures, "i=1,f=100", &png);
        assert_eq!(unpack(&mut pictures), 0, "nobody sees it");
        put(&mut pictures, 1);
        assert!(pictures.shown(SCREEN).is_empty(), "still to be unpacked");
        assert_eq!(unpack(&mut pictures), 1);
        assert_eq!(unpack(&mut pictures), 0, "twice");
        let place = Place {
            row: 3,
            col: 5,
            cols: 4,
            rows: 2,
        };
        assert_eq!(pictures.shown(SCREEN)[0].0, place);
    }

    /// The server leaves such commands out. This one may be older, or not
    /// imkr's. The file is there and is a picture, so only the refusal keeps
    /// it from being shown.
    #[test]
    fn a_picture_named_by_file_is_not_opened() {
        let dir = crate::testdir("picture-file");
        let file = dir.join("tty-graphics-protocol.png");
        std::fs::write(&file, png(2, 2)).unwrap();
        for by in ["f", "t", "s", "x"] {
            let keys = format!("i=1,f=100,s=2,v=2,t={by}");
            let name = file.to_str().unwrap().as_bytes();
            assert_eq!(comes_of(&keys, name), Err(Refused::NamesAFile), "{by}");
            assert!(file.exists(), "deleted, as t=t asks for");
        }
    }

    #[test]
    fn too_large_a_picture_is_refused_before_it_is_unpacked() {
        let mut head = png(1, 1);
        let mut sized = |width: u32, height: u32| {
            head[16..20].copy_from_slice(&width.to_be_bytes());
            head[20..24].copy_from_slice(&height.to_be_bytes());
            head.clone()
        };
        let long = LONGEST_EDGE + 1;
        for (keys, data) in [
            ("i=1,f=100".to_owned(), sized(long, 1)),
            ("i=1,f=100".to_owned(), sized(1, long)),
            ("i=1,f=100".to_owned(), sized(8000, 8000)),
            ("i=1,f=100".to_owned(), sized(u32::MAX, u32::MAX)),
            ("i=1,f=100,o=z".to_owned(), zlib(&sized(8000, 8000))),
            (format!("i=1,f=32,s={long},v=1"), vec![0; 4]),
            ("i=1,f=24,s=8000,v=8000,o=z".to_owned(), bomb(1 << 20)),
            ("i=1,f=32,s=4294967295,v=4294967295".to_owned(), vec![0; 4]),
        ] {
            let mut pictures = Pictures::default();
            send(&mut pictures, &keys, &data);
            put(&mut pictures, 1);
            assert!(pictures.next_job().is_none(), "{keys}: unpacked");
            assert_eq!(shown(&pictures), [Err(Refused::TooLarge)], "{keys}");
        }
    }

    /// Small as sent, and unpacked more than it says.
    #[test]
    fn a_bomb_is_unpacked_no_further_than_it_may_be() {
        let bomb = bomb(16 << 20);
        assert_eq!(
            comes_of("i=1,f=32,s=8,v=8,o=z", &bomb),
            Err(Refused::TooLarge)
        );
        let mut rest = bomb.as_slice();
        assert_eq!(super::inflated(&mut rest, 64), Err(Refused::TooLarge));
        assert!(rest.len() > bomb.len() / 2, "read on for nothing");
        let png = png(1, 1);
        let behind_it = |zeros| zlib(&[png.as_slice(), &vec![0; zeros]].concat());
        let shown = |zeros| comes_of("i=1,f=100,o=z", &behind_it(zeros));
        assert_eq!(shown(SPARE / 2), Ok([3, 2, 1, 255]));
        assert_eq!(shown(SPARE * 2), Err(Refused::TooLarge));
    }

    /// A colour profile is packed by itself, and may be larger than the
    /// picture by any measure.
    #[test]
    fn a_profile_is_unpacked_no_further_either() {
        let with_profile = |zeros| {
            let chunk = [b"iCCPp\0\0".as_slice(), &zlib(&vec![0; zeros])].concat();
            let mut sum = flate2::Crc::new();
            sum.update(&chunk);
            let length = u32::try_from(chunk.len() - 4).unwrap();
            let (head, rest) = (&png(1, 1)[..33], &png(1, 1)[33..]);
            let (length, sum) = (length.to_be_bytes(), sum.sum().to_be_bytes());
            [head, &length, &chunk, &sum, rest].concat()
        };
        let mut pictures = Pictures::default();
        for (zeros, read) in [(SPARE / 2, true), (SPARE * 2, false)] {
            let png = with_profile(zeros);
            send(&mut pictures, "i=1,f=100", &png);
            let room = pictures.here[&1].sent.as_ref().unwrap().room();
            let profile = super::opened(&png, room).unwrap().icc_profile();
            assert_eq!(profile.unwrap().is_some(), read, "{zeros}");
            assert_eq!(comes_of("i=1,f=100", &png), Ok([3, 2, 1, 255]));
        }
        // And only so many of them at once.
        for id in 1..=1000 {
            send(&mut pictures, &format!("i={id},f=100"), &png(1, 1));
            put(&mut pictures, id);
        }
        assert!(unpack(&mut pictures) <= MOST_UNPACKED / SPARE);
    }

    #[test]
    fn a_broken_picture_is_refused() {
        let whole = png(100, 80);
        for (keys, data) in [
            ("i=1,f=100", &whole[..whole.len() / 2]),
            ("i=1,f=100", b"GIF89a"),
            ("i=1,f=100", b""),
            ("i=1,f=32,s=2,v=2", &[0; 15]),
            ("i=1,f=32,s=2,v=2", &[0; 17]),
            ("i=1,f=32,s=0,v=2", b""),
            ("i=1,f=32", &[0; 16]),
            ("i=1,f=24,s=1,v=1,o=z", b"not zlib"),
            ("i=1,f=7,s=1,v=1", &[0; 4]),
        ] {
            assert_eq!(comes_of(keys, data), Err(Refused::Broken), "{keys}");
        }
    }

    /// As it comes, before all of it is here.
    #[test]
    fn what_is_sent_is_held_up_to_a_size() {
        let mut pictures = Pictures::default();
        pictures.command(b"a=t,i=1,f=100,m=1;", (0, 0));
        let coming = pictures.coming.as_mut().unwrap();
        // All but the last 3 bytes that are allowed.
        coming.data = Ok(vec![0; MOST_OF_ONE / 3 * 3 - 3]);
        pictures.command(b"m=1;AAAA", (0, 0));
        let held = |pictures: &Pictures| {
            let coming = pictures.coming.as_ref().unwrap();
            coming.data.as_ref().map(Vec::len).map_err(|why| *why)
        };
        assert_eq!(held(&pictures), Ok(MOST_OF_ONE / 3 * 3));
        pictures.command(b"m=1;AAAA", (0, 0));
        assert_eq!(held(&pictures), Err(Refused::TooLarge));
        pictures.command(b"m=0;", (0, 0));
        put(&mut pictures, 1);
        assert_eq!(shown(&pictures), [Err(Refused::TooLarge)]);
    }

    #[test]
    fn the_oldest_make_room_for_what_is_sent() {
        let mut pictures = Pictures::default();
        let held = |pictures: &Pictures| {
            let sent = pictures.here.values().filter_map(|p| p.sent.as_ref());
            sent.map(|sent| sent.data.len()).sum::<usize>()
        };
        // 16 MiB each.
        for id in 1..=12 {
            let sent = Sent {
                data: vec![0; 16 << 20],
                format: Format::Pixels(4),
                packed: false,
                size: (2048, 2048),
            };
            pictures.add(id, Ok(sent));
            assert!(held(&pictures) <= MOST_SENT);
            put(&mut pictures, 1);
        }
        // The one that is shown stays.
        let gone: Vec<u32> = (1..=12)
            .filter(|id| pictures.here[id].sent.is_none())
            .collect();
        assert_eq!(gone, [2, 3, 4, 5]);
        put(&mut pictures, 2);
        assert!(pictures.next_job().is_some());
        let refused = |(_, shown): &(Place, Shown)| matches!(shown, Shown::Refused(_));
        assert!(pictures.shown(SCREEN).iter().any(refused), "it is said");
    }

    /// Many on top of each other would be painted for seconds, each frame.
    #[test]
    fn of_too_many_layers_the_top_ones_are_painted() {
        let mut pictures = Pictures::default();
        send(&mut pictures, "i=1,f=24,s=1,v=1", &[0; 3]);
        let all = |pictures: &mut Pictures, rows: u16, cols: u16| {
            for place in 0..20 {
                let command = format!("a=p,i=1,p={place},c={cols},r={rows}");
                pictures.command(command.as_bytes(), (0, place));
            }
        };
        // Each a column further right, and much larger than the screen.
        all(&mut pictures, u16::MAX, u16::MAX);
        unpack(&mut pictures);
        let shown = pictures.shown(SCREEN).into_iter();
        let cols: Vec<u16> = shown.map(|(place, _)| place.col).collect();
        assert_eq!(cols, [15, 16, 17, 18, 19]);
        // Side by side there is room for all of them.
        all(&mut pictures, SCREEN.0, 1);
        assert_eq!(pictures.shown(SCREEN).len(), 20);
    }

    #[test]
    fn there_is_an_end_to_how_many_there_are() {
        let mut pictures = Pictures::default();
        let most = u32::try_from(MOST_PICTURES).unwrap();
        for id in 1..=most + 10 {
            send(&mut pictures, &format!("i={id},f=24,s=1,v=1"), &[0; 3]);
        }
        assert_eq!(pictures.here.len(), MOST_PICTURES);
        assert!(pictures.here.contains_key(&(most + 10)));
        for place in 0..=u32::try_from(MOST_PLACES).unwrap() {
            let command = format!("a=p,i={most},p={place},c=1,r=1");
            pictures.command(command.as_bytes(), (0, 0));
        }
        assert_eq!(pictures.places.len(), MOST_PLACES);
    }

    #[test]
    fn unpacked_ones_make_room_for_those_that_are_shown() {
        let mut pictures = Pictures::default();
        // 60 MiB each, if they were unpacked.
        let unpack = |pictures: &mut Pictures| {
            let mut count = 0;
            while let Some(job) = pictures.next_job() {
                let small = vec![Frame::new(RgbaImage::new(1, 1))];
                pictures.done(&job, Ok(Arc::new(RenderImage::new(small))));
                count += 1;
            }
            count
        };
        for id in 1..=4 {
            send(&mut pictures, &format!("i={id},f=32,s=4096,v=3840"), &[0]);
        }
        for id in 1..=4 {
            pictures.cleared();
            put(&mut pictures, id);
            assert_eq!(unpack(&mut pictures), 1);
            assert!(pictures.unpacked() <= MOST_UNPACKED);
        }
        assert!(matches!(pictures.here[&1].state, State::Packed));
        // All at once do not fit, which is said of the one.
        for id in 1..=4 {
            put(&mut pictures, id);
        }
        unpack(&mut pictures);
        assert!(pictures.unpacked() <= MOST_UNPACKED);
        let full = Err(Refused::NoRoom);
        let refused = |pictures: &Pictures| shown(pictures).iter().filter(|s| **s == full).count();
        assert_eq!(refused(&pictures), 1);
        // With room again it is shown.
        pictures.command(b"a=d,d=i,i=2,p=1", (0, 0));
        unpack(&mut pictures);
        assert_eq!((refused(&pictures), pictures.shown(SCREEN).len()), (0, 3));
    }

    #[test]
    fn a_picture_goes_as_it_is_told() {
        let mut pictures = Pictures::default();
        let pixel = [0; 3];
        let all = |pictures: &mut Pictures| {
            for id in [1, 2] {
                send(pictures, &format!("i={id},f=24,s=1,v=1"), &pixel);
                put(pictures, id);
            }
            unpack(pictures);
            assert_eq!(pictures.shown(SCREEN).len(), 2);
        };
        for (command, places, left) in [
            ("a=d,d=i,i=1,p=1", 1, 2),
            ("a=d,d=i,i=1,p=7", 2, 2),
            ("a=d,d=I,i=1", 1, 1),
            ("a=d,d=A", 0, 0),
            ("a=d", 0, 2),
            // Ends one sent in part, nothing else.
            ("a=d,d=i,i=4294967295", 2, 2),
        ] {
            all(&mut pictures);
            pictures.command(command.as_bytes(), (0, 0));
            let now = (pictures.shown(SCREEN).len(), pictures.here.len());
            assert_eq!(now, (places, left), "{command}");
        }
        all(&mut pictures);
        pictures.cleared();
        assert_eq!((pictures.shown(SCREEN).len(), pictures.here.len()), (0, 2));
        // With new data it loses its places.
        all(&mut pictures);
        send(&mut pictures, "i=1,f=24,s=1,v=1", &pixel);
        assert_eq!(pictures.shown(SCREEN).len(), 1);
    }

    /// The server breaks one off to send something else first.
    #[test]
    fn one_broken_off_leaves_the_next_whole() {
        let mut pictures = Pictures::default();
        pictures.command(b"a=t,i=1,f=24,s=1,v=1,m=1;AAAA", (0, 0));
        pictures.command(b"m=0,q=2;", (0, 0));
        pictures.command(b"a=d,d=i,i=4294967295,q=2", (0, 0));
        send(&mut pictures, "i=2,f=24,s=1,v=1", &[3, 2, 1]);
        put(&mut pictures, 2);
        unpack(&mut pictures);
        assert_eq!(shown(&pictures), [Ok([1, 2, 3, 255])]);
        // The rest of one whose beginning never came.
        pictures.command(b"m=1;AAAA", (0, 0));
        assert!(pictures.coming.is_none());
    }

    fn pixel(pictures: &mut Pictures, id: u32, value: u8) {
        send(pictures, &format!("i={id},f=24,s=1,v=1"), &[value; 3]);
    }

    /// No such picture is known. Without this none would be shown after it,
    /// and nobody would say so.
    #[test]
    fn a_picture_the_reader_panics_at_is_broken_and_the_next_is_shown() {
        let mut pictures = Pictures::default();
        let panics = Sent {
            data: Vec::new(),
            format: Format::Pixels(usize::MAX),
            packed: false,
            size: (1, 2),
        };
        pictures.add(1, Ok(panics));
        put(&mut pictures, 1);
        pixel(&mut pictures, 2, 5);
        put(&mut pictures, 2);
        unpack(&mut pictures);
        let seen = [Err(Refused::Broken), Ok([5, 5, 5, 255])];
        assert_eq!(shown(&pictures), seen);
    }

    /// One that goes through many pictures is not waited for with each.
    #[test]
    fn only_what_is_to_be_seen_now_is_unpacked() {
        let mut pictures = Pictures::default();
        for id in 1..=6 {
            pixel(&mut pictures, id, 7);
        }
        for turn in 0..100 {
            pictures.command(b"a=d", (0, 0));
            put(&mut pictures, turn % 6 + 1);
            pictures.settle();
        }
        assert_eq!(unpack(&mut pictures), 1);
    }

    /// Else there would be a gap with each one of a film.
    #[test]
    fn a_picture_stays_until_the_next_in_its_place_is_unpacked() {
        let mut pictures = Pictures::default();
        pixel(&mut pictures, 1, 1);
        put(&mut pictures, 1);
        unpack(&mut pictures);
        pixel(&mut pictures, 1, 2);
        pixel(&mut pictures, 2, 3);
        put(&mut pictures, 1);
        pictures.command(b"a=p,i=2,p=1,c=4,r=2", (9, 5));
        pictures.settle();
        // Not in other cells, and not once there is nothing to be seen.
        assert_eq!(shown(&pictures), [Ok([1, 1, 1, 255])]);
        pictures.command(b"a=d", (0, 0));
        pictures.settle();
        put(&mut pictures, 1);
        assert_eq!(shown(&pictures), []);
        unpack(&mut pictures);
        assert_eq!(shown(&pictures), [Ok([2, 2, 2, 255])]);
    }

    /// With each one replaced before it is unpacked, none was ever seen.
    #[test]
    fn of_pictures_that_come_too_fast_the_newest_unpacked_is_shown() {
        let mut pictures = Pictures::default();
        pixel(&mut pictures, 1, 1);
        put(&mut pictures, 1);
        for next in 2..5 {
            let job = pictures.next_job().unwrap();
            pixel(&mut pictures, 1, next);
            put(&mut pictures, 1);
            pictures.settle();
            pictures.done(&job, job.run());
            let old = next - 1;
            assert_eq!(shown(&pictures), [Ok([old, old, old, 255])]);
        }
        // Another session may be on the screen after it was cleared.
        let job = pictures.next_job().unwrap();
        pictures.cleared();
        pixel(&mut pictures, 1, 9);
        put(&mut pictures, 1);
        pictures.settle();
        pictures.done(&job, job.run());
        assert_eq!(shown(&pictures), []);
        unpack(&mut pictures);
        assert_eq!(shown(&pictures), [Ok([9, 9, 9, 255])]);
    }

    /// What is only seen still takes its room, and gives it first.
    #[test]
    fn what_stays_to_be_seen_counts_too() {
        let mut pictures = Pictures::default();
        // Three of 60 MiB fit, side by side.
        let send_all = |pictures: &mut Pictures, value: u8| {
            pictures.command(b"a=d,d=A", (0, 0));
            for id in 1..=3_u16 {
                let keys = format!("i={id},f=32,s=4096,v=3840");
                send(pictures, &keys, &[value]);
                let place = format!("a=p,i={id},p=1,c=4,r=2");
                pictures.command(place.as_bytes(), (0, id * 10));
            }
            pictures.settle();
        };
        let unpack_one = |pictures: &mut Pictures| {
            let job = pictures.next_job().expect("there is room");
            let seen = pictures.seen.values().map(|picture| picture.id);
            let seen: HashSet<_> = seen.collect();
            assert!((seen.len() + 1) * job.sent.unpacked() <= MOST_UNPACKED);
            let zeros = vec![Frame::new(RgbaImage::new(4096, 3840))];
            pictures.done(&job, Ok(Arc::new(RenderImage::new(zeros))));
        };
        for value in 0..2 {
            send_all(&mut pictures, value);
            for _ in 1..=3 {
                unpack_one(&mut pictures);
            }
            assert!(pictures.next_job().is_none());
            assert!(shown(&pictures).iter().all(Result::is_ok));
            assert_eq!(pictures.shown(SCREEN).len(), 3);
        }
    }

    /// Numbers that look random and are the same in every run.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, most: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % u64::try_from(most).unwrap()).unwrap()
        }

        fn one<T: Copy>(&mut self, of: &[T]) -> T {
            of[self.below(of.len())]
        }
    }

    /// A command as a program might send it, often nearly right.
    fn nearly_right(dice: &mut Dice, kinds: &[(&str, Vec<u8>)]) -> Vec<u8> {
        const KEYS: &[u8] = b"atfisvopcrdmqCz";
        const VALUES: &[&str] = &[
            "0",
            "1",
            "2",
            "3",
            "24",
            "32",
            "100",
            "40",
            "30",
            "z",
            "d",
            "f",
            "a",
            "A",
            "I",
            "i",
            "p",
            "t",
            "T",
            "65535",
            "65536",
            "8192",
            "8193",
            "4294967295",
            "-1",
            "99999999999",
        ];
        let (keys, data) = &kinds[dice.below(kinds.len())];
        let mut command = (*keys).to_owned();
        if dice.below(3) > 0 {
            command += dice.one(&["i=1,", "i=2,", "i=3,", "i=4,", "i=5,"]);
        }
        for _ in 0..dice.below(5) {
            command.push(char::from(dice.one(KEYS)));
            command.push('=');
            command.push_str(dice.one(VALUES));
            command.push(',');
        }
        let mut data = data.clone();
        if dice.below(2) == 0 {
            let at = dice.below(data.len());
            data[at] = u8::try_from(dice.below(256)).unwrap();
        }
        if dice.below(4) == 0 {
            data.truncate(dice.below(data.len()));
        }
        let keys = command.trim_end_matches(',');
        [keys, ";", &BASE64.encode(data)].concat().into_bytes()
    }

    /// Also what imkr's server would not let through: no panic, and no place
    /// without its picture.
    #[test]
    fn whatever_is_sent_nothing_breaks() {
        let kinds = [
            ("", png(40, 30)),
            ("a=t,f=100,", png(40, 30)),
            ("a=t,f=100,o=z,", zlib(&png(40, 30))),
            ("a=t,f=32,s=40,v=30,o=z,", zlib(&[7; 4 * 40 * 30])),
        ];
        let rounds = std::env::var("ROUNDS").map_or(3000, |n| n.parse().unwrap());
        let seed = std::env::var("SEED").map_or(1, |n| n.parse().unwrap());
        let mut dice = Dice(seed);
        let mut pictures = Pictures::default();
        let (mut shown, mut refused) = (0, 0);
        for round in 0..rounds {
            let at = [0, 3, 23, u16::MAX];
            let at = (dice.one(&at), dice.one(&at));
            pictures.command(&nearly_right(&mut dice, &kinds), at);
            if dice.below(3) == 0 {
                put(&mut pictures, dice.one(&[1, 2, 3, 4, 5]));
            }
            if dice.below(40) == 0 {
                pictures.cleared();
            }
            unpack(&mut pictures);
            let size = dice.one(&[(0, 0), (1, 1), SCREEN, (u16::MAX, u16::MAX)]);
            for (_, what) in pictures.shown(size) {
                match what {
                    Shown::Picture(_) => shown += 1,
                    Shown::Refused(_) => refused += 1,
                }
            }
            let mut placed = pictures.places.keys();
            assert!(
                placed.all(|(image, _)| pictures.here.contains_key(image)),
                "round {round}"
            );
        }
        assert!(shown > 100 && refused > 100, "{shown} {refused}");
    }
}
