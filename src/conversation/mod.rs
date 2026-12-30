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

mod calls;
mod claude;
mod codex;
mod held;
mod model;
mod rows;
mod told;

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use held::{Held, Limits};
use model::{Answer, By, What};

/// How much of a transcript's end is read at first, and at most when no
/// turn begins in there: one can run for hours.
const TAILS: [u64; 2] = [2 * 1024 * 1024, 32 * 1024 * 1024];

/// A conversation, as far as it was read.
#[derive(Debug)]
pub struct Conversation {
    path: PathBuf,
    writer: Writer,
    held: Held,
    /// How far the transcript was read.
    read: u64,
}

impl Conversation {
    /// The conversation in the transcript at `path`, its latest part with
    /// the words uncut. Needs no server.
    pub fn open(path: &Path) -> Result<Self> {
        let file = open(path)?;
        let length = file.metadata()?.len();
        // An answer is looked for in here: the turn may lie far back.
        Self::read_from(path, &file, length.saturating_sub(TAILS[1]), Limits::WORDS)
    }

    fn read_from(path: &Path, file: &File, offset: u64, limits: Limits) -> Result<Self> {
        let from = rows::line_from(file, offset)?;
        let mut conversation = Self {
            path: path.to_owned(),
            writer: Writer::of(file)?,
            held: Held::new(limits, from),
            read: from,
        };
        conversation.catch_up(file)?;
        Ok(conversation)
    }

    /// Reads what was written since.
    fn catch_up(&mut self, file: &File) -> Result<()> {
        let (held, writer) = (&mut self.held, &mut self.writer);
        self.read = rows::read(file, self.read, |row| {
            held.at_row(row.start, row.end);
            writer.take(held, row.bytes);
            true
        })
        .with_context(|| format!("could not read {}", self.path.display()))?;
        Ok(())
    }

    /// What the agent answered to the message `text`, given to it at
    /// `since_ms` or later: the closing words of the turn it was part of, or
    /// the latest ones of a turn that goes on. `text` is the message as it
    /// was delivered, imkr's header included; line breaks do not matter. Of
    /// several times the latest counts. `None` when the agent was not given
    /// it, or has said nothing yet.
    pub fn answer_to(&self, text: &str, since_ms: u64) -> Option<Answer> {
        // The caller may know the second only.
        let since = since_ms / 1000 * 1000;
        let sought = told::messages(text, By::User).pop()?;
        let asked = self.held.kept().iter().rev().map(|kept| &kept.entry);
        let turn = asked
            .filter(|entry| entry.at >= since && !entry.gone)
            .find_map(|entry| match &entry.what {
                What::Prompt { address, text, .. } => {
                    let same = sought.is(address.as_deref(), text);
                    same.then_some(&entry.turn)
                }
                _ => None,
            })?;
        self.held.answer_in(turn)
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
    fn of(file: &File) -> Result<Self> {
        let mut begin = [0; 256];
        let length = file.read_at(&mut begin, 0)?;
        let codex = b"\"session_meta\"";
        let found = begin[..length].windows(codex.len()).any(|w| w == codex);
        Ok(if found {
            Self::Codex(codex::Reader::default())
        } else {
            Self::Claude
        })
    }

    fn take(&mut self, held: &mut Held, line: &[u8]) {
        match self {
            Self::Claude => {
                claude::take(held, line);
            }
            Self::Codex(reader) => reader.take(held, line),
        }
    }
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
