//! What an agent and its user said, and what the agent did, read from the
//! transcript the agent writes instead of from its screen.
//!
//! A transcript only grows, so its length is the clock: every entry says up
//! to where the file had been read when it last changed, and whoever has
//! seen everything up to an offset asks for what changed after it. That
//! holds over a restart of the server, with nothing to remember. Only the
//! new bytes are read, and only the latest entries held.
//!
//! Transcripts hold private things. Nothing of them is written anywhere,
//! and no error says what a line held.

mod asks;
mod calls;
mod card;
mod claude;
mod codex;
mod dialog;
mod held;
mod live;
mod model;
mod page;
mod place;
mod rows;
mod taken;
pub mod told;

use std::fs::File;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

pub use asks::{Asks, Room};
pub use card::card;
pub use dialog::{beside, shown};
use held::{Held, Limits};
pub use live::Live;
pub use model::{Answer, By, Call, CallState, Entry, NoteKind, What};
pub use page::{Page, Query, Shown, Source};
pub use place::Place;
pub use taken::taken;

use crate::agent::Meta;

/// How much of a transcript's end is read at first, and at most when no
/// turn begins in there: one can run for hours.
const TAILS: [u64; 2] = [2 * 1024 * 1024, 32 * 1024 * 1024];

/// A conversation, as far as it was read.
#[derive(Debug)]
pub struct Conversation {
    path: PathBuf,
    /// Tells it from every other one, also from another in the same place.
    id: String,
    /// Not known while the transcript has no line yet.
    writer: Option<Writer>,
    held: Held,
    /// How far the transcript was read.
    read: u64,
    /// What stood right before there: gone when the file was written anew.
    before: Vec<u8>,
    /// The model and context of the last answer.
    meta: Option<Meta>,
}

impl Conversation {
    /// The conversation in the transcript at `path`, its latest part with
    /// the words uncut. Needs no server.
    pub fn open(path: &Path) -> Result<Self> {
        let file = open(path)?;
        // An answer is looked for in here: the turn may lie far back.
        Self::tail(path, &file, TAILS[1], Limits::WORDS)
    }

    /// The latest part of the conversation at `path`, to be kept up to date.
    fn latest(path: &Path) -> Result<Self> {
        let file = open(path)?;
        let short = Self::tail(path, &file, TAILS[0], Limits::LIST)?;
        if short.held.turn().is_some() || short.held.lost == 0 {
            return Ok(short);
        }
        Self::tail(path, &file, TAILS[1], Limits::LIST)
    }

    /// What the last `length` bytes tell.
    fn tail(path: &Path, file: &File, length: u64, limits: Limits) -> Result<Self> {
        let meta = file.metadata()?;
        let from = rows::line_from(file, meta.len().saturating_sub(length))?;
        let mut conversation = Self {
            path: path.to_owned(),
            id: id_of(path, &meta),
            writer: None,
            held: Held::new(limits, from),
            read: from,
            before: Vec::new(),
            meta: None,
        };
        conversation.catch_up(file)?;
        Ok(conversation)
    }

    /// Reads what was written since; anew when another file took its place,
    /// it was written anew, or more was written than is held.
    fn refresh(&mut self) -> Result<()> {
        let file = open(&self.path)?;
        let meta = file.metadata()?;
        let grown = meta.len().checked_sub(self.read);
        let goes_on = id_of(&self.path, &meta) == self.id
            && grown.is_some_and(|by| by <= TAILS[1])
            && end_before(&file, self.read)? == self.before;
        if goes_on {
            return self.catch_up(&file);
        }
        let mut anew = Self::latest(&self.path)?;
        if anew.id == self.id {
            // The cursors told so far are of what stood there before.
            anew.held.lost = anew.read;
        }
        *self = anew;
        Ok(())
    }

    fn catch_up(&mut self, file: &File) -> Result<()> {
        if self.writer.is_none() {
            self.writer = Writer::of(file)?;
        }
        let Some(writer) = &mut self.writer else {
            return Ok(());
        };
        let (held, latest) = (&mut self.held, &mut self.meta);
        self.read = rows::read(file, self.read, |row| {
            held.at_row(row.start, row.end);
            if let Some(meta) = writer.take(held, row.bytes) {
                *latest = Some(meta);
            }
            true
        })
        .with_context(|| format!("could not read {}", self.path.display()))?;
        self.before = end_before(file, self.read)?;
        Ok(())
    }

