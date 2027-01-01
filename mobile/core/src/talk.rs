//! What an agent and its user said, from `/api/conversation` on `imkr
//! remote`: read from the agent's transcript, not off its screen.
//! [`TalkWatch`] keeps the entries, applies each change and hands the app
//! the rows to draw, the tools an agent used between two words folded into
//! one. The app keeps it open only while the conversation is on screen; the
//! same for Android and the Apple app.
//!
//! The texts are an agent's, a program's, another machine's: nothing in them
//! turns the order of a line around or hides in it, and a command is shown
//! with everything in it written out, as it is allowed by how it reads.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufReader, Read};
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;

use crate::client::{ClientError, ImkrClient, Paired};
use crate::live::next_frame;
use crate::markdown::{TextBlock, blocks};
use crate::sessions::AgentState;
use crate::watch::{Watching, encode, lock, lost_stream, not_understood, open_stream, stop_stream};

/// The machine sends a comment at least every 15 s, as for a watched pane:
/// longer without a word, the connection is gone.
const SILENCE: Duration = Duration::from_secs(40);
/// The longest line of the stream: 60 entries of 16 KiB, each character
/// of them six bytes in JSON at worst.
const MAX_LINE: u64 = 8 * 1024 * 1024;
/// How many entries are asked for at once: the machine gives a device no more.
const PAGE: usize = 60;
/// How many entries are kept at most.
const KEPT: usize = 1000;
/// How much of the words of an entry a row has, in bytes; the rest comes
/// with [`ImkrClient::talk_entry`]. The machine cuts there too, unless it
/// is too old for it.
const WORDS: usize = 16 * 1024;

/// A conversation as the app draws it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Talk {
    /// Counts up: of two, the one with the higher number is newer.
    pub number: u64,
    /// The agent's name; none when none runs there.
    pub agent: Option<String>,
    pub state: Option<AgentState>,
    /// The agent names no transcript: the one row has the last words on its
    /// screen, and only the terminal shows everything.
    pub off_screen: bool,
    /// What the agent waits for the user to say.
    pub asks: Option<TalkAsk>,
    /// From top to bottom.
    pub rows: Vec<TalkRow>,
    /// There is more before the first row: [`TalkWatch::older`].
    pub older: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TalkRow {
    /// The same as long as the row is there.
    pub id: String,
    /// To ask for it whole with.
    pub order: u64,
    /// Seconds since 1970; 0 when not known.
    pub at: u64,
    /// Words are missing at its end.
    pub cut: bool,
    pub what: TalkWhat,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TalkWhat {
    /// Something the agent was told.
    Prompt {
        by: TalkBy,
        /// The agent that wrote it, as `imkr msg` takes it.
        address: Option<String>,
        text: String,
        images: u32,
        /// It came while the agent worked.
        queued: bool,
    },
    /// The agent's words; `last`: those that close its turn.
    Said {
        blocks: Vec<TextBlock>,
        last: bool,
    },
    /// What the agent thought, where it tells.
    Thought {
        text: String,
    },
    /// The tools it used one after the other.
    Steps {
        steps: Vec<TalkStep>,
        /// How many files they changed, and by how many lines.
        files: u32,
        added: u32,
        removed: u32,
        failed: u32,
    },
    Note {
        kind: TalkNote,
        text: String,
    },
}

/// Who told the agent something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TalkBy {
    User,
    /// Another agent.
    Agent,
    /// A background job of its own that ended.
    Job,
    Imkr,
    /// The program it runs in, or what this app does not know.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TalkNote {
    /// The agent summed up what was said and goes on from that.
    Compacted,
    Interrupted,
    Error,
    /// What a command of the agent's own program printed.
    Command,
}

/// A tool the agent used.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TalkStep {
    pub id: String,
    /// To ask for it whole with.
    pub order: u64,
    pub tool: String,
    /// What it does, in a line.
    pub title: String,
    pub state: StepState,
    /// How long it took.
    pub seconds: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StepState {
    Running,
    Done,
    Failed,
    /// The user, a rule or a hook did not allow it.
    Refused,
    /// The user interrupted it.
    Stopped,
}

/// A row or a step with all that is known of it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TalkWhole {
    Row {
        row: TalkRow,
    },
    Step {
        step: TalkStep,
        /// What the tool was given: a command as it is, else JSON.
        input: String,
        result: String,
        files: Vec<TalkFile>,
        /// Even this is not everything: it was too long.
        cut: bool,
    },
}

