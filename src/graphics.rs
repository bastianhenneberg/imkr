//! The kitty graphics protocol, for images in panes: finding the commands
//! in a pane's output, reading what they say, and rewriting them for the
//! client's terminal.
//!
//! A command is an APC string: `ESC _ G <key=value,...> ; <base64> ESC \`.
//! The terminal drops these, so the pane's reader takes them out of the stream
//! first, noting where the cursor was.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub mod handed;

/// One piece of a pane's output: plain terminal output, or the body of a
/// kitty graphics command (what is between `ESC _ G` and `ESC \`).
#[derive(Debug, PartialEq, Eq)]
pub enum Chunk {
    Text(Vec<u8>),
    Graphics(Vec<u8>),
}

/// Splits output into text and graphics commands. Commands may arrive in
/// pieces across reads, the scanner keeps what it has seen of one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scanner {
    /// What has come of a command, or the first bytes of its `ESC _ G`.
    #[serde(with = "crate::upgrade::as_text")]
    pending: Vec<u8>,
    in_command: bool,
}

/// Commands longer than this are dropped, so a broken stream cannot eat
/// all memory.
const MAX_COMMAND: usize = 64 * 1024 * 1024;

impl Scanner {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Chunk> {
        let mut out = Vec::new();
        let mut text = Vec::new();
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(bytes);
        let mut i = 0;
        while i < data.len() {
            if self.in_command {
                // The body runs to the string terminator `ESC \`.
                if let Some(end) = find(&data[i..], b"\x1b\\") {
                    let body = data[i..i + end].to_vec();
                    if body.len() <= MAX_COMMAND {
                        out.push(Chunk::Graphics(body));
                    }
                    self.in_command = false;
                    i += end + 2;
                } else {
                    // Keep the rest for the next read, including a lone
                    // ESC at the end that may start the terminator.
                    if data.len() - i <= MAX_COMMAND {
                        self.pending = data[i..].to_vec();
                    } else {
                        self.in_command = false;
                    }
                    break;
                }
                continue;
            }
            if let Some(start) = find(&data[i..], b"\x1b_G") {
                text.extend_from_slice(&data[i..i + start]);
                if !text.is_empty() {
                    out.push(Chunk::Text(std::mem::take(&mut text)));
                }
                self.in_command = true;
                i += start + 3;
            } else {
                // A command may start across the read boundary: hold
                // back a trailing `ESC` or `ESC _`.
                let rest = &data[i..];
                let keep = [b"\x1b_".as_slice(), b"\x1b"]
                    .iter()
                    .find(|p| rest.ends_with(p))
                    .map_or(0, |p| p.len());
                text.extend_from_slice(&rest[..rest.len() - keep]);
                self.pending = rest[rest.len() - keep..].to_vec();
                break;
            }
        }
        if !text.is_empty() {
            out.push(Chunk::Text(text));
        }
        out
    }

    /// What a command read in part takes up in the handover.
    pub fn room(&self) -> usize {
        crate::upgrade::as_text::room(&self.pending)
    }

    /// Forgets a command of more than `most` bytes so far, but not that one
    /// is being read.
    pub fn shorten(&mut self, most: usize) {
        if self.pending.len() > most {
            self.pending = Vec::new();
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Longest value of a key: a 32-bit number with its sign.
const MAX_VALUE: usize = 11;

/// Whether `key=value` is something the protocol has: a letter, and a
/// number or a word of plain characters.
fn is_plain_key(key: &str, value: &str) -> bool {
    key.len() == 1
        && key.chars().all(|c| c.is_ascii_alphabetic())
        && (1..=MAX_VALUE).contains(&value.len())
        && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// A parsed graphics command: its keys and its base64 payload. Nothing else
/// a program put between them is kept: what is sent on reaches the user's
/// terminal past every filter (#2061).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Command {
    pub keys: HashMap<String, String>,
    pub payload: Vec<u8>,
}

impl Command {
    pub fn parse(body: &[u8]) -> Command {
        let (control, payload) = match body.iter().position(|&b| b == b';') {
            Some(i) => (&body[..i], &body[i + 1..]),
            None => (body, [].as_slice()),
        };
        let base64 = |b: &u8| b.is_ascii_alphanumeric() || b"+/=".contains(b);
        let payload = payload.iter().copied().filter(base64).collect();
        let keys = String::from_utf8_lossy(control)
            .split(',')
            .filter_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                is_plain_key(key, value).then(|| (key.to_owned(), value.to_owned()))
            })
            .collect();
        Command { keys, payload }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.keys.get(key).map(String::as_str)
    }

    pub fn number(&self, key: &str) -> Option<u32> {
        self.get(key)?.parse().ok()
    }

    /// The action, `t` (transmit) when the command does not say.
    pub fn action(&self) -> &str {
        self.get("a").unwrap_or("t")
    }

    /// Whether the payload is the image itself. Else it names a file or
    /// shared memory, which the terminal would open on the client's machine,
    /// for a program that may run on another (#2075).
    pub fn sends_data(&self) -> bool {
        matches!(self.get("t"), None | Some("d"))
    }

    /// Whether more chunks of this transmission follow.
    pub fn more(&self) -> bool {
        self.number("m").is_some_and(|m| m != 0)
    }

    /// The command again, with the given keys replaced or added and the
    /// ones set to `None` removed, as a complete APC string.
    pub fn encode(&self, changes: &[(&str, Option<String>)]) -> Vec<u8> {
        let mut out = b"\x1b_G".to_vec();
        out.extend(self.body(changes));
        out.extend_from_slice(b"\x1b\\");
        out
    }

    /// What `encode` makes without the start and end: what `parse` reads.
    fn body(&self, changes: &[(&str, Option<String>)]) -> Vec<u8> {
        let mut keys = self.keys.clone();
        for (key, value) in changes {
            match value {
                Some(value) => keys.insert((*key).to_owned(), value.clone()),
                None => keys.remove(*key),
            };
        }
        let mut sorted: Vec<(String, String)> = keys.into_iter().collect();
        sorted.sort();
        let control = sorted
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",");
        let mut out = control.into_bytes();
        if !self.payload.is_empty() {
            out.push(b';');
            out.extend_from_slice(&self.payload);
        }
        out
    }
}

