//! The entries of a conversation as far as they are held, and how the lines
//! of a transcript change them.

use std::collections::VecDeque;

use super::model::{Answer, Call, CallState, Entry, FileChange, NoteKind, Turn, TurnState, What};

/// How long the texts of an entry may be, in bytes, before they are cut.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// What was asked and said.
    pub words: usize,
    /// What a call was given, what came of it, and the change of a file.
    pub input: usize,
    pub result: usize,
    pub patch: usize,
    /// How many files of a call are told.
    pub files: usize,
    /// All texts of an entry together.
    pub entry: usize,
    /// How many entries are held, and how much text in all of them.
    pub entries: usize,
    pub text: usize,
}

impl Limits {
    /// For the list: the words as good as always whole, enough of a call to
    /// show it.
    pub const LIST: Self = Self {
        words: 256 * 1024,
        input: 4 * 1024,
        result: 2 * 1024,
        patch: 16 * 1024,
        files: 100,
        entry: 256 * 1024,
        entries: 1000,
        text: 4 * 1024 * 1024,
    };

    /// To find an answer in: the words as they are, the calls as listed.
    pub const WORDS: Self = Self {
        words: 1024 * 1024,
        entry: 1024 * 1024,
        entries: usize::MAX,
        text: 64 * 1024 * 1024,
        ..Self::LIST
    };

    /// For a single entry asked for by its id.
    pub const WHOLE: Self = Self {
        words: 1024 * 1024,
        input: 1024 * 1024,
        result: 1024 * 1024,
        patch: 1024 * 1024,
        files: 5000,
        entry: 4 * 1024 * 1024,
        entries: usize::MAX,
        text: usize::MAX,
    };
}

/// An entry with where in the file it began, to read it again.
#[derive(Clone, Debug)]
pub struct Kept {
    pub entry: Entry,
    pub row: u64,
}

/// A line of the transcript, by its id and the id of the one it follows.
#[derive(Debug)]
struct Line {
    id: String,
    parent: String,
    start: u64,
}

/// How many lines are remembered to rewind to.
const LINES: usize = 10_000;

/// The entries held, in their order, and the latest turn.
#[derive(Debug)]
pub struct Held {
    pub limits: Limits,
    kept: VecDeque<Kept>,
    /// How much text `kept` has.
    text: usize,
    /// The lines a later prompt may go back to.
    lines: VecDeque<Line>,
    /// Lines from before those were read, but are not remembered any more.
    forgot: bool,
    /// The line a prompt went back to, when it lies before what is held.
    back_to: Option<String>,
    turn: Option<Turn>,
    /// Everything that changed up to here may be missing: before it nothing
    /// was read, or what was there is not held any more.
    pub lost: u64,
    /// Where reading began.
    pub from: u64,
    /// Entries from here on are not kept, only what they say of the ones
    /// before.
    until: u64,
    /// The line being taken in.
    row: (u64, u64),
    /// How many entries that line has made so far.
    made: u64,
}

impl Held {
    pub fn new(limits: Limits, from: u64) -> Self {
        Self {
            limits,
            kept: VecDeque::new(),
            text: 0,
            lines: VecDeque::new(),
            forgot: false,
            back_to: None,
            turn: None,
            lost: from,
            from,
            until: u64::MAX,
            row: (from, from),
            made: 0,
        }
    }

    /// Keeps no entry from the line at `until` on.
    pub fn up_to(self, until: u64) -> Self {
        Self { until, ..self }
    }

    /// The next line is the one from `start` to `end`.
    pub fn at_row(&mut self, start: u64, end: u64) {
        self.row = (start, end);
        self.made = 0;
    }

    pub fn kept(&self) -> &VecDeque<Kept> {
        &self.kept
    }

    /// Whether an entry is held that was not taken back.
    pub fn counts(&self) -> bool {
        self.kept.iter().any(|kept| !kept.entry.gone)
    }

    /// The line gone back to, when all that is held was taken back with it.
    pub fn back_to(&self) -> Option<&str> {
        self.back_to.as_deref()
    }