/// A file a step changed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TalkFile {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    pub lines: Vec<TalkLine>,
}

/// A line of a change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TalkLine {
    pub kind: LineKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LineKind {
    Added,
    Removed,
    Same,
    /// Where in the file the next lines are.
    Place,
}

/// What an agent waits for the user to say.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TalkAsk {
    /// Another question has another one.
    pub id: String,
    pub kind: AskKind,
    /// The tool it wants to use; empty when it only asks.
    pub tool: String,
    pub title: String,
    /// The command, or what else the tool would be given.
    pub input: String,
    /// The plan it wants approved.
    pub plan: Vec<TextBlock>,
    pub questions: Vec<TalkQuestion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum AskKind {
    Permission,
    Question,
    Plan,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TalkQuestion {
    pub text: String,
    /// More than one option can be chosen.
    pub many: bool,
    pub options: Vec<TalkOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TalkOption {
    pub label: String,
    pub text: String,
}

/// What came for a watched conversation.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TalkUpdate {
    /// The conversation as it is now.
    Talk { talk: Talk },
    /// It cannot be read now: the machine's words. It follows when it can
    /// again.
    Problem { detail: String },
}

/// The conversation of one agent of a paired machine, watched live.
#[derive(uniffi::Object)]
pub struct TalkWatch {
    paired: Paired,
    client: ImkrClient,
    /// Which pane, for a query.
    place: String,
    state: Mutex<Watching>,
    /// The open stream: only [`TalkWatch::next`] takes it.
    open: Mutex<Option<BufReader<Box<dyn Read + Send>>>>,
    /// Never held while waiting for the network.
    kept: Mutex<Kept>,
}

/// What is known of the conversation.
#[derive(Default)]
struct Kept {
    shown: wire::Shown,
    /// By id; `sorted` has them in their order.
    entries: HashMap<String, wire::Entry>,
    cursor: Option<String>,
    older: bool,
    number: u64,
}

impl std::fmt::Debug for TalkWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkWatch")
            .field("host", &self.paired.host)
            .field("place", &self.place)
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl TalkWatch {
    /// Watches the conversation in pane `pane` of `session` on the machine
    /// of `paired` (on the machine `host` behind it, if given). Connects at
    /// the first [`TalkWatch::next`].
    #[uniffi::constructor]
    pub fn new(paired: Paired, host: Option<String>, session: &str, pane: u64) -> Self {
        Self {
            client: ImkrClient::new(paired.clone()),
            paired,
            place: place(host.as_deref(), session, pane),
            state: Mutex::new(Watching::default()),
            open: Mutex::new(None),
            kept: Mutex::new(Kept::default()),
        }
    }

    /// Waits for the conversation to change, connecting first if it has to;
    /// then it goes on where the last connection ended. `None` after
    /// [`TalkWatch::stop`]. An error ends the connection; the next call
    /// connects again. A machine too old to tell it answers `Server` with
    /// status 404: show the terminal instead.
    pub fn next(&self) -> Result<Option<TalkUpdate>, ClientError> {
        let mut open = lock(&self.open);
        if lock(&self.state).stopped {
            return Ok(None);
        }
        if open.is_none() {
            let Some(reader) = open_stream(
                &self.paired,
                &self.target(),
                SILENCE,
                "the machine's imkr is too old to tell a conversation",
                &self.state,
            )?
            else {
                return Ok(None);
            };
            *open = Some(reader);
        }
        let Some(reader) = open.as_mut() else {
            return Ok(None);
        };
        let update = self.read(reader);
        if update.is_err() {
            *open = None;
            if lost_stream(&self.state) {
                return Ok(None);
            }
        }
        update.map(Some)
    }

    /// Gets what was said before the first row, and gives the whole with it.
    /// From another thread than the one waiting in [`TalkWatch::next`].
    pub fn older(&self) -> Result<Talk, ClientError> {
        let (id, first) = {
            let kept = lock(&self.kept);
            let first = kept.entries.values().map(|entry| entry.order).min();
            match first.filter(|_| kept.older) {
                Some(first) => (kept.shown.id.clone(), first),
                None => return Ok(kept.talk()),
            }
        };
        let path = format!(
            "api/conversation?{}&brief=1&limit={PAGE}&before={first}",
            self.place
        );
        let page = shown_from(&self.client.get(&path)?)?;
        let mut kept = lock(&self.kept);
        // Another conversation began in the meantime: nothing of this one.
        if kept.shown.id == id && page.id == id {
            kept.take_older(page, first);
        }
        Ok(kept.talk())
    }

    /// Ends watching; a waiting or later [`TalkWatch::next`] gives `None`.
    pub fn stop(&self) {
        stop_stream(&self.state);
    }
}

impl TalkWatch {
    fn target(&self) -> String {
        let mut target = format!("/api/conversation/live?{}&brief=1&limit={PAGE}", self.place);
        if let Some(cursor) = &lock(&self.kept).cursor {
            let _ = write!(target, "&since={}", encode(cursor));
        }
        target
    }

    fn read(
        &self,
        reader: &mut BufReader<Box<dyn Read + Send>>,
    ) -> Result<TalkUpdate, ClientError> {
        #[derive(Deserialize)]
        struct Said {
            error: String,
        }
        loop {
            let frame = next_frame(reader, MAX_LINE).map_err(|reason| ClientError::Server {
                status: 200,
                detail: format!("watching ended: {reason}"),
            })?;
            match frame.event.as_str() {
                "conversation" => {
                    let mut kept = lock(&self.kept);
                    kept.take(shown_from(&frame.data)?);
                    return Ok(TalkUpdate::Talk { talk: kept.talk() });
                }
                "problem" => {
                    let said: Said =
                        serde_json::from_str(&frame.data).map_err(|_| not_understood(200))?;
                    return Ok(TalkUpdate::Problem {
                        detail: prose(&said.error),
                    });
                }
                // What a newer imkr sends besides: not for this app.
                _ => {}
            }
        }
    }
}

/// The row or step at `order` with all its texts.
pub(crate) fn whole(
    client: &ImkrClient,
    host: Option<&str>,
    session: &str,
    pane: u64,
    order: u64,
) -> Result<TalkWhole, ClientError> {
    let path = format!(
        "api/conversation?{}&brief=1&entry={order}",
        place(host, session, pane)
    );
    let page = shown_from(&client.get(&path)?)?;
    let entry = page.entries.into_iter().next();
    let entry = entry.ok_or_else(|| not_understood(200))?;
    if let wire::What::Call(call) = &entry.what {
        return Ok(TalkWhole::Step {
            step: step(&entry, call),
            input: open_text(&call.input),
            result: prose(&call.result),
            files: call.files.iter().map(file).collect(),
            cut: entry.cut > 0,
        });
    }
    let row = row(&entry, usize::MAX).ok_or_else(|| not_understood(200))?;
    Ok(TalkWhole::Row { row })
}

fn place(host: Option<&str>, session: &str, pane: u64) -> String {
    let mut place = format!("session={}&pane={pane}", encode(session));
    if let Some(host) = host {
        let _ = write!(place, "&host={}", encode(host));
    }
    place
}

/// What the machine told. An error says nothing of what was in it.
fn shown_from(json: &str) -> Result<wire::Shown, ClientError> {
    serde_json::from_str(json).map_err(|_| not_understood(200))
}

impl Kept {
    /// Applies what the stream told.
    fn take(&mut self, mut page: wire::Shown) {
        let entries = std::mem::take(&mut page.entries);
        if page.fresh || page.id != self.shown.id || page.source != self.shown.source {
            self.entries.clear();
            self.older = page.older;
        }
        self.cursor = page.cursor.take();
        self.shown = page;
        for entry in entries {
            if entry.gone {
                self.entries.remove(&entry.id);
            } else {
                self.entries.insert(entry.id.clone(), entry);
            }
        }
        let over = self.entries.len().saturating_sub(KEPT);
        if over > 0 {
            let oldest: Vec<String> = self.sorted()[..over]
                .iter()
                .map(|entry| entry.id.clone())
                .collect();
            for id in &oldest {
                self.entries.remove(id);
            }
        }
        // No room for what came before.
        self.older &= self.entries.len() < KEPT;
        self.number += 1;
    }

    /// Adds the entries `page` has from before `first`.
    fn take_older(&mut self, page: wire::Shown, first: u64) {
        let room = KEPT.saturating_sub(self.entries.len());
        let mut came: Vec<wire::Entry> = page
            .entries
            .into_iter()
            .filter(|e| !e.gone && e.order < first && !self.entries.contains_key(&e.id))
            .collect();
        came.sort_by_key(|entry| std::cmp::Reverse(entry.order));
        came.truncate(room);
        // Nothing new is the end, or it would be asked for without end.
        self.older = page.older && !came.is_empty() && came.len() < room;
        self.entries
            .extend(came.into_iter().map(|entry| (entry.id.clone(), entry)));
        self.number += 1;
    }

    fn sorted(&self) -> Vec<&wire::Entry> {
        let mut entries: Vec<&wire::Entry> = self.entries.values().collect();
        entries.sort_by_key(|entry| entry.order);
        entries
    }

    fn talk(&self) -> Talk {
        let off_screen = self.shown.source != "transcript";
        let rows = if off_screen {
            self.shown
                .answer
                .as_ref()
                .and_then(on_screen)
                .into_iter()
                .collect()
        } else {
            rows(&self.sorted())
        };
        Talk {
            number: self.number,
            agent: self.shown.agent.as_deref().map(open_line),
            state: self.shown.state.as_deref().and_then(state),
            off_screen,
            asks: self.shown.asks.as_ref().map(ask),
            rows,
            older: self.older && !off_screen,
        }
    }
}

/// `/api/state` says `working` for a job in the background and tells it
/// apart elsewhere; here it has its own name.
fn state(name: &str) -> Option<AgentState> {
    if name == "background" {
        return Some(AgentState::Background);
    }
    AgentState::from_name(name)
}

/// The last words on the screen of an agent without a transcript.
fn on_screen(answer: &wire::Answer) -> Option<TalkRow> {
    let text = prose(&answer.text);
    (!text.trim().is_empty()).then(|| TalkRow {
        id: "screen".into(),
        order: 0,
        at: 0,
        cut: false,
        // As it stood there, no Markdown.
        what: TalkWhat::Said {
            blocks: vec![TextBlock::Code { text }],
            last: answer.done,
        },
    })
}

/// The rows of `entries`, calls that follow each other as one.
fn rows(entries: &[&wire::Entry]) -> Vec<TalkRow> {
    let mut rows: Vec<TalkRow> = Vec::new();
    for entry in entries {
        if let wire::What::Call(call) = &entry.what {
            add_step(&mut rows, entry, call);
        } else if let Some(row) = row(entry, WORDS) {
            rows.push(row);
        }
    }
    rows
}

fn add_step(rows: &mut Vec<TalkRow>, entry: &wire::Entry, call: &wire::Call) {
    if !matches!(
        rows.last(),
        Some(TalkRow {
            what: TalkWhat::Steps { .. },
            ..
        })
    ) {
        rows.push(TalkRow {
            id: format!("steps-{}", entry.id),
            order: entry.order,
            at: entry.at / 1000,
            cut: false,
            what: TalkWhat::Steps {
                steps: Vec::new(),
                files: 0,
                added: 0,
                removed: 0,
                failed: 0,
            },
        });
    }
    if let Some(TalkWhat::Steps {
        steps,
        files,
        added,
        removed,
        failed,
    }) = rows.last_mut().map(|row| &mut row.what)
    {
        let step = step(entry, call);
        *failed += u32::from(step.state == StepState::Failed);
        *files = files.saturating_add(count(call.files.len()));
        for file in &call.files {
            *added = added.saturating_add(count(file.added));
            *removed = removed.saturating_add(count(file.removed));
        }
        steps.push(step);
    }
}

/// What is no call as a row, its words cut to `most` bytes; `None` for what
/// has nothing to show, or is from an imkr newer than this app.
fn row(entry: &wire::Entry, most: usize) -> Option<TalkRow> {
    let mut cut = entry.cut > 0;
    let mut words = |text: &str| {
        let end = text.floor_char_boundary(most);
        cut |= end < text.len();
        prose(&text[..end])
    };
    let what = match &entry.what {
        wire::What::Prompt {
            by,
            address,
            text,
            images,
            queued,
        } => TalkWhat::Prompt {
            by: match by.as_str() {
                "user" => TalkBy::User,
                "agent" => TalkBy::Agent,
                "job" => TalkBy::Job,
                "imkr" => TalkBy::Imkr,
                _ => TalkBy::Other,
            },
            address: address.as_deref().map(open_line),
            text: words(text),
            images: count(*images),
            queued: *queued,
        },
        wire::What::Said { text, last } => TalkWhat::Said {
            blocks: blocks(&words(text)),
            last: *last,
        },
        // Most thoughts do not tell what; some hold what it said in between.
        wire::What::Thought { text } if text.trim().is_empty() => return None,
        wire::What::Thought { text } => TalkWhat::Thought { text: words(text) },
        wire::What::Note { note, text } => TalkWhat::Note {
            kind: match note.as_str() {
                "compacted" => TalkNote::Compacted,
                "interrupted" => TalkNote::Interrupted,
                "error" => TalkNote::Error,
                "command" => TalkNote::Command,
                _ => return None,
            },
            text: words(text),
        },
        wire::What::Call(_) | wire::What::Unknown => return None,
    };
    Some(TalkRow {
        id: entry.id.clone(),
        order: entry.order,
        at: entry.at / 1000,
        cut,
        what,
    })
}

fn step(entry: &wire::Entry, call: &wire::Call) -> TalkStep {
    TalkStep {
        id: entry.id.clone(),
        order: entry.order,
        tool: open_line(&call.tool),
        title: open_line(&call.title),
        state: match call.state.as_str() {
            "running" => StepState::Running,
            "failed" => StepState::Failed,
            "refused" => StepState::Refused,
            "stopped" => StepState::Stopped,
            _ => StepState::Done,
        },
        seconds: call
            .ended
            .and_then(|ended| ended.checked_sub(entry.at))
            .filter(|_| entry.at > 0)
            .map(|millis| millis / 1000),
    }
}

fn file(file: &wire::File) -> TalkFile {
    let line = |line: &str| {
        let (kind, text) = match line.as_bytes().first() {
            Some(b'+') => (LineKind::Added, &line[1..]),
            Some(b'-') => (LineKind::Removed, &line[1..]),
            Some(b'@') => (LineKind::Place, line),
            Some(b' ') => (LineKind::Same, &line[1..]),
            _ => (LineKind::Same, line),
        };
        TalkLine {
            kind,
            text: open_line(text),
        }
    };
    TalkFile {
        path: open_line(&file.path),
        added: count(file.added),
        removed: count(file.removed),
        lines: file.patch.lines().map(line).collect(),
    }
}

fn ask(asks: &wire::Asks) -> TalkAsk {
    let kind = match asks.kind.as_str() {
        "permission" => AskKind::Permission,
        "plan" => AskKind::Plan,
        _ => AskKind::Question,
    };
    let mut hasher = DefaultHasher::new();
    asks.hash(&mut hasher);
    TalkAsk {
        id: format!("{:016x}", hasher.finish()),
        kind,
        tool: open_line(&asks.tool),
        title: open_line(&asks.title),
        input: if kind == AskKind::Plan {
            String::new()
        } else {
            open_text(&asks.input)
        },
        plan: if kind == AskKind::Plan {
            blocks(&prose(&asks.input))
        } else {
            Vec::new()
        },
        questions: asks
            .questions
            .iter()
            .map(|question| TalkQuestion {
                text: open_text(&question.text),
                many: question.many,
                options: question
                    .options
                    .iter()
                    .map(|option| TalkOption {
                        label: open_line(&option.label),
                        text: open_text(&option.text),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Whether `c` hides or turns the order of a line around (imkr's
/// `plain::is_unseen`). Not the joiner that emoji are made with.
fn is_unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{e0000}'..='\u{e007f}')
}

/// Words to read: line breaks and tabs stay, what steers or hides goes.
fn prose(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || is_unseen(*c)))
        .collect()
}

/// A command or a question in full view: what a screen would not show is
/// written out. Line breaks stay.
fn open_text(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if !matches!(c, '\n' | '\t') && (c.is_control() || is_unseen(c)) {
            shown.extend(c.escape_default());
        } else {
            shown.push(c);
        }
    }
    shown
}

/// `open_text` in a single line.
fn open_line(text: &str) -> String {
    open_text(text).replace(['\n', '\t'], " ")
}

/// The conversation as imkr sends it (`src/conversation/model.rs` and
/// `page.rs` there). What a newer one adds is skipped.
mod wire {
    use serde::Deserialize;

    #[derive(Debug, Default, Deserialize)]
    #[serde(default)]
    pub struct Shown {
        pub agent: Option<String>,
        pub state: Option<String>,
        pub source: String,
        pub asks: Option<Asks>,
        pub id: String,
        pub fresh: bool,
        pub cursor: Option<String>,
        pub older: bool,
        pub answer: Option<Answer>,
        pub entries: Vec<Entry>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Answer {
        pub text: String,
        pub done: bool,
    }

    #[derive(Debug, Deserialize)]
    pub struct Entry {
        pub id: String,
        pub order: u64,
        #[serde(default)]
        pub at: u64,
        #[serde(default)]
        pub gone: bool,
        #[serde(default)]
        pub cut: usize,
        #[serde(flatten)]
        pub what: What,
    }

    #[derive(Debug, Deserialize)]
    #[serde(tag = "kind", rename_all = "kebab-case")]
    pub enum What {
        Prompt {
            by: String,
            address: Option<String>,
            text: String,
            #[serde(default)]
            images: usize,
            #[serde(default)]
            queued: bool,
        },
        Said {
            text: String,
            #[serde(default)]
            last: bool,
        },
        Thought {
            #[serde(default)]
            text: String,
        },
        Call(Box<Call>),
        Note {
            note: String,
            #[serde(default)]
            text: String,
        },
        #[serde(other)]
        Unknown,
    }

    #[derive(Debug, Deserialize)]
    pub struct Call {
        pub tool: String,
        #[serde(default)]
        pub title: String,
        #[serde(default)]
        pub input: String,
        pub state: String,
        pub ended: Option<u64>,
        #[serde(default)]
        pub result: String,
        #[serde(default)]
        pub files: Vec<File>,
    }

    #[derive(Debug, Deserialize)]
    pub struct File {
        pub path: String,
        #[serde(default)]
        pub added: usize,
        #[serde(default)]
        pub removed: usize,
        #[serde(default)]
        pub patch: String,
    }

    #[derive(Debug, Default, Hash, Deserialize)]
    #[serde(default)]
    pub struct Asks {
        pub kind: String,
        pub tool: String,
        pub title: String,
        pub input: String,
        pub questions: Vec<Question>,
    }

    #[derive(Debug, Default, Hash, Deserialize)]
    #[serde(default)]
    pub struct Question {
        pub text: String,
        pub many: bool,
        pub options: Vec<Choice>,
    }

    #[derive(Debug, Default, Hash, Deserialize)]
    #[serde(default)]
    pub struct Choice {
        pub label: String,
        pub text: String,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::io::{BufRead, Write};
    use std::net::{TcpListener, TcpStream};

    fn prompt(order: u64, text: &str) -> Value {
        json!({"kind": "prompt", "id": format!("e{order}"), "order": order, "rev": 1,
               "at": 5000, "by": "user", "text": text})
    }

    fn call(order: u64, state: &str, files: &Value) -> Value {
        json!({"kind": "call", "id": format!("e{order}"), "order": order, "rev": 1, "at": 5000,
               "tool": "Bash", "title": "Build", "input": "make", "state": state,
               "ended": 8500, "files": files})
    }

    fn page(entries: &[Value], more: &Value) -> wire::Shown {
        let mut page = json!({"source": "transcript", "id": "a", "cursor": "c", "older": false,
                              "state": "working", "agent": "claude", "entries": entries});
        for (key, value) in more.as_object().unwrap() {
            page[key] = value.clone();
        }
        serde_json::from_value(page).unwrap()
    }

    fn ids(talk: &Talk) -> Vec<&str> {
        talk.rows.iter().map(|row| row.id.as_str()).collect()
    }

    #[test]
    fn changes_are_merged_by_id_and_sorted_by_order() {
        let mut kept = Kept::default();
        kept.take(page(
            &[prompt(3, "three"), prompt(1, "one")],
            &json!({"fresh": true}),
        ));
        kept.take(page(&[prompt(2, "two"), prompt(3, "changed")], &json!({})));
        let talk = kept.talk();
        assert_eq!(ids(&talk), ["e1", "e2", "e3"]);
        assert!(
            matches!(&talk.rows[2].what, TalkWhat::Prompt { text, .. } if text == "changed"),
            "{talk:?}"
        );
        assert_eq!(talk.rows[0].at, 5, "seconds");
        // Gone back over: not there any more.
        let mut gone = prompt(3, "");
        gone["gone"] = json!(true);
        kept.take(page(&[gone], &json!({})));
        assert_eq!(ids(&kept.talk()), ["e1", "e2"]);
        // Another conversation in the pane: nothing of the one before.
        kept.take(page(&[prompt(9, "new")], &json!({"id": "b"})));
        assert_eq!(ids(&kept.talk()), ["e9"]);
    }

    #[test]
    fn calls_that_follow_each_other_are_one_row() {
        let files = json!([{"path": "a.rs", "added": 84, "removed": 12, "patch": ""}]);
        let entries = [
            prompt(1, "go"),
            call(2, "done", &files),
            call(3, "failed", &json!([])),
            // Tells nothing, so it does not part them.
            json!({"kind": "thought", "id": "t", "order": 4, "text": " "}),
            call(5, "refused", &files),
            json!({"kind": "said", "id": "s", "order": 6, "text": "**Done**", "last": true}),
            call(7, "running", &json!([])),
        ];
        let mut kept = Kept::default();
        kept.take(page(&entries, &json!({"fresh": true})));
        let talk = kept.talk();
        assert_eq!(ids(&talk), ["e1", "steps-e2", "s", "steps-e7"]);
        let TalkWhat::Steps {
            steps,
            files,
            added,
            removed,
            failed,
        } = &talk.rows[1].what
        else {
            panic!("{talk:?}");
        };
        assert_eq!(
            (steps.len(), *files, *added, *removed, *failed),
            (3, 2, 168, 24, 1)
        );
        assert_eq!(steps[0].seconds, Some(3));
        assert_eq!(steps[2].state, StepState::Refused);
    }

    /// What a newer imkr tells is left out, not an error.
    #[test]
    fn what_this_app_does_not_know_is_skipped() {
        let entries = [
            json!({"kind": "hologram", "id": "h", "order": 1, "beam": [1]}),
            json!({"kind": "note", "id": "n", "order": 2, "note": "unheard-of"}),
            json!({"kind": "prompt", "id": "p", "order": 3, "by": "ghost", "text": "boo"}),
        ];
        let mut kept = Kept::default();
        kept.take(page(&entries, &json!({"fresh": true, "state": "dreaming"})));
        let talk = kept.talk();
        assert_eq!(ids(&talk), ["p"]);
        assert_eq!(talk.state, None);
        assert!(matches!(
            talk.rows[0].what,
            TalkWhat::Prompt {
                by: TalkBy::Other,
                ..
            }
        ));
    }

    #[test]
    fn a_job_in_the_background_is_a_state_of_its_own() {
        let mut kept = Kept::default();
        kept.take(page(&[], &json!({"state": "background"})));
        assert_eq!(kept.talk().state, Some(AgentState::Background));
    }

    /// A command is allowed by how it reads.
    #[test]
    fn nothing_hides_in_a_question_or_turns_it_around() {
        let asks = json!({"kind": "permission", "tool": "Bash", "title": "a\nb",
                          "input": "rm x\u{202e}y\u{1b}[2J\nls"});
        let mut kept = Kept::default();
        kept.take(page(
            &[prompt(1, "a\u{202e}b\u{1b}[0m\nc")],
            &json!({"asks": asks}),
        ));
        let talk = kept.talk();
        let asked = talk.asks.unwrap();
        assert_eq!(asked.input, "rm x\\u{202e}y\\u{1b}[2J\nls");
        assert_eq!(asked.title, "a b");
        let TalkWhat::Prompt { text, .. } = &talk.rows[0].what else {
            panic!("{:?}", talk.rows);
        };
        assert_eq!(text, "ab[0m\nc");
    }

    #[test]
    fn another_question_has_another_id() {
        let id = |input: &str| {
            let asks = json!({"kind": "permission", "tool": "Bash", "input": input});
            let mut kept = Kept::default();
            kept.take(page(&[], &json!({"asks": asks})));
            kept.talk().asks.unwrap().id
        };
        assert_eq!(id("ls"), id("ls"));
        assert_ne!(id("ls"), id("ls -a"));
    }

    #[test]
    fn without_a_transcript_the_screen_is_the_one_row() {
        let more = json!({"source": "screen", "older": true,
                          "answer": {"text": "$ make\nok", "done": true}});
        let mut kept = Kept::default();
        kept.take(page(&[], &more));
        let talk = kept.talk();
        assert!(talk.off_screen && !talk.older);
        assert_eq!(ids(&talk), ["screen"]);
    }

    #[test]
    fn older_entries_come_before_and_have_an_end() {
        let mut kept = Kept::default();
        kept.take(page(
            &[prompt(50, "x")],
            &json!({"fresh": true, "older": true}),
        ));
        assert!(kept.talk().older);
        kept.take_older(page(&[prompt(40, "w")], &json!({"older": true})), 50);
        assert_eq!(ids(&kept.talk()), ["e40", "e50"]);
        assert!(kept.talk().older);
        // A machine that says there is more and gives the same again.
        kept.take_older(page(&[prompt(40, "w")], &json!({"older": true})), 40);
        assert!(!kept.talk().older);
    }

    #[test]
    fn what_is_kept_has_an_end() {
        let many: Vec<Value> = (1..=1100).map(|n| prompt(n, "x")).collect();
        let mut kept = Kept::default();
        kept.take(page(&many, &json!({"fresh": true, "older": true})));
        let talk = kept.talk();
        assert_eq!(talk.rows.len(), KEPT);
        assert_eq!(talk.rows[0].id, "e101", "the newest stay");
        assert!(!talk.older, "no room for more");
    }

    #[test]
    fn a_change_is_told_line_by_line() {
        let changed = file(&wire::File {
            path: "a.rs".into(),
            added: 1,
            removed: 1,
            patch: "@@ -1 +1 @@\n-old\n+new\n same\n".into(),
        });
        let lines: Vec<(LineKind, &str)> = changed
            .lines
            .iter()
            .map(|line| (line.kind, line.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (LineKind::Place, "@@ -1 +1 @@"),
                (LineKind::Removed, "old"),
                (LineKind::Added, "new"),
                (LineKind::Same, "same"),
            ]
        );
    }

    fn paired(port: u16) -> Paired {
        Paired {
            token: "0123456789abcdef".repeat(4),
            name: "phone".into(),
            machine: "proofbox".into(),
            host: "127.0.0.1".into(),
            port,
            fingerprint: None,
        }
    }

    /// The request line, its head read to the end.
    fn asked(stream: &TcpStream) -> String {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            reader.read_line(&mut line).unwrap();
        }
        first
    }

    /// Answers one connection after the other, and gives what was asked.
    fn machine(answers: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            answers
                .into_iter()
                .map(|answer| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let first = asked(&stream);
                    stream.write_all(answer.as_bytes()).unwrap();
                    first
                })
                .collect()
        });
        (port, served)
    }

    fn stream_of(page: &Value) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
             event: conversation\ndata: {page}\n\n"
        )
    }

    #[test]
    fn a_lost_connection_goes_on_where_it_ended() {
        let first = json!({"source": "transcript", "id": "a", "cursor": "a:1/2", "fresh": true,
                           "older": false, "entries": [prompt(1, "one")]});
        let second = json!({"source": "transcript", "id": "a", "cursor": "a:2", "fresh": false,
                            "older": false, "entries": [prompt(2, "two")]});
        let (port, served) = machine(vec![stream_of(&first), stream_of(&second)]);
        let watch = TalkWatch::new(paired(port), Some("lap top".into()), "w", 3);
        assert!(matches!(watch.next(), Ok(Some(TalkUpdate::Talk { .. }))));
        assert!(watch.next().is_err(), "the machine hung up");
        let Ok(Some(TalkUpdate::Talk { talk })) = watch.next() else {
            panic!("connects again");
        };
        assert_eq!(ids(&talk), ["e1", "e2"]);
        watch.stop();
        assert_eq!(watch.next(), Ok(None));
        let asked = served.join().unwrap();
        let place = "/api/conversation/live?session=w&pane=3&host=lap%20top&brief=1&limit=60";
        assert_eq!(asked[0], format!("GET {place} HTTP/1.1\r\n"));
        assert_eq!(
            asked[1],
            format!("GET {place}&since=a%3A1%2F2 HTTP/1.1\r\n")
        );
    }

    #[test]
    fn a_machine_too_old_is_told_apart() {
        let none = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
        let (port, served) = machine(vec![none.to_owned()]);
        let watch = TalkWatch::new(paired(port), None, "w", 3);
        let said = watch.next();
        assert!(
            matches!(said, Err(ClientError::Server { status: 404, .. })),
            "{said:?}"
        );
        served.join().unwrap();
    }

    #[test]
    fn a_step_is_asked_for_whole() {
        let files = json!([{"path": "a.rs", "added": 1, "removed": 0, "patch": "+new\n"}]);
        let page = json!({"source": "transcript", "id": "a", "older": false,
                          "entries": [call(7, "done", &files)]})
        .to_string();
        let answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{page}",
            page.len()
        );
        let (port, served) = machine(vec![answer]);
        let client = ImkrClient::new(paired(port));
        let whole = client.talk_entry(None, "w", 3, 7).unwrap();
        assert!(
            matches!(&whole, TalkWhole::Step { input, files, cut: false, .. }
                     if input == "make" && files[0].lines.len() == 1),
            "{whole:?}"
        );
        let asked = served.join().unwrap();
        assert!(asked[0].contains("brief=1&entry=7 "), "{asked:?}");
    }
}