/// The reply the terminal gives to command `cmd`: `OK`, addressed by its
/// image id or number, or nothing when it asked for none (`q=1`/`q=2`).
/// The program gets it as if typed, a shell included, so it holds numbers
/// only, never the program's own words (#2061).
pub fn reply(cmd: &Command, message: &str) -> Option<Vec<u8>> {
    let quiet = cmd.number("q").unwrap_or(0);
    if quiet >= 2 || (quiet == 1 && message == "OK") {
        return None;
    }
    let mut keys = Vec::new();
    if let Some(i) = cmd.number("i") {
        keys.push(format!("i={i}"));
    }
    if let Some(n) = cmd.number("I") {
        keys.push(format!("I={n}"));
    }
    if keys.is_empty() {
        return None;
    }
    Some(format!("\x1b_G{};{message}\x1b\\", keys.join(",")).into_bytes())
}

/// The size in pixels of an image from the start of its payload: from the
/// `s`/`v` keys for raw pixels, from the PNG header for `f=100`.
pub fn pixel_size(cmd: &Command) -> Option<(u32, u32)> {
    if let (Some(w), Some(h)) = (cmd.number("s"), cmd.number("v")) {
        return Some((w, h));
    }
    if cmd.get("f") != Some("100") {
        return None;
    }
    // A PNG starts with an 8 byte signature and the IHDR chunk, whose
    // width and height are the big-endian u32s at bytes 16 and 20. 32
    // base64 characters decode to the first 24 bytes.
    let head = decode_base64(cmd.payload.get(..32)?)?;
    if head.get(..8)? != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let width = u32::from_be_bytes(head.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(head.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

/// How many cells an image covers: the `c`/`r` keys, or its pixel size
/// over the cell size. 0 is the same as not given.
pub fn cell_size(
    cmd: &Command,
    pixels: Option<(u32, u32)>,
    cell: (u16, u16),
) -> Option<(u16, u16)> {
    let (cw, ch) = (u32::from(cell.0.max(1)), u32::from(cell.1.max(1)));
    let from_pixels = pixels.map(|(w, h)| (w.div_ceil(cw), h.div_ceil(ch)));
    let given = |key| cmd.number(key).filter(|&n| n > 0);
    let cols = given("c").or(from_pixels.map(|p| p.0))?;
    let rows = given("r").or(from_pixels.map(|p| p.1))?;
    if cols == 0 || rows == 0 {
        return None;
    }
    Some((
        u16::try_from(cols).unwrap_or(u16::MAX),
        u16::try_from(rows).unwrap_or(u16::MAX),
    ))
}

fn decode_base64(text: &[u8]) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(u32::from(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    };
    let mut out = Vec::new();
    for chunk in text.chunks(4) {
        let digits: Vec<u32> = chunk
            .iter()
            .take_while(|&&c| c != b'=')
            .map(|&c| value(c))
            .collect::<Option<_>>()?;
        let n = digits.iter().fold(0, |acc, d| acc << 6 | d) << (6 * (4 - digits.len()));
        for i in 0..digits.len().saturating_sub(1) {
            out.push((n >> (16 - 8 * i)).to_le_bytes()[0]);
        }
    }
    Some(out)
}

/// Image ids on the client's terminal are unique across all panes: every
/// image a program sends gets one of these.
static NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

fn next_id() -> u32 {
    NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Where an image is shown in a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    /// The image on the client's terminal.
    pub image: u32,
    /// The placement id, 1 unless the program chose one.
    pub id: u32,
    /// Absolute row (0 = oldest line of history) and column of the top
    /// left cell.
    pub row: usize,
    pub col: u16,
    pub cols: u16,
    pub rows: u16,
}

/// The most payload one command may carry. A multiple of 4, as all but the
/// last of an image must have.
const MAX_PAYLOAD: usize = 4096;

/// Ends an image sent in part. Any command that deletes does in kitty and
/// Ghostty, this one deletes nothing: ids start at 1 and never get here.
/// `WezTerm` goes on with the image after it, so an empty last piece first:
/// what came is too little for an image, and is dropped. An imkr this one
/// runs in knows the two together (`PaneGraphics::handle`).
pub const ABORT: &[u8] = b"\x1b_Gm=0,q=2;\x1b\\\x1b_Ga=d,d=i,i=4294967295,q=2\x1b\\";

/// The image `ABORT` deletes.
const NO_IMAGE: u32 = u32::MAX;

/// Removes every image shown, with its data, and ends one sent in part, as
/// `ABORT` does. It may be one that another server sent, before an update.
pub const DELETE_SHOWN: &[u8] =
    b"\x1b_Gm=0,q=2;\x1b\\\x1b_Ga=d,d=i,i=4294967295,q=2\x1b\\\x1b_Ga=d,d=A,q=2\x1b\\";

/// Removes an image and its data.
pub fn delete_image(image: u32) -> Vec<u8> {
    format!("\x1b_Ga=d,d=I,i={image},q=2\x1b\\").into_bytes()
}

/// An image as a program sent it, whole: the commands that bring it to a
/// client's terminal, which can go there in parts.
#[derive(Debug, PartialEq, Eq)]
pub struct Transmission {
    /// The image on the client's terminal.
    pub image: u32,
    bytes: Vec<u8>,
    /// Where each command ends in `bytes`.
    ends: Vec<usize>,
}

impl Transmission {
    fn new(image: u32) -> Self {
        Self {
            image,
            bytes: Vec::new(),
            ends: Vec::new(),
        }
    }

    /// Adds `cmd`, as several commands if it has more payload than one may
    /// carry. Each of the program's is split on its own, never joined with
    /// the next: it may be padded at its end.
    fn add(&mut self, cmd: &Command) {
        let more = |more: bool| Some(u8::from(more).to_string());
        if cmd.payload.len() <= MAX_PAYLOAD {
            return self.push(&cmd.encode(&[("m", more(cmd.more()))]));
        }
        let pieces = cmd.payload.chunks(MAX_PAYLOAD);
        let last = pieces.len() - 1;
        for (i, piece) in pieces.enumerate() {
            let piece = Command {
                keys: if i == 0 {
                    cmd.keys.clone()
                } else {
                    HashMap::new()
                },
                payload: piece.to_vec(),
            };
            self.push(&piece.encode(&[("m", more(i < last || cmd.more()))]));
        }
    }

    fn push(&mut self, command: &[u8]) {
        self.bytes.extend_from_slice(command);
        self.ends.push(self.bytes.len());
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// What it takes up in the handover.
    fn room(&self) -> usize {
        crate::upgrade::as_text::room(&self.bytes)
    }

    /// Whole commands from `at` on, as many as fit `room`, but at least one.
    pub fn part(&self, at: usize, room: usize) -> &[u8] {
        let next = self.ends.partition_point(|&end| end <= at);
        let fit = self.ends.partition_point(|&end| end <= at + room);
        let end = fit.saturating_sub(1).max(next);
        &self.bytes[at..self.ends.get(end).copied().unwrap_or(self.len())]
    }

    /// The first command, which has the image's format and size.
    fn first(&self) -> Option<Command> {
        let first = self.part(0, 0);
        Some(Command::parse(
            first.strip_prefix(b"\x1b_G")?.strip_suffix(b"\x1b\\")?,
        ))
    }
}

/// Transmitted images kept to send again to a client that attaches later.
const KEEP_IMAGES: usize = 32;

/// How many places images have in one pane, history included; the oldest go.
/// Each is a command to the client's terminal, again whenever it moves.
const MOST_PLACES: usize = 4096;

/// A transmission the program has not finished. The terminal gets it once it
/// is whole: no other command may come between its chunks, and another pane
/// may be sending one too.
struct Unfinished {
    transmission: Transmission,
    /// The program's first command, which has what to answer and where to
    /// show it.
    first: Command,
    /// Whether to show it once complete.
    show: bool,
}

/// A pane's images, shared between its reader thread, which handles the
/// program's commands, and the server's main thread, which draws them.
#[derive(Default)]
pub struct PaneGraphics {
    /// Whether the attached client shows images. Without that, commands
    /// are dropped, as the terminal would.
    pub enabled: bool,
    /// The size of a cell in pixels on the client's terminal.
    pub cell: (u16, u16),
    /// The program's image ids and numbers mapped to the client's ids.
    ids: HashMap<u32, u32>,
    /// The same the other way round.
    names: HashMap<u32, u32>,
    unfinished: Option<Unfinished>,
    /// The image the last command ended with an empty piece: whole, or
    /// broken off by an imkr in the pane if `NO_IMAGE` is deleted next.
    ended_empty: Option<u32>,
    pub placements: Vec<Placement>,
    /// Images that are new since the main thread last looked.
    pub fresh: Vec<Arc<Transmission>>,
    /// Answers for the program, written to its pty by the main thread.
    pub replies: Vec<Vec<u8>>,
    /// The images kept to send again, oldest first.
    pub kept: Vec<Arc<Transmission>>,
    /// Images may have left `known` since the main thread last looked.
    /// Finding out which takes as long as there are images, so it does so
    /// only then.
    pub dropped: bool,
}

/// What handling a command did to the cursor: move it past an image.
pub struct Advance {
    pub cols: u16,
    pub rows: u16,
}

impl PaneGraphics {
    /// Handles one command from the program. `cursor` is where the cursor
    /// is, as (absolute row, column). Returns how far the cursor moves past
    /// an image that was shown there.
    pub fn handle(&mut self, body: &[u8], cursor: (usize, u16)) -> Option<Advance> {
        if !self.enabled {
            return None;
        }
        let cmd = Command::parse(body);
        let ended_empty = self.ended_empty.take();

        // A further chunk of a transmission carries only `m` and data.
        let continues = !cmd.keys.contains_key("a") && !cmd.keys.contains_key("i");
        if let Some(mut unfinished) = self.unfinished.take_if(|_| continues) {
            // Terminals differ in which other keys they heed here.
            let mut chunk = cmd.clone();
            chunk.keys.retain(|k, _| k == "m");
            unfinished.transmission.add(&chunk);
            if cmd.payload.is_empty() && !cmd.more() {
                self.ended_empty = Some(unfinished.transmission.image);
            }
            return self.go_on(unfinished, cmd.more(), cursor);
        }
        // The rest of an image whose start was not seen, as after an update.
        if cmd.keys.keys().all(|k| k == "m" || k == "q") {
            return None;
        }

        if matches!(cmd.action(), "q" | "t" | "T") && !cmd.sends_data() {
            self.unfinished = None;
            let refused = reply(&cmd, "EINVAL:only t=d is supported");
            self.replies.extend(refused);
            return None;
        }

        match cmd.action() {
            // "Can you show images?" Yes.
            "q" => {
                if let Some(reply) = reply(&cmd, "OK") {
                    self.replies.push(reply);
                }
                None
            }
            action @ ("t" | "T") => {
                let image = self.image_for(&cmd);
                // Only data goes to the client now; where to show it is
                // worked out when drawing.
                let mut transmit = cmd.clone();
                let keys = [("a", "t"), ("i", &image.to_string()), ("q", "2")];
                transmit
                    .keys
                    .extend(keys.map(|(k, v)| (k.into(), v.into())));
                transmit.keys.retain(|k, _| k != "I" && k != "p");
                let mut transmission = Transmission::new(image);
                transmission.add(&transmit);
                let more = cmd.more();
                let unfinished = Unfinished {
                    transmission,
                    show: action == "T",
                    first: cmd,
                };
                self.go_on(unfinished, more, cursor)
            }
            "p" => {
                let id = cmd.number("i").or(cmd.number("I"))?;
                let Some(&image) = self.ids.get(&id) else {
                    if let Some(reply) = reply(&cmd, "ENOENT:no such image") {
                        self.replies.push(reply);
                    }
                    return None;
                };
                // The size is known from when the image was sent.
                let first = self.first_command(image).unwrap_or_default();
                if let Some(reply) = reply(&cmd, "OK") {
                    self.replies.push(reply);
                }
                self.place(image, &cmd, &first, cursor, true)
            }
            "d" => {
                if let Some(image) = ended_empty.filter(|_| cmd.number("i") == Some(NO_IMAGE)) {
                    self.never_came(image);
                }
                self.delete(&cmd);
                None
            }
            _ => None,
        }
    }

    /// The client's id for the program's image, a new one for a new image
    /// or one without an id.
    fn image_for(&mut self, cmd: &Command) -> u32 {
        match cmd.number("i").or(cmd.number("I").map(|n| n | 1 << 31)) {
            Some(id) => {
                let image = *self.ids.entry(id).or_insert_with(next_id);
                self.names.insert(image, id);
                image
            }
            None => next_id(),
        }
    }

    /// Waits for the next chunk of a transmission if there is `more`, else
    /// takes the image in, answers the program and shows it if asked to.
    fn go_on(
        &mut self,
        unfinished: Unfinished,
        more: bool,
        cursor: (usize, u16),
    ) -> Option<Advance> {
        if more {
            self.unfinished = Some(unfinished);
            return None;
        }
        let Unfinished {
            transmission,
            first,
            show,
        } = unfinished;
        let image = transmission.image;
        self.keep(transmission);
        if let Some(reply) = reply(&first, "OK") {
            self.replies.push(reply);
        }
        show.then(|| self.place(image, &first, &first, cursor, false))
            .flatten()
    }

    /// Takes in a whole image in place of an older one with its id, which
    /// loses its places, and forgets the oldest images beyond the limit.
    fn keep(&mut self, transmission: Transmission) {
        let image = transmission.image;
        let transmission = Arc::new(transmission);
        self.placements.retain(|p| p.image != image);
        self.kept.retain(|t| t.image != image);
        self.kept.push(Arc::clone(&transmission));
        if self.kept.len() > KEEP_IMAGES {
            let oldest = self.kept.remove(0);
            self.dropped |= !self.names.contains_key(&oldest.image);
        }
        self.fresh.push(transmission);
    }

    /// The first command sent for `image`, which has its format and size.
    fn first_command(&self, image: u32) -> Option<Command> {
        self.kept.iter().find(|t| t.image == image)?.first()
    }

    /// The images the program can still show, or that show now.
    pub fn known(&self) -> HashSet<u32> {
        let kept = self.kept.iter().map(|t| t.image);
        let placed = self.placements.iter().map(|p| p.image);
        kept.chain(placed)
            .chain(self.ids.values().copied())
            .collect()
    }

    /// Shows `image` at the cursor, sized from `place` or else from the
    /// image data in `data`. Returns how far the cursor moves past it. One
    /// that just came has no place yet: looking for it takes as long as
    /// there are places.
    fn place(
        &mut self,
        image: u32,
        place: &Command,
        data: &Command,
        cursor: (usize, u16),
        may_have_one: bool,
    ) -> Option<Advance> {
        let pixels = pixel_size(data);
        let given = |key| place.number(key).is_some_and(|n| n > 0);
        let size_from = if given("c") || given("r") {
            place
        } else {
            data
        };
        let (cols, rows) = cell_size(size_from, pixels, self.cell)?;
        let id = place.number("p").unwrap_or(1);
        if may_have_one {
            self.placements
                .retain(|p| !(p.image == image && p.id == id));
        }
        self.placements.push(Placement {
            image,
            id,
            row: cursor.0,
            col: cursor.1,
            cols,
            rows,
        });
        if self.placements.len() > MOST_PLACES {
            let oldest = self.placements.remove(0);
            self.dropped |= !self.names.contains_key(&oldest.image);
        }
        (place.get("C") != Some("1")).then_some(Advance { cols, rows })
    }

    /// `a=d`: removes placements, by image or all. Capital letters free the
    /// image data too.
    fn delete(&mut self, cmd: &Command) {
        self.dropped = true;
        let what = cmd.get("d").unwrap_or("a");
        match what {
            "i" | "I" => {
                let Some(id) = cmd.number("i") else { return };
                let Some(&image) = self.ids.get(&id) else {
                    return;
                };
                let only = cmd.number("p");
                self.placements
                    .retain(|p| p.image != image || only.is_some_and(|id| p.id != id));
                if what == "I" {
                    self.forget(image);
                }
            }
            "n" | "N" => {
                let Some(n) = cmd.number("I") else { return };
                let Some(&image) = self.ids.get(&(n | 1 << 31)) else {
                    return;
                };
                self.placements.retain(|p| p.image != image);
                if what == "N" {
                    self.forget(image);
                }
            }
            // Everything else, all placements and by position alike, clears
            // them all: close enough for what programs use.
            _ => {
                let images: Vec<u32> = self.placements.iter().map(|p| p.image).collect();
                self.placements.clear();
                if what.chars().all(|c| c.is_ascii_uppercase()) {
                    for image in images {
                        self.forget(image);
                    }
                }
            }
        }
    }

    /// What was taken for a whole image is part of one: nobody gets it.
    fn never_came(&mut self, image: u32) {
        self.fresh.retain(|t| t.image != image);
        self.placements.retain(|p| p.image != image);
        self.forget(image);
    }

    fn forget(&mut self, image: u32) {
        if let Some(id) = self.names.remove(&image) {
            self.ids.remove(&id);
        }
        self.kept.retain(|t| t.image != image);
    }

    /// Removes placements on the screen when it is cleared. `history` is the
    /// number of lines above the screen, `all` includes the history.
    pub fn clear_screen(&mut self, history: usize, all: bool) {
        let names = &self.names;
        let dropped = &mut self.dropped;
        self.placements.retain(|p| {
            let stays = !all && p.row < history;
            *dropped |= !stays && !names.contains_key(&p.image);
            stays
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_splits_text_and_commands() {
        let mut s = Scanner::default();
        let out = s.feed(b"hi\x1b_Ga=T,f=100;QUJD\x1b\\there");
        assert_eq!(
            out,
            vec![
                Chunk::Text(b"hi".to_vec()),
                Chunk::Graphics(b"a=T,f=100;QUJD".to_vec()),
                Chunk::Text(b"there".to_vec()),
            ]
        );
    }

    #[test]
    fn scanner_joins_commands_split_across_reads() {
        let mut s = Scanner::default();
        let mut out = s.feed(b"x\x1b");
        out.extend(s.feed(b"_Ga=q"));
        out.extend(s.feed(b",i=1;AAAA\x1b"));
        out.extend(s.feed(b"\\y"));
        assert_eq!(
            out,
            vec![
                Chunk::Text(b"x".to_vec()),
                Chunk::Graphics(b"a=q,i=1;AAAA".to_vec()),
                Chunk::Text(b"y".to_vec()),
            ]
        );
    }

    #[test]
    fn other_escapes_pass_through() {
        let mut s = Scanner::default();
        assert_eq!(
            s.feed(b"\x1b[31mred\x1b_Xother\x1b\\"),
            vec![Chunk::Text(b"\x1b[31mred\x1b_Xother\x1b\\".to_vec())]
        );
    }

    /// The answer goes to the pane's program as if typed: a shell in front
    /// ran what a printed file put into the image's number.
    #[test]
    fn an_answer_to_a_program_types_nothing_the_program_chose() {
        for key in ["i", "I"] {
            let body = format!("a=q,{key}=1\rtouch owned\r;AAAA");
            let answer = reply(&Command::parse(body.as_bytes()), "OK").unwrap_or_default();
            assert!(
                !answer.contains(&b'\r'),
                "{:?}",
                String::from_utf8_lossy(&answer)
            );
        }
    }

    /// What is passed on goes to the user's terminal past every filter.
    #[test]
    fn an_image_brings_no_other_sequence_to_the_terminal() {
        for body in [
            b"a=T,f=24,s=1,v=1,i=7;AAAA\x1b]0;owned\x07".as_slice(),
            b"a=T,f=24,s=1,v=1,i=7,z=\x1b]0;AAAA",
        ] {
            let sent = Command::parse(body).encode(&[]);
            let inside = &sent[1..sent.len() - 2];
            assert!(
                !inside.contains(&0x1b),
                "{:?}",
                String::from_utf8_lossy(&sent)
            );
        }
    }

    #[test]
    fn commands_parse_and_encode() {
        let cmd = Command::parse(b"a=T,i=7,f=100,m=1;AAAA");
        assert_eq!(cmd.action(), "T");
        assert_eq!(cmd.number("i"), Some(7));
        assert!(cmd.more());
        let encoded = cmd.encode(&[
            ("i", Some("42".into())),
            ("m", None),
            ("q", Some("2".into())),
        ]);
        assert_eq!(encoded, b"\x1b_Ga=T,f=100,i=42,q=2;AAAA\x1b\\");
        assert_eq!(Command::parse(b"m=0;BBBB").action(), "t");
    }

    #[test]
    fn replies_follow_the_quiet_key() {
        let query = Command::parse(b"a=q,i=31,s=1,v=1,f=24;AAAA");
        assert_eq!(reply(&query, "OK").unwrap(), b"\x1b_Gi=31;OK\x1b\\");
        assert_eq!(reply(&Command::parse(b"a=q,i=1,q=2"), "OK"), None);
        assert_eq!(reply(&Command::parse(b"a=q,i=1,q=1"), "OK"), None);
        assert!(reply(&Command::parse(b"a=q,i=1,q=1"), "ENOENT").is_some());
        assert_eq!(reply(&Command::parse(b"a=q"), "OK"), None);
    }

    fn enabled() -> PaneGraphics {
        PaneGraphics {
            enabled: true,
            cell: (10, 20),
            ..Default::default()
        }
    }

    #[test]
    fn disabled_panes_drop_commands() {
        let mut g = PaneGraphics::default();
        assert!(g.handle(b"a=q,i=1", (0, 0)).is_none());
        assert!(g.replies.is_empty() && g.fresh.is_empty());
    }

    #[test]
    fn queries_get_an_ok() {
        let mut g = enabled();
        g.handle(b"a=q,i=31,s=1,v=1,f=24;AAAA", (0, 0));
        assert_eq!(g.replies, vec![b"\x1b_Gi=31;OK\x1b\\".to_vec()]);
    }

    /// The names mean files and shared memory of the client's machine, which
    /// need not be the program's (#2075). `L2V0Yy9wYXNzd2Q=` is a path.
    #[test]
    fn only_image_data_sent_along_reaches_the_terminal() {
        for medium in ["f", "t", "s", "F", "T", "S", "x", "dd"] {
            for action in ["t", "T", "q"] {
                let mut g = enabled();
                let asks = format!("a={action},t={medium},f=100,i=7,c=2,r=2;L2V0Yy9wYXNzd2Q=");
                assert!(g.handle(asks.as_bytes(), (0, 0)).is_none());
                assert!(g.fresh.is_empty() && g.kept.is_empty(), "{asks}");
                assert_eq!(g.placements, [], "{asks}");
                let refused = b"\x1b_Gi=7;EINVAL:only t=d is supported\x1b\\".to_vec();
                assert_eq!(g.replies, [refused], "{asks}");
            }
        }
        let mut g = enabled();
        g.handle(b"a=T,t=d,f=24,s=10,v=10,i=7;AAAA", (0, 0));
        assert_eq!((g.fresh.len(), g.placements.len()), (1, 1));
    }

    /// Terminals wait for more at any `m` but 0. One that waits takes the
    /// next image, of another pane perhaps, for the rest of this one.
    #[test]
    fn the_terminal_waits_for_more_exactly_as_long_as_imkr_does() {
        let sent = |g: &PaneGraphics| String::from_utf8(g.fresh[0].bytes.clone()).unwrap();
        let mut g = enabled();
        g.handle(b"a=t,f=24,i=1,m=2;AAAA", (0, 0));
        assert_eq!(g.fresh.len(), 0);
        g.handle(b"m=0;BBBB", (0, 0));
        assert!(sent(&g).contains("m=1") && sent(&g).contains("m=0;BBBB"));
        for odd in ["m=x", "m=-1", "m=99999999999"] {
            let mut g = enabled();
            g.handle(format!("a=t,f=24,i=1,{odd};AAAA").as_bytes(), (0, 0));
            assert!(sent(&g).contains("m=0"), "{}", sent(&g));
        }
    }

    /// Ghostty goes by the keys of a later chunk too.
    #[test]
    fn a_later_chunk_brings_only_its_data() {
        let mut g = enabled();
        g.handle(b"a=t,f=100,i=7,m=1;AAAA", (0, 0));
        g.handle(b"t=f,f=24,s=9,m=1;BBBB", (0, 0));
        g.handle(b"t=s,m=0;CCCC", (0, 0));
        let sent = String::from_utf8(g.fresh[0].bytes.clone()).unwrap();
        assert!(
            sent.ends_with("\x1b_Gm=1;BBBB\x1b\\\x1b_Gm=0;CCCC\x1b\\"),
            "{sent}"
        );
    }

    /// Nor do the chunks of one that was refused go to an earlier image.
    #[test]
    fn the_chunks_of_a_refused_image_are_dropped() {
        let mut g = enabled();
        g.handle(b"a=t,f=24,i=1,m=1;AAAA", (0, 0));
        g.handle(b"a=t,t=f,f=100,i=2,m=1;L2V0", (0, 0));
        g.handle(b"m=0;Yy9w", (0, 0));
        assert!(g.fresh.is_empty() && g.unfinished.is_none());
    }

    #[test]
    fn transmit_and_show_places_the_image_and_moves_the_cursor() {
        let mut g = enabled();
        let advance = g.handle(b"a=T,f=24,s=40,v=40,i=5;AAAA", (12, 3)).unwrap();
        assert_eq!((advance.cols, advance.rows), (4, 2));
        let image = g.placements[0].image;
        assert_eq!(
            g.placements[0],
            Placement {
                image,
                id: 1,
                row: 12,
                col: 3,
                cols: 4,
                rows: 2
            }
        );
        // The data goes out as a plain transmission with the client's id.
        let out = String::from_utf8(g.fresh[0].bytes.clone()).unwrap();
        assert!(out.contains("a=t") && out.contains(&format!("i={image}")) && out.contains("q=2"));
        // Shown again later by the program's id: the same image.
        g.handle(b"a=p,i=5,p=2,C=1", (30, 0));
        assert_eq!(g.placements.len(), 2);
        assert_eq!(g.placements[1].image, image);
        assert_eq!((g.placements[1].cols, g.placements[1].rows), (4, 2));
    }

    #[test]
    fn chunked_transmissions_show_once_complete() {
        let mut g = enabled();
        assert!(g.handle(b"a=T,f=24,s=20,v=20,m=1;AAAA", (0, 0)).is_none());
        assert!(g.placements.is_empty(), "{:?}", g.placements);
        assert!(g.handle(b"m=1;BBBB", (0, 0)).is_none());
        assert!(g.handle(b"m=0;CCCC", (0, 0)).is_some());
        assert_eq!(g.placements.len(), 1);
        assert_eq!(g.fresh.len(), 1);
        assert_eq!(g.fresh[0].ends.len(), 3);
    }

    /// "When re-transmitting image data for a specific id, the existing image
    /// and all its placements must be deleted."
    #[test]
    fn an_image_sent_again_loses_its_places() {
        let mut g = enabled();
        g.handle(b"a=T,f=24,s=10,v=10,i=1,p=7;AAAA", (0, 0));
        g.handle(b"a=t,f=24,s=10,v=10,i=1;BBBB", (0, 0));
        assert_eq!(g.placements, []);
    }

    #[test]
    fn the_rest_of_an_image_that_did_not_start_here_is_dropped() {
        let mut g = enabled();
        g.handle(b"m=1;AAAA", (0, 0));
        g.handle(b"m=0;AAAA", (0, 0));
        assert!(g.fresh.is_empty() && g.unfinished.is_none());
    }

    #[test]
    fn delete_removes_placements_and_frees_images() {
        let mut g = enabled();
        g.handle(b"a=T,f=24,s=10,v=10,i=1;AAAA", (0, 0));
        g.handle(b"a=T,f=24,s=10,v=10,i=2;AAAA", (1, 0));
        g.handle(b"a=d,d=i,i=1", (0, 0));
        assert_eq!(g.placements.len(), 1);
        g.handle(b"a=d,d=A", (0, 0));
        assert!(g.placements.is_empty(), "{:?}", g.placements);
        // The first was only hidden, the second is freed.
        assert_eq!(g.known(), [g.ids[&1]].into());
    }

    /// 0 columns or rows are as if not given (#2081), also when the image is
    /// placed later.
    #[test]
    fn a_size_of_zero_cells_is_none_given() {
        let mut g = enabled();
        g.cell = (10, 20);
        g.handle(b"a=T,f=24,s=40,v=40,i=7,c=0,r=0;AAAA", (0, 0));
        g.handle(b"a=p,i=7,p=2,c=0,r=0", (0, 0));
        g.handle(b"a=p,i=7,p=3,c=0,r=5", (0, 0));
        let sizes: Vec<_> = g.placements.iter().map(|p| (p.cols, p.rows)).collect();
        assert_eq!(sizes, [(4, 2), (4, 2), (4, 5)]);
        // A place with a size replaces the one before, one without does not.
        g.handle(b"a=p,i=7,p=3,c=2,r=2", (0, 0));
        g.handle(b"a=t,f=32,i=9;AAAA", (0, 0));
        g.handle(b"a=p,i=9,c=1,r=1", (0, 0));
        g.handle(b"a=p,i=9", (0, 0));
        let sizes: Vec<_> = g.placements.iter().map(|p| (p.cols, p.rows)).collect();
        assert_eq!(sizes, [(4, 2), (4, 2), (2, 2), (1, 1)]);
        // An image of no size shows nowhere.
        assert!(g.handle(b"a=T,f=24,s=0,v=0,i=8;AAAA", (0, 0)).is_none());
        assert_eq!(g.placements.len(), 4);
    }

    #[test]
    fn of_very_many_places_the_newest_stay() {
        let mut g = enabled();
        g.handle(b"a=T,f=24,s=10,v=20;AAAA", (0, 0));
        let nameless = g.placements[0].image;
        g.handle(b"a=t,f=24,s=10,v=20,i=1;AAAA", (0, 0));
        g.dropped = false;
        let most = u32::try_from(MOST_PLACES).unwrap();
        for id in 1..=most {
            g.handle(format!("a=p,i=1,p={id}").as_bytes(), (0, 0));
        }
        // The first image has no other place, and no program can show it.
        assert!(g.dropped && g.placements.iter().all(|p| p.image != nameless));
        g.handle(format!("a=p,i=1,p={}", most + 1).as_bytes(), (0, 0));
        let ids = g.placements.iter().map(|p| p.id);
        assert!(ids.eq(2..=most + 1));
    }

    /// An imkr in a pane ends an image it sent in part with `ABORT`: the
    /// part is no image to send on.
    #[test]
    fn what_an_imkr_in_the_pane_broke_off_is_not_sent_on() {
        for (broken_off, looked) in [(ABORT, false), (ABORT, true), (DELETE_SHOWN, false)] {
            let mut g = enabled();
            let commands = |commands: &[u8]| Scanner::default().feed(commands);
            let handle = |g: &mut PaneGraphics, chunk| match chunk {
                Chunk::Graphics(body) => drop(g.handle(&body, (0, 0))),
                Chunk::Text(text) => panic!("{text:?}"),
            };
            g.handle(b"a=t,f=24,s=100,v=100,i=7,q=2,m=1;AAAA", (0, 0));
            for chunk in commands(broken_off) {
                handle(&mut g, chunk);
                // The main thread may look in between.
                if looked {
                    g.fresh.clear();
                }
            }
            assert!(g.fresh.is_empty() && g.kept.is_empty(), "{:?}", g.fresh);
            // Said, so that it is not sent on if it was taken already.
            assert!(g.dropped && g.known().is_empty());

            // An image may end with an empty piece, also one deleted later.
            g.handle(b"a=t,f=24,s=100,v=100,i=7,q=2,m=1;AAAA", (0, 0));
            g.handle(b"m=0,q=2;", (0, 0));
            g.handle(b"a=d,d=i,i=8,q=2", (0, 0));
            g.handle(b"a=p,i=7", (0, 0));
            for chunk in commands(ABORT) {
                handle(&mut g, chunk);
            }
            assert_eq!((g.kept.len(), g.placements.len()), (1, 1));
        }
    }

    #[test]
    fn what_was_sent_is_kept_to_send_again() {
        let mut g = enabled();
        g.handle(b"a=T,f=24,s=10,v=10,i=1;AAAA", (0, 0));
        let sent = std::mem::take(&mut g.fresh);
        assert_eq!(sent.len(), 1);
        assert_eq!(g.kept, sent);
    }

    #[test]
    fn png_size_comes_from_the_header() {
        // The first 24 bytes of a 300x120 PNG.
        let mut head = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        head.extend_from_slice(&300u32.to_be_bytes());
        head.extend_from_slice(&120u32.to_be_bytes());
        let payload = crate::clipboard::base64_for_tests(&head);
        let cmd = Command {
            keys: [("f".to_owned(), "100".to_owned())].into(),
            payload: payload.into_bytes(),
        };
        assert_eq!(pixel_size(&cmd), Some((300, 120)));
        assert_eq!(cell_size(&cmd, pixel_size(&cmd), (10, 20)), Some((30, 6)));
        let given = Command::parse(b"f=100,c=5,r=2;AAAA");
        assert_eq!(cell_size(&given, None, (10, 20)), Some((5, 2)));
    }
}
