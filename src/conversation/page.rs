//! A conversation in parts: what changed since a cursor, what came before
//! an entry, and a single entry with its texts uncut.

use std::fs::File;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::asks::Asks;
use super::held::{Held, Limits};
use super::model::{Answer, Entry, Turn};
use super::{Conversation, TAILS, Writer, open, rows};
use crate::agent::Meta;
use crate::layout::PaneId;

/// How many entries a page has when nobody says, and at most.
const PAGE: usize = 200;
const MOST: usize = 500;

/// How much text a page has at most, in bytes, beyond its first entry: a
/// control character is six bytes in JSON, and the whole must fit into
/// `protocol::MAX_FRAME`.
const TEXT: usize = 2 * 1024 * 1024;

/// What is asked of a conversation. Without `before` and `entry` it is what
/// changed since the cursor `since`, or the latest without one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Query {
    /// The `cursor` of the page before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The entries before the one with this `order`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
    /// The entry with this `order` alone, uncut.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// A part of the conversation in a pane, as `Request::Conversation` is
/// answered.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shown {
    pub pane: PaneId,
    /// The agent, and what it does by `AgentState::name`; none without one.
    pub agent: Option<String>,
    pub state: Option<String>,
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<Meta>,
    /// What it waits for the user to say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asks: Option<Asks>,
    #[serde(flatten)]
    pub page: Page,
}

impl Shown {
    /// Whether it tells whoever got `before` last something new.
    pub fn is_news(&self, before: Option<&Self>) -> bool {
        let Some(before) = before else {
            return true;
        };
        let page = &self.page;
        self.begins_anew(Some(before))
            || !page.entries.is_empty()
            || (&page.turn, &page.answer) != (&before.page.turn, &before.page.answer)
            || (&self.agent, &self.state) != (&before.agent, &before.state)
            || (&self.meta, &self.asks) != (&before.meta, &before.asks)
    }

    /// Whether what was told until `before` counts no more. Off the screen
    /// every answer is a whole one, and only the first begins something.
    pub fn begins_anew(&self, before: Option<&Self>) -> bool {
        let changed = before.is_none_or(|before| before.source != self.source);
        changed || (self.page.fresh && self.source != Source::Screen)
    }
}

/// Where a conversation is known from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Transcript,
    /// Its agent names no transcript: only the last words, off the screen.
    #[default]
    Screen,
    #[serde(other)]
    Unknown,
}

/// A part of a conversation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Page {
    /// Another conversation has another id.
    pub id: String,
    /// Not a change to what the cursor had seen: begin anew with this.
    pub fresh: bool,
    /// What to ask with for what changes after this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// More changed than fits: ask again at once.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// There are entries before the first of these.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub older: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<Turn>,
    /// What the agent said last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
    pub entries: Vec<Entry>,
}

impl Conversation {
    /// The part `query` asks for.
    pub fn page(&self, query: &Query) -> Result<Page> {
        let limit = query.limit.unwrap_or(PAGE).clamp(1, MOST);
        let part = match (query.entry, query.before) {
            (Some(order), _) => self.whole(order)?,
            (None, Some(order)) => self.before(order, limit)?,
            (None, None) => query
                .since
                .as_deref()
                .and_then(|cursor| self.since(cursor, limit))
                .unwrap_or_else(|| self.newest(limit)),
        };
        Ok(Page {
            id: self.id.clone(),
            turn: self.held.turn().cloned(),
            answer: self.held.answer(),
            ..part
        })
    }

    fn cursor(&self, read: u64) -> String {
        format!("{}:{read}", self.id)
    }

    /// The latest entries.
    fn newest(&self, limit: usize) -> Page {
        let (entries, all) = last_of(&self.held, limit, |_| true);
        Page {
            fresh: true,
            cursor: Some(self.cursor(self.read)),
            older: self.held.lost > 0 || !all,
            entries,
            ..Page::default()
        }
    }

    /// What changed since `cursor`; `None` when that is not to be told any
    /// more, or the cursor is another conversation's.
    fn since(&self, cursor: &str, limit: usize) -> Option<Page> {
        let (id, seen) = cursor.rsplit_once(':')?;
        let seen: u64 = seen.parse().ok()?;
        if id != self.id || seen < self.held.lost || seen > self.read {
            return None;
        }
        let kept = self.held.kept().iter().map(|kept| &kept.entry);
        let mut changed: Vec<&Entry> = kept.filter(|entry| entry.rev > seen).collect();
        changed.sort_by_key(|entry| (entry.rev, entry.order));
        let mut entries: Vec<Entry> = Vec::new();
        let mut text = 0;
        for entry in &changed {
            text += entry.size();
            let full = entries.len() >= limit || text > TEXT;
            // Those of one line go together: the cursor cannot part them.
            if full && entries.last().is_some_and(|last| last.rev < entry.rev) {
                break;
            }
            entries.push((*entry).clone());
        }
        let more = entries.len() < changed.len();
        let last = entries.last().filter(|_| more);
        Some(Page {
            cursor: Some(self.cursor(last.map_or(self.read, |entry| entry.rev))),
            more,
            entries,
            ..Page::default()
        })
    }