    pub fn turn(&self) -> Option<&Turn> {
        self.turn.as_ref()
    }

    /// An entry's id when its line `id` makes several.
    pub fn block_id(&self, id: &str) -> String {
        match self.made {
            0 => id.to_owned(),
            n => format!("{id}#{n}"),
        }
    }

    /// Adds an entry at the end. One with the same id is replaced: an agent
    /// writes a line again when it goes on in a copy of its transcript.
    pub fn add(&mut self, id: String, at: u64, mut what: What) {
        let cut = cut_texts(&mut what, &self.limits);
        self.remove(&id);
        let (row, rev) = self.row;
        if row >= self.until {
            return;
        }
        let entry = Entry {
            id,
            order: row + self.made,
            rev,
            turn: self.turn.as_ref().map_or_default(|t| t.id.clone()),
            at,
            gone: false,
            cut,
            what,
        };
        self.text += entry.size();
        self.kept.push_back(Kept { entry, row });
        self.made += 1;
        self.forget_oldest();
    }

    /// The agent calls a tool. Told twice, when it writes the call down and
    /// when it runs it, in either order: `written` says which this is. Its
    /// place is where it was written down, after the words before it.
    pub fn call(&mut self, id: &str, at: u64, call: Call, written: bool) {
        self.goes_on();
        let Some(index) = self.index_of(id) else {
            self.add(id.to_owned(), at, What::Call(Box::new(call)));
            return;
        };
        if !written {
            return;
        }
        let Some(mut kept) = self.kept.remove(index) else {
            return;
        };
        kept.entry.order = self.row.0 + self.made;
        kept.entry.rev = self.row.1;
        self.made += 1;
        self.kept.push_back(kept);
    }

    /// Changes the call `id`, see `miss` for one that began before what was
    /// read.
    pub fn change_call(&mut self, id: &str, change: impl FnOnce(&mut Call)) {
        let Some(index) = self.index_of(id) else {
            self.miss(id);
            return;
        };
        let entry = &mut self.kept[index].entry;
        let was = entry.size();
        if let What::Call(call) = &mut entry.what {
            change(call);
        }
        entry.cut += cut_texts(&mut entry.what, &self.limits);
        entry.rev = self.row.1;
        self.text = self.text - was + entry.size();
        self.forget_oldest();
    }

    /// Whether the call `id` goes on.
    pub fn is_open(&self, id: &str) -> bool {
        self.entry(id).is_some_and(goes_on)
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.index_of(id).map(|index| &self.kept[index].entry)
    }

    pub fn id_at(&self, order: u64) -> Option<String> {
        let mut entries = self.kept.iter().map(|kept| &kept.entry);
        let found = entries.find(|entry| entry.order == order)?;
        Some(found.id.clone())
    }

    /// A line told of `id`, which is not held: whoever holds it from an
    /// earlier look has to begin anew.
    pub fn miss(&mut self, id: &str) {
        if self.row.0 < self.until && self.index_of(id).is_none() {
            self.lost = self.row.1;
        }
    }

    /// The entry `id` is told better by others.
    pub fn withdraw(&mut self, id: &str) {
        if let Some(index) = self.index_of(id) {
            let entry = &mut self.kept[index].entry;
            entry.gone = true;
            entry.rev = self.row.1;
        }
    }

    /// The id of an entry whose line has none: where the line begins.
    pub fn row_id(&self) -> String {
        format!("at{}", self.row.0)
    }

    /// A prompt with the id `id` begins a turn.
    pub fn begin_turn(&mut self, id: &str, at: u64) {
        self.turn = Some(Turn {
            id: id.to_owned(),
            state: TurnState::Working,
            began: at,
            ended: None,
        });
    }

