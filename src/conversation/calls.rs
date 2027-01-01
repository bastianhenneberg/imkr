//! The calls of an agent's tools and the files they change, in the same form
//! for every agent.

use serde_json::Value;

use super::model::{Call, CallState, FileChange};

/// The inputs that say in a line what a call does, the best first.
const TITLES: [&str; 10] = [
    "description",
    "command",
    "file_path",
    "notebook_path",
    "pattern",
    "query",
    "url",
    "skill",
    "subject",
    "prompt",
];

/// How long a call's title may be, in characters.
const TITLE: usize = 200;

impl Call {
    /// A call of the tool `name` as it begins.
    pub fn begun(name: &Value, input: &Value) -> Self {
        let title = TITLES.iter().find_map(|key| input[key].as_str());
        Self {
            tool: first_line(name.as_str().unwrap_or_default()),
            title: title_of(title.or(input.as_str()).unwrap_or_default()),
            input: input_text(input),
            state: CallState::Running,
            ended: None,
            result: String::new(),
            files: Vec::new(),
            job: None,
            subagent: None,
        }
    }
}

/// The first line of `text`, as much as a title or a name may have.
pub fn first_line(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    line.chars().take(TITLE).collect()
}

/// The first line of `text` as a title: that it goes on is seen.
fn title_of(text: &str) -> String {
    let mut title = first_line(text);
    let line = text.trim().lines().next().unwrap_or_default();
    if title.len() < line.len() {
        title.push('…');
    }
    title
}

/// What a tool was given: a command alone as it is, everything else as JSON.
fn input_text(input: &Value) -> String {
    match input {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Object(fields) => match fields.get("command").and_then(Value::as_str) {
            Some(command) => command.to_owned(),
            None => input.to_string(),
        },
        _ => input.to_string(),
    }
}

impl FileChange {
    /// A change by its unified diff.
    pub fn from_patch(path: String, patch: String) -> Self {
        let begins = |with: char| patch.lines().filter(|l| l.starts_with(with)).count();
        Self {
            path,
            added: begins('+'),
            removed: begins('-'),
            patch,
        }
    }

    /// A file that was not there before.
    pub fn created(path: String, content: &str) -> Self {
        let (count, lines) = marked('+', content);
        Self::from_patch(path, format!("@@ -0,0 +1,{count} @@\n{lines}"))
    }

    /// A file that is not there any more.
    pub fn deleted(path: String, content: &str) -> Self {
        let (count, lines) = marked('-', content);
        Self::from_patch(path, format!("@@ -1,{count} +0,0 @@\n{lines}"))
    }
}

/// The lines of `content` with `mark` before each, and how many they are.
fn marked(mark: char, content: &str) -> (usize, String) {
    let lines: Vec<String> = content.lines().map(|l| format!("{mark}{l}\n")).collect();
    (lines.len(), lines.concat())
}