    /// What the agent answered to the message `text`, given to it at
    /// `since_ms` or later: the closing words of the turn it was part of, or
    /// the latest ones of a turn that goes on. `text` is the message as it
    /// was delivered, imkr's header included; line breaks do not matter. Of
    /// several times the latest counts. `None` when the agent was not given
    /// it, or has said nothing yet.
    pub fn answer_to(&self, text: &str, since_ms: u64) -> Option<Answer> {
        self.held.answer_in(self.turn_with(text, since_ms)?)
    }

    /// Whether the user stopped the turn the message was part of (Esc); the
    /// message is told as for `answer_to`.
    pub fn stopped(&self, text: &str, since_ms: u64) -> bool {
        let interrupted = What::Note {
            note: NoteKind::Interrupted,
            text: String::new(),
        };
        self.turn_with(text, since_ms).is_some_and(|turn| {
            let mut entries = self.held.kept().iter().map(|kept| &kept.entry);
            entries.any(|entry| entry.turn == turn && entry.what == interrupted)
        })
    }

    /// The turn the message `text` was part of, given at `since_ms` or
    /// later.
    fn turn_with(&self, text: &str, since_ms: u64) -> Option<&str> {
        // The caller may know the second only.
        let since = since_ms / 1000 * 1000;
        // Delivered without what could steer a terminal.
        let sought = told::messages(&crate::plain::lines(text), By::User).pop()?;
        let asked = self.held.kept().iter().rev().map(|kept| &kept.entry);
        asked
            .filter(|entry| entry.at >= since && !entry.gone)
            .find_map(|entry| match &entry.what {
                What::Prompt { address, text, .. } => {
                    let same = sought.is(address.as_deref(), text);
                    same.then_some(entry.turn.as_str())
                }
                _ => None,
            })
    }
}

/// The agent that wrote a transcript, with what has to be known of the
/// lines before to read the next.
#[derive(Debug)]
enum Writer {
    Claude,
    Codex(codex::Reader),
}

impl Writer {
    /// Told by how the first line begins: Codex's describes the session.
    /// `None` until there is enough of it.
    fn of(file: &File) -> Result<Option<Self>> {
        let mut begin = [0; 256];
        let length = file.read_at(&mut begin, 0)?;
        let begin = &begin[..length];
        let codex = b"\"session_meta\"";
        if begin.windows(codex.len()).any(|w| w == codex) {
            return Ok(Some(Self::Codex(codex::Reader::default())));
        }
        let enough = length == 256 || begin.contains(&b'\n');
        Ok(enough.then_some(Self::Claude))
    }

    /// Takes in a line, and returns what it tells about the model.
    fn take(&mut self, held: &mut Held, line: &[u8]) -> Option<Meta> {
        match self {
            Self::Claude => claude::take(held, line),
            Self::Codex(reader) => {
                reader.take(held, line);
                None
            }
        }
    }
}

/// The transcript's name, which the agent made for the session, and the
/// file's number: one put in its place has another.
fn id_of(path: &Path, meta: &std::fs::Metadata) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    format!("{name}.{:x}", meta.ino())
}

/// The last bytes of `file` before `offset`.
fn end_before(file: &File, offset: u64) -> Result<Vec<u8>> {
    let from = offset.saturating_sub(256);
    let mut end = vec![0; usize::try_from(offset - from)?];
    file.read_exact_at(&mut end, from)?;
    Ok(end)
}

/// Opens the transcript at `path`: a file of this user's, nothing that
/// could block or belong to someone else.
fn open(path: &Path) -> Result<File> {
    let unreadable = || format!("could not read {}", path.display());
    let kind = std::fs::metadata(path).with_context(unreadable)?;
    ensure!(kind.is_file(), "{} is not a file", path.display());
    let file = File::open(path).with_context(unreadable)?;
    ensure!(
        crate::protocol::is_own(&file.metadata()?),
        "{} belongs to another user",
        path.display()
    );
    Ok(file)
}

/// Milliseconds since 1970 of `2026-12-24T11:38:53.120Z`, 0 for none.
fn millis(stamp: &Value) -> u64 {
    let Some(stamp) = stamp.as_str() else {
        return 0;
    };
    let seconds = crate::heard::seconds(stamp).unwrap_or_default();
    let fraction = stamp.get(20..23).and_then(|ms| ms.parse::<u64>().ok());
    seconds * 1000 + fraction.unwrap_or_default()
}

#[cfg(test)]
mod tests;
