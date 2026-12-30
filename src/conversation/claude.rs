//! Claude Code's transcript, measured with 2.1.357: a JSON object per line,
//! every block of an answer on a line of its own.

use serde_json::Value;

use super::held::Held;
use super::model::{By, Call, CallState, FileChange, NoteKind, TurnState};
use super::told;
use crate::agent::Meta;
use crate::heard::{text_of, without_paste_tags};

/// The kinds of lines that tell of the conversation. The others (what was
/// sent to the service, blobs of megabytes) begin with their kind and are
/// passed over unread.
const TELLING: [&str; 5] = ["user", "assistant", "attachment", "system", "call-started"];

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

/// Whether the line may tell something, by its first bytes.
fn telling(line: &[u8]) -> bool {
    line.strip_prefix(b"{\"type\":\"").is_none_or(|rest| {
        let kind = rest.split(|b| *b == b'"').next().unwrap_or_default();
        TELLING.iter().any(|telling| telling.as_bytes() == kind)
    })
}

/// Takes in a line, and returns what it tells about the model.
pub fn take(held: &mut Held, line: &[u8]) -> Option<Meta> {
    if !telling(line) {
        return None;
    }
    let row: Value = serde_json::from_slice(line).ok()?;
    if row["isSidechain"] == true {
        return None;
    }
    let at = super::millis(&row["timestamp"]);
    let mut meta = None;
    match row["type"].as_str()? {
        "user" => user(held, &row, at),
        "assistant" => {
            answered(held, &row, at);
            meta = Meta::of_message(&row["message"]);
        }
        "attachment" => attached(held, &row, at),
        "system" => system(held, &row, at),
        "call-started" => {
            if let Some(id) = row["toolUseId"].as_str() {
                held.call(id, at, call(&row["name"], &row["input"]), false);
            }
        }
        _ => {}
    }
    if let Some(id) = row["uuid"].as_str() {
        held.remember_line(id, row["parentUuid"].as_str().unwrap_or_default());
    }
    meta
}

fn id_of(row: &Value) -> &str {
    row["uuid"].as_str().unwrap_or_default()
}

fn user(held: &mut Held, row: &Value, at: u64) {
    let content = &row["message"]["content"];
    let blocks = content.as_array().map_or_default(Vec::as_slice);
    let results: Vec<&Value> = blocks
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .collect();
    for block in &results {
        finished(held, row, block, at);
    }
    if !results.is_empty() {
        return;
    }
    let images = blocks.iter().filter(|b| b["type"] == "image").count();
    let text = text_of(content).unwrap_or_default();
    if text.is_empty() && images == 0 {
        return;
    }
    let id = id_of(row).to_owned();
    if row["isCompactSummary"] == true {
        held.note(id, at, NoteKind::Compacted, text);
    } else if text.starts_with("[Request interrupted by user") {
        held.end_turn(TurnState::Stopped, at);
        held.note(id, at, NoteKind::Interrupted, String::new());
    } else if let Some(printed) = printed(&text) {
        held.note(id, at, NoteKind::Command, printed);
        held.settle(at);
    } else if let Some(by) = sender(row, &text) {
        held.follows(row["parentUuid"].as_str().unwrap_or_default());
        held.begin_turn(&id, at);
        prompted(held, &id, at, &text, by, images, false);
    }
}

/// Who a prompt came from; `None` for what Claude Code adds to a turn for
/// itself, such as a skill's text.
fn sender(row: &Value, text: &str) -> Option<By> {
    if text.starts_with("Stop hook feedback:") {
        return Some(By::Harness);
    }
    match row["origin"]["kind"].as_str() {
        Some("task-notification") => Some(By::Job),
        Some("human") => Some(By::User),
        _ if row["promptSource"] == "system" => Some(By::Harness),
        _ if row["isMeta"] == true => None,
        Some(_) => Some(By::Harness),
        None => Some(By::User),
    }
}

/// Adds the messages in the prompt `text`.
fn prompted(held: &mut Held, id: &str, at: u64, text: &str, by: By, images: usize, queued: bool) {
    let text = command(text).unwrap_or_else(|| without_paste_tags(text));
    for told in told::messages(&text, by) {
        let id = held.block_id(id);
        held.add(id, at, told.prompt(images, queued));
    }
}

/// What is between the tags `<name>` and `</name>` in `text`.
fn tagged<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{name}>"))?;
    let (inside, _) = rest.split_once(&format!("</{name}>"))?;
    Some(inside.trim())
}

/// A command as it was typed: `/review main`, `!ls`.
fn command(text: &str) -> Option<String> {
    if text.starts_with("<bash-input>") {
        return Some(format!("!{}", tagged(text, "bash-input")?));
    }
    if !text.starts_with("<command-") {
        return None;
    }
    let name = tagged(text, "command-name")?;
    let given = tagged(text, "command-args").unwrap_or_default();
    Some(format!("{name} {given}").trim().to_owned())
}

/// What a command of Claude Code's own printed.
fn printed(text: &str) -> Option<String> {
    let tags = [
        "local-command-stdout",
        "local-command-stderr",
        "bash-stdout",
        "bash-stderr",
    ];
    if !tags.iter().any(|tag| text.starts_with(&format!("<{tag}>"))) {
        return None;
    }
    let parts: Vec<&str> = tags
        .iter()
        .filter_map(|tag| tagged(text, tag))
        .filter(|part| !part.is_empty())
        .collect();
    Some(parts.join("\n"))
}