    /// The turn is over. Calls it leaves open were interrupted, unless it
    /// just ended: a call may go on in the background.
    pub fn end_turn(&mut self, state: TurnState, at: u64) {
        if state == TurnState::Stopped {
            let kept = self.kept.iter_mut().map(|kept| &mut kept.entry);
            for entry in kept.filter(|entry| goes_on(entry)) {
                if let What::Call(call) = &mut entry.what {
                    call.state = CallState::Stopped;
                    call.ended = Some(at);
                }
                entry.rev = self.row.1;
            }
        }
        if let Some(turn) = &mut self.turn {
            turn.state = state;
            turn.ended = Some(at);
        }
    }

    /// The turn is over, however it ended.
    pub fn close_turn(&mut self, at: u64) {
        if self
            .turn
            .as_ref()
            .is_some_and(|t| t.state == TurnState::Working)
        {
            self.end_turn(TurnState::Done, at);
        }
    }

    /// The agent does something: a turn taken for over is not.
    fn goes_on(&mut self) {
        if let Some(turn) = &mut self.turn {
            turn.state = TurnState::Working;
            turn.ended = None;
        }
    }

    /// The agent's words, `last` when they close the turn.
    pub fn said(&mut self, id: String, at: u64, text: String, last: bool) {
        self.add(id, at, What::Said { text, last });
        if last {
            self.end_turn(TurnState::Done, at);
        } else {
            self.goes_on();
        }
    }

    pub fn thought(&mut self, id: String, at: u64, text: String, millis: Option<u64>) {
        self.goes_on();
        self.add(id, at, What::Thought { text, millis });
    }

    pub fn note(&mut self, id: String, at: u64, note: NoteKind, text: String) {
        self.add(id, at, What::Note { note, text });
    }

    /// Remembers the line `id`, which a later prompt may go back to.
    pub fn remember_line(&mut self, id: &str, parent: &str) {
        self.lines.push_back(Line {
            id: id.to_owned(),
            parent: parent.to_owned(),
            start: self.row.0,
        });
        if self.lines.len() > LINES {
            self.lines.pop_front();
            self.forgot = true;
        }
    }

    /// A prompt follows the line `parent`. When that is not the latest one,
    /// the user went back to it: what came after is taken back.
    pub fn follows(&mut self, parent: &str) {
        let Some(from) = self.taken_back(parent) else {
            return;
        };
        if from == 0 && !parent.is_empty() {
            self.back_to = Some(parent.to_owned());
        }
        self.lines.retain(|line| line.start < from);
        for kept in &mut self.kept {
            if kept.row >= from && !kept.entry.gone {
                kept.entry.gone = true;
                kept.entry.rev = self.row.1;
            }
        }
        // Whoever holds entries that went with it, but are not held here,
        // has to begin anew.
        if self.lost > from {
            self.lost = self.row.1;
        }
    }

    /// From where on a prompt that follows the line `parent` takes back
    /// what is there; `None` when it goes on from the latest line. Every
    /// prompt but the first follows a line that is read.
    fn taken_back(&self, parent: &str) -> Option<u64> {
        let latest = self.lines.back().filter(|line| line.id != parent)?;
        if parent.is_empty() {
            return Some(0);
        }
        if !self.lines.iter().any(|line| line.id == parent) {
            // Back to before what is held. With nothing before that, the
            // line is of a kind passed over, and tells nothing.
            return (self.from > 0 || self.forgot).then_some(0);
        }
        // Calls that run side by side make branches: a line on another one
        // than the latest was not gone back to.
        let mut wanted = latest.parent.as_str();
        for line in self.lines.iter().rev().skip(1) {
            if line.id != wanted {
                continue;
            }
            if line.id == parent {
                return Some(line.start + 1);
            }
            wanted = &line.parent;
        }
        None
    }

    /// What the agent said last.
    pub fn answer(&self) -> Option<Answer> {
        let mut entries = self.kept.iter().rev().map(|kept| &kept.entry);
        let said = entries.find(|e| !e.gone && matches!(e.what, What::Said { .. }))?;
        self.answer_in(&said.turn)
    }

    /// The words that closed the latest turn, if it is over.
    pub fn closing(&self) -> Option<Answer> {
        let turn = self.turn.as_ref().filter(|t| t.state == TurnState::Done)?;
        self.answer_in(&turn.id)
    }