    /// The entries before `order`, read from the file.
    fn before(&self, order: u64, limit: usize) -> Result<Page> {
        let file = open(&self.path)?;
        let mut order = order;
        loop {
            let held = self.held_before(&file, order)?;
            let (entries, all) = last_of(&held, limit, |entry| entry.order < order);
            // All of it taken back: on from the line the user went back to.
            let gone_to = held.back_to().filter(|_| entries.is_empty());
            if let Some(line) = gone_to
                && let Some(end) = end_of_line(&file, line, order)?
            {
                order = end;
                continue;
            }
            return Ok(Page {
                older: !entries.is_empty() && (held.lost > 0 || !all),
                entries,
                ..Page::default()
            });
        }
    }

    /// The stretch of the file before `order`, longer when a short one has
    /// no entry that counts.
    fn held_before(&self, file: &File, order: u64) -> Result<Held> {
        let read = |tail: u64| {
            let from = rows::line_from(file, order.saturating_sub(tail))?;
            // On past `order`: later lines end calls, and take back what the
            // user went back over.
            let held = Held::new(Limits::LIST, from).up_to(order);
            self.stretch(file, held, |_, row| row < order + TAILS[1])
        };
        let held = read(TAILS[0])?;
        let counts = held.kept().iter().any(|kept| !kept.entry.gone);
        if counts || held.from == 0 {
            return Ok(held);
        }
        read(TAILS[1])
    }

    /// The entry at `order` with its texts uncut.
    fn whole(&self, order: u64) -> Result<Page> {
        let file = open(&self.path)?;
        let from = rows::line_at(&file, order)?;
        let mut id = None;
        let held = Held::new(Limits::WHOLE, from);
        let held = self.stretch(&file, held, |held, row| {
            if id.is_none() {
                id = held.id_at(order);
            }
            let ends_later = |id: &String| held.is_open(id);
            row == from || (row < from + TAILS[1] && id.as_ref().is_some_and(ends_later))
        })?;
        let id = id.or_else(|| held.id_at(order));
        let entry = id.and_then(|id| held.entry(&id).cloned());
        let mut entry = entry.context("no such entry in the conversation")?;
        // The turn lies before it, and only the list may know of it.
        if let Some(listed) = self.held.entry(&entry.id) {
            entry.turn.clone_from(&listed.turn);
            entry.gone = listed.gone;
        }
        Ok(Page {
            entries: vec![entry],
            ..Page::default()
        })
    }

    /// Reads into `held` from where it begins, as long as `on` says so of
    /// what is held and where the next line begins.
    fn stretch(
        &self,
        file: &File,
        mut held: Held,
        mut on: impl FnMut(&Held, u64) -> bool,
    ) -> Result<Held> {
        let Some(mut writer) = Writer::of(file)? else {
            return Ok(held);
        };
        rows::read(file, held.from, |row| {
            if !on(&held, row.start) {
                return false;
            }
            held.at_row(row.start, row.end);
            writer.take(&mut held, row.bytes);
            true
        })
        .with_context(|| format!("could not read {}", self.path.display()))?;
        Ok(held)
    }
}

/// Where the line `id` ends, when it lies before `until`.
fn end_of_line(file: &File, id: &str, until: u64) -> Result<Option<u64>> {
    let mut end = None;
    rows::read(file, 0, |row| {
        if row.start < until && super::claude::is_line(row.bytes, id) {
            end = Some(row.end);
        }
        row.start < until && end.is_none()
    })?;
    Ok(end)
}

/// The last `limit` of the entries that `fit` and still count, in their
/// order, and whether those are all of them.
fn last_of(held: &Held, limit: usize, fit: impl Fn(&Entry) -> bool) -> (Vec<Entry>, bool) {
    let kept = held.kept().iter().rev().map(|kept| &kept.entry);
    let mut fitting = kept.filter(|entry| !entry.gone && fit(entry)).peekable();
    let mut entries = Vec::new();
    let mut text = 0;
    while let Some(entry) = fitting.next_if(|entry| {
        text += entry.size();
        entries.is_empty() || (entries.len() < limit && text <= TEXT)
    }) {
        entries.push(entry.clone());
    }
    entries.reverse();
    (entries, fitting.peek().is_none())
}
