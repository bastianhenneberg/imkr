//! What a conversation is made of, as the server, `imkr conversation` and
//! the apps pass it on.

use serde::{Deserialize, Serialize};

/// One thing that happened in a conversation. A later look may give the
/// same `id` again, changed: a call that ended, words taken back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// The agent's own id for it, the same after every restart.
    pub id: String,
    /// Where it belongs among the others: they are sorted by it. It can
    /// change, as a call is told of before the words it follows.
    pub order: u64,
    /// The transcript's length up to the line that last changed it.
    pub rev: u64,
    /// The turn it is part of, by the id of the turn's first prompt; empty
    /// when that lies before what was read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub turn: String,
    /// Milliseconds since 1970.
    pub at: u64,
    /// Not part of it any more: the user rewound to before it, or finer
    /// entries tell the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    /// How many bytes were left out of its texts: `Conversation::whole` has
    /// them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cut: usize,
    #[serde(flatten)]
    pub what: What,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Entry {
    /// How much text it holds, in bytes.
    pub fn size(&self) -> usize {
        self.id.len() + self.turn.len() + self.what.size()
    }
}

/// What an [`Entry`] is. Here as in the other enums `Unknown` is what only
/// a newer imkr tells of, on another machine: the rest stays readable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum What {
    /// Something the agent was told.
    Prompt {
        by: By,
        /// The agent that wrote it, as `imkr msg` takes it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        address: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "is_zero")]
        images: usize,
        /// It came while the agent worked, and joined that turn.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        queued: bool,
    },
    /// The agent's words.
    Said {
        text: String,
        /// The words that close the turn, not a line between two calls.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        last: bool,
    },
    /// The agent thought; often it does not tell what.
    Thought {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        millis: Option<u64>,
    },
    Call(Box<Call>),
    Note {
        note: NoteKind,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
    #[serde(other)]
    Unknown,
}

impl What {
    /// How much text it holds, in bytes.
    fn size(&self) -> usize {
        match self {
            Self::Unknown => 0,
            Self::Prompt { text, address, .. } => {
                text.len() + address.as_ref().map_or(0, String::len)
            }
            Self::Said { text, .. } | Self::Thought { text, .. } | Self::Note { text, .. } => {
                text.len()
            }
            Self::Call(call) => {
                let files: usize = call.files.iter().map(FileChange::size).sum();
                call.input.len() + call.result.len() + files
            }
        }
    }
}

/// Who told the agent something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum By {
    User,
    /// Another agent, through `imkr msg`.
    Agent,
    /// A background job of the agent's own that ended.
    Job,
    /// imkr itself, about an agent's bees.
    Imkr,
    /// The program the agent runs in: a hook, a schedule.
    Harness,
    #[serde(other)]
    Unknown,
}

/// A tool the agent called.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub tool: String,
    /// What it does in a line: the file, the command.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// What the tool was given: a command as it is, else JSON.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input: String,
    pub state: CallState,
    /// Milliseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub result: String,
    /// The files it changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileChange>,
    /// The background job it started, by the agent's id for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// The subagent it started, by the agent's id for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CallState {
    /// Not ended: it runs, or waits for the user to allow it.
    Running,
    Done,
    Failed,
    /// The user, a rule or a hook did not allow it.
    Refused,
    /// The user interrupted it.
    Stopped,
    #[serde(other)]
    Unknown,
}

/// A file a call changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    /// The change as a unified diff without its file header.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub patch: String,
}

impl FileChange {
    /// How much text it holds, in bytes.
    pub fn size(&self) -> usize {
        self.path.len() + self.patch.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoteKind {
    /// The agent summed up what was said so far, and goes on from that.
    Compacted,
    /// The user interrupted the agent.
    Interrupted,
    /// The agent's model or service failed.
    Error,
    /// What a command of the agent's own program printed.
    Command,
    #[serde(other)]
    Unknown,
}

/// The agent's latest turn: from a prompt to the words that close it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// The id of its first prompt.
    pub id: String,
    pub state: TurnState,
    /// Milliseconds since 1970.
    pub began: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TurnState {
    Working,
    Done,
    Failed,
    Stopped,
    #[serde(other)]
    Unknown,
}

/// What an agent said at the end of a turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The id of its last entry.
    pub entry: String,
    pub turn: String,
    /// Milliseconds since 1970.
    pub at: u64,
    pub text: String,
    /// How many bytes of it are missing, as in [`Entry::cut`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cut: usize,
    /// The turn is over. Without it these are the latest words of one that
    /// goes on.
    pub done: bool,
}