fn answered(held: &mut Held, row: &Value, at: u64) {
    let message = &row["message"];
    let blocks = message["content"].as_array().map(Vec::as_slice);
    let id = id_of(row);
    if row["isApiErrorMessage"] == true {
        let text = text_of(&message["content"]).unwrap_or_default();
        held.note(id.to_owned(), at, NoteKind::Error, text);
        held.end_turn(TurnState::Failed, at);
        return;
    }
    if message["model"] == "<synthetic>" {
        // "No response requested": nobody's words.
        held.settle(at);
        return;
    }
    let last = matches!(
        message["stop_reason"].as_str(),
        Some("end_turn" | "stop_sequence" | "max_tokens")
    );
    for block in blocks.unwrap_or_default() {
        let words = |key: &str| block[key].as_str().unwrap_or_default().trim().to_owned();
        match block["type"].as_str() {
            Some("text") if !words("text").is_empty() => {
                held.said(held.block_id(id), at, words("text"), last);
            }
            Some("thinking") => {
                let millis = row["thinkingDurationMs"].as_u64();
                held.thought(held.block_id(id), at, words("thinking"), millis);
            }
            Some("tool_use") => {
                if let Some(id) = block["id"].as_str() {
                    held.call(id, at, call(&block["name"], &block["input"]), true);
                }
            }
            _ => {}
        }
    }
}

/// A call as it begins.
fn call(name: &Value, input: &Value) -> Call {
    let title = TITLES
        .iter()
        .find_map(|key| input[key].as_str())
        .and_then(|text| text.trim().lines().next())
        .unwrap_or_default();
    Call {
        tool: name.as_str().unwrap_or_default().to_owned(),
        title: title.chars().take(TITLE).collect(),
        input: super::input_text(input),
        state: CallState::Running,
        ended: None,
        result: String::new(),
        files: Vec::new(),
        job: None,
        subagent: None,
    }
}

/// A call ended: `block` has what the agent was told of it, `row` what
/// Claude Code knows beside that.
fn finished(held: &mut Held, row: &Value, block: &Value, at: u64) {
    let Some(id) = block["tool_use_id"].as_str() else {
        return;
    };
    let known = &row["toolUseResult"];
    let state = if row["permissionDecision"]["decision"] == "reject" {
        CallState::Refused
    } else if known["interrupted"] == true {
        CallState::Stopped
    } else if block["is_error"] == true {
        CallState::Failed
    } else {
        CallState::Done
    };
    let text = |value: &Value| value.as_str().map(str::to_owned);
    held.change_call(id, |call| {
        call.state = state;
        call.ended = Some(at);
        call.result = text_of(&block["content"]).unwrap_or_default();
        call.files = changed_files(known);
        call.job = text(&known["backgroundTaskId"]);
        call.subagent = text(&known["agentId"]);
    });
}

/// The files a call changed: an edit tells of its own, a shell command of
/// all it touched.
fn changed_files(known: &Value) -> Vec<FileChange> {
    if let Some(files) = known["bashEditDiff"]["files"].as_array() {
        return files
            .iter()
            .filter_map(|file| changed_file(&file["filePath"], &file["hunks"]))
            .collect();
    }
    if known["type"] == "create" {
        let path = known["filePath"].as_str().unwrap_or_default().to_owned();
        let content = known["content"].as_str().unwrap_or_default();
        return vec![super::new_file(path, content)];
    }
    changed_file(&known["filePath"], &known["structuredPatch"])
        .into_iter()
        .collect()
}

fn changed_file(path: &Value, hunks: &Value) -> Option<FileChange> {
    let hunks = hunks.as_array().filter(|hunks| !hunks.is_empty())?;
    let mut patch = String::new();
    for hunk in hunks {
        let n = |key: &str| hunk[key].as_u64().unwrap_or_default();
        let head = format!(
            "@@ -{},{} +{},{} @@\n",
            n("oldStart"),
            n("oldLines"),
            n("newStart"),
            n("newLines")
        );
        patch.push_str(&head);
        for line in hunk["lines"].as_array().into_iter().flatten() {
            patch.push_str(line.as_str().unwrap_or_default());
            patch.push('\n');
        }
    }
    Some(FileChange::from_patch(path.as_str()?.to_owned(), patch))
}

fn attached(held: &mut Held, row: &Value, at: u64) {
    let attachment = &row["attachment"];
    match attachment["type"].as_str() {
        // Typed, or told by a job, while the agent works.
        Some("queued_command") => {
            let by = match attachment["origin"]["kind"].as_str() {
                Some("task-notification") => By::Job,
                Some("human") | None => By::User,
                Some(_) => By::Harness,
            };
            if let Some(text) = text_of(&attachment["prompt"]) {
                prompted(held, id_of(row), at, &text, by, 0, true);
            }
        }
        // Messages imkr's hook handed over beside a prompt. What a `Stop`
        // hook handed over is here a second time, and left out.
        Some("hook_additional_context") => {
            let texts = attachment["content"].as_array().into_iter().flatten();
            for text in texts.filter_map(Value::as_str) {
                if text.starts_with("Messages came in for you through imkr") {
                    prompted(held, id_of(row), at, text, By::Imkr, 0, false);
                }
            }
        }
        _ => {}
    }
}

fn system(held: &mut Held, row: &Value, at: u64) {
    match row["subtype"].as_str() {
        Some("turn_duration") => held.settle(at),
        Some("local_command") => {
            if let Some(text) = row["content"].as_str().and_then(printed) {
                held.note(id_of(row).to_owned(), at, NoteKind::Command, text);
            }
        }
        _ => {}
    }
}
