//! The conversations of a server's panes, read by one thread of their own:
//! the event loop only looks whether a transcript changed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;

use super::Conversation;
use super::model::Answer;
use super::page::{Page, Query};
use crate::agent::Meta;
use crate::locks::Recover;
use crate::seen::Stamp;

/// A pane's conversation: as good as the last look at its transcript.
#[derive(Debug, Default)]
pub struct Live {
    path: Option<PathBuf>,
    stamp: Option<Stamp>,
    read: Arc<Read>,
}

/// What was read of a conversation, shared with the threads that read.
#[derive(Debug, Default)]
pub struct Read {
    /// Held while a transcript is read: never waited for on the event loop.
    conversation: Mutex<Option<Conversation>>,
    latest: Mutex<Latest>,
    /// It is in the reader's queue already.
    queued: AtomicBool,
}

/// What the event loop wants to know of a conversation.
#[derive(Clone, Debug, Default)]
struct Latest {
    meta: Option<Meta>,
    closing: Option<Answer>,
}

impl Live {
    /// Looks at the transcript at `path`, and has it read if it changed.
    /// The stamp alone tells: a transcript only grows, so its size keeps two
    /// writes within a tick apart.
    pub fn look(&mut self, path: &Path) {
        if self.path.as_deref() != Some(path) {
            *self = Self {
                path: Some(path.to_owned()),
                ..Self::default()
            };
        }
        let stamp = std::fs::metadata(path).ok().map(|m| Stamp::of(&m));
        if stamp.is_none() || stamp == self.stamp {
            return;
        }
        self.stamp = stamp;
        if !self.read.queued.swap(true, Ordering::AcqRel) {
            // The thread lives as long as the server.
            let _ = reader().send((path.to_owned(), Arc::clone(&self.read)));
        }
    }

    /// The model and context of the last answer.
    pub fn meta(&self) -> Option<Meta> {
        self.read.latest.lock_ok().meta.clone()
    }

    /// The words that closed the latest turn; `None` while it goes on.
    pub fn closing(&self) -> Option<Answer> {
        self.read.latest.lock_ok().closing.clone()
    }

    /// For a thread that answers a request.
    pub fn read(&self) -> Arc<Read> {
        Arc::clone(&self.read)
    }
}

/// The thread that reads transcripts, started when the first is to be read.
fn reader() -> &'static Sender<(PathBuf, Arc<Read>)> {
    static READER: OnceLock<Sender<(PathBuf, Arc<Read>)>> = OnceLock::new();
    READER.get_or_init(|| {
        let (send, jobs) = channel::<(PathBuf, Arc<Read>)>();
        std::thread::spawn(move || {
            for (path, read) in jobs {
                // Before reading: what is written from now on asks again.
                read.queued.store(false, Ordering::Release);
                // One that cannot be read leaves the screen to go by; who
                // asks for it by a request is told why.
                let _ = read.with(&path, |_| Ok(()));
            }
        });
        send
    })
}

impl Read {
    /// `Conversation::page` of the transcript at `path` as it is now.
    pub fn page(&self, path: &Path, query: &Query) -> Result<Page> {
        self.with(path, |conversation| conversation.page(query))
    }

    /// Catches up with the transcript at `path` and hands it to `ask`.
    fn with<T>(&self, path: &Path, ask: impl FnOnce(&Conversation) -> Result<T>) -> Result<T> {
        let mut held = self.conversation.lock_ok();
        let conversation = match held.take() {
            Some(mut conversation) => {
                conversation.refresh()?;
                conversation
            }
            None => Conversation::latest(path)?,
        };
        let conversation = held.insert(conversation);
        *self.latest.lock_ok() = Latest {
            meta: conversation.meta.clone(),
            closing: conversation.held.closing(),
        };
        ask(conversation)
    }
}