    /// What the agent said in turn `turn`: its closing words, or its latest
    /// when there are none.
    pub fn answer_in(&self, turn: &str) -> Option<Answer> {
        let said: Vec<(&Entry, &str)> = self
            .kept
            .iter()
            .map(|kept| &kept.entry)
            .filter(|entry| entry.turn == turn && !entry.gone)
            .filter_map(|entry| match &entry.what {
                What::Said { text, .. } => Some((entry, text.as_str())),
                _ => None,
            })
            .collect();
        let (latest, _) = *said.last()?;
        // The closing words can be several; without any the latest count.
        let closes =
            |(entry, _): &(&Entry, &str)| matches!(entry.what, What::Said { last, .. } if last);
        let from = said.iter().rposition(|said| !closes(said));
        let from = from.map_or(0, |i| (i + 1).min(said.len() - 1));
        let (parts, cut): (Vec<&str>, Vec<usize>) = said[from..]
            .iter()
            .map(|(entry, text)| (*text, entry.cut))
            .unzip();
        let mut text = parts.join("\n\n");
        let whole = text.len();
        text.truncate(text.floor_char_boundary(self.limits.words));
        let works = |t: &Turn| t.id == turn && t.state == TurnState::Working;
        Some(Answer {
            entry: latest.id.clone(),
            turn: turn.to_owned(),
            at: latest.at,
            cut: cut.iter().sum::<usize>() + whole - text.len(),
            text,
            done: !self.turn.as_ref().is_some_and(works),
        })
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.kept.iter().rposition(|kept| kept.entry.id == id)
    }

    fn remove(&mut self, id: &str) {
        if let Some(kept) = self.index_of(id).and_then(|i| self.kept.remove(i)) {
            self.text -= kept.entry.size();
        }
    }

    /// Keeps to the limits: the oldest go first, those of one line together.
    fn forget_oldest(&mut self) {
        while self.kept.len() > self.limits.entries || self.text > self.limits.text {
            // The latest stays, however long.
            if self.kept.len() < 2 {
                return;
            }
            let Some(oldest) = self.kept.pop_front() else {
                return;
            };
            self.text -= oldest.entry.size();
            self.lost = self.lost.max(oldest.entry.rev);
            while self.lines.front().is_some_and(|l| l.start < oldest.row) {
                self.lines.pop_front();
                self.forgot = true;
            }
        }
    }
}

/// Whether `entry` is a call that has not ended.
fn goes_on(entry: &Entry) -> bool {
    matches!(&entry.what, What::Call(call) if call.state == CallState::Running && !entry.gone)
}

/// How long a file's path may be, in bytes: Linux takes none longer.
const PATH: usize = 4096;

/// The texts of `what` that can be long, each with its limit.
fn texts<'a>(what: &'a mut What, limits: &Limits) -> Vec<(&'a mut String, usize)> {
    match what {
        What::Prompt { text, .. }
        | What::Said { text, .. }
        | What::Thought { text, .. }
        | What::Note { text, .. } => vec![(text, limits.words)],
        What::Unknown => Vec::new(),
        What::Call(call) => {
            let mut all = vec![
                (&mut call.input, limits.input),
                (&mut call.result, limits.result),
            ];
            for file in &mut call.files {
                all.push((&mut file.path, PATH));
                all.push((&mut file.patch, limits.patch));
            }
            all
        }
    }
}

/// Cuts the texts of `what` to `limits` and returns how many bytes went.
fn cut_texts(what: &mut What, limits: &Limits) -> usize {
    let mut left = limits.entry;
    let mut cut = 0;
    if let What::Call(call) = what {
        let over = call.files.iter().skip(limits.files);
        cut += over.map(FileChange::size).sum::<usize>();
        call.files.truncate(limits.files);
    }
    for (text, limit) in texts(what, limits) {
        let was = text.len();
        text.truncate(text.floor_char_boundary(limit.min(left)));
        left -= text.len();
        cut += was - text.len();
    }
    cut
}
