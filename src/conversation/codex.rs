//! Codex's transcript, measured with its versions 0.137 to 0.175. Since
//! 0.156 a line tells of every item when it is complete; before that the
//! words and the calls of tools had events of their own. A file has the one
//! or the other.

use serde_json::Value;

use super::held::Held;
use super::model::{By, Call, CallState, FileChange, NoteKind, TurnState, What};
use super::{calls, millis, told};
use crate::heard::text_of;

/// What has to be known of the lines before.
#[derive(Debug, Default)]
pub struct Reader {
    /// A turn began that has no prompt yet.
    awaits_prompt: bool,
    /// The calls that go on, and whether finer items told of them since: a
    /// call may run a script that runs several commands.
    open: Vec<(String, bool)>,
}

impl Reader {
    /// Takes in a line.
    pub fn take(&mut self, held: &mut Held, line: &[u8]) {
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let at = millis(&row["timestamp"]);
        let payload = &row["payload"];
        match row["type"].as_str() {
            Some("event_msg") => self.event(held, payload, at),
            Some("response_item") => self.response(held, payload, at),
            Some("compacted") => {
                let text = payload["message"].as_str().unwrap_or_default().to_owned();
                held.note(held.row_id(), at, NoteKind::Compacted, text);
            }
            _ => {}
        }
    }

    fn event(&mut self, held: &mut Held, event: &Value, at: u64) {
        let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
        match event["type"].as_str() {
            Some("task_started") => self.awaits_prompt = true,
            Some("task_complete") => {
                self.open.clear();
                held.close_turn(at);
            }
            Some("turn_aborted") => {
                self.open.clear();
                held.end_turn(TurnState::Stopped, at);
                held.note(held.row_id(), at, NoteKind::Interrupted, String::new());
            }
            Some("item_completed") => self.item(held, event, at),
            Some("user_message") => {
                let list = |key: &str| event[key].as_array().map_or(0, Vec::len);
                let images = list("images") + list("local_images");
                self.prompted(held, &held.row_id(), at, &text(&event["message"]), images);
            }
            Some("agent_message") => {
                said(held, held.row_id(), at, text(&event["message"]), event);
            }
            Some("mcp_tool_call_end") => {
                let invocation = &event["invocation"];
                let mut call = mcp_call(invocation);
                let result = &event["result"];
                let failed = result["Err"].is_string() || result["Ok"]["isError"] == true;
                call.state = state(if failed { "failed" } else { "completed" });
                call.result = text_of(&result["Ok"]["content"])
                    .or_else(|| result["Err"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                self.ended(held, &event["call_id"], (at, at), call);
            }
            Some("web_search_end") => {
                let call = finished(&"web_search".into(), &event["query"]);
                self.ended(held, &event["call_id"], (at, at), call);
            }
            _ => {}
        }
    }

    /// An item is complete.
    fn item(&mut self, held: &mut Held, event: &Value, at: u64) {
        let item = &event["item"];
        let id = item["id"]
            .as_str()
            .map_or_else(|| held.row_id(), str::to_owned);
        let began = event["started_at_ms"].as_u64().unwrap_or(at);
        let ended = event["completed_at_ms"].as_u64().unwrap_or(at);
        let call = match item["type"].as_str() {
            Some("UserMessage") => {
                let blocks = item["content"].as_array().into_iter().flatten();
                let images = blocks.filter(|b| b["type"] != "text").count();
                let text = text_of(&item["content"]).unwrap_or_default();
                return self.prompted(held, &id, began, &text, images);
            }
            Some("AgentMessage") => {
                return said(held, id, ended, words(&item["content"]), item);
            }
            Some("Reasoning") => {
                let lines = item["summary_text"].as_array().into_iter().flatten();
                let summary: Vec<&str> = lines.filter_map(Value::as_str).collect();
                let millis = ended.checked_sub(began);
                return held.thought(id, began, summary.join("\n\n"), millis);
            }
            Some("CommandExecution") => Call {
                state: state(item["status"].as_str().unwrap_or_default()),
                result: item["aggregated_output"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                ..finished(&"shell".into(), &command(&item["command"]).into())
            },
            Some("FileChange") => file_change(item),
            Some("McpToolCall") => Call {
                state: state(item["status"].as_str().unwrap_or_default()),
                result: text_of(&item["result"]["content"])
                    .or_else(|| text_of(&item["error"]["message"]))
                    .unwrap_or_default(),
                ..mcp_call(item)
            },
            Some("Extension") => finished(&item["kind"], &item["query"]),
            Some("ImageView") => finished(&"view_image".into(), &item["path"]),
            Some("SubAgentActivity") => Call {
                subagent: item["agent_thread_id"].as_str().map(calls::first_line),
                ..finished(&"subagent".into(), &item["kind"])
            },
            _ => return,
        };
        self.ended(held, &id.into(), (began, ended), call);
    }

    /// The call `id` was made and is over; `times` are when it began and
    /// ended.
    fn ended(&mut self, held: &mut Held, id: &Value, times: (u64, u64), mut call: Call) {
        let Some(id) = id.as_str() else {
            return;
        };
        self.open.retain(|(open, _)| open != id);
        for (_, told) in &mut self.open {
            *told = true;
        }
        call.ended = Some(times.1);
        held.add(id.to_owned(), times.0, What::Call(Box::new(call)));
    }

    /// What was sent to the model: here a call shows while it runs.
    fn response(&mut self, held: &mut Held, item: &Value, at: u64) {
        let id = item["call_id"].as_str().unwrap_or_default();
        match item["type"].as_str() {
            Some("function_call") => {
                let given = item["arguments"].as_str().unwrap_or_default();
                let input = serde_json::from_str(given).unwrap_or(Value::Null);
                self.begun(held, id, at, Call::begun(&item["name"], &input));
            }
            Some("custom_tool_call") => {
                self.begun(held, id, at, Call::begun(&item["name"], &item["input"]));
            }
            Some("function_call_output" | "custom_tool_call_output") => {
                self.returned(held, id, at, &item["output"]);
            }
            Some("message") => self.handed(held, item, at),
            _ => {}
        }
    }

    fn begun(&mut self, held: &mut Held, id: &str, at: u64, call: Call) {
        self.open.push((id.to_owned(), false));
        held.call(id, at, call, true);
    }

    /// The call `id` is over with `output`.
    fn returned(&mut self, held: &mut Held, id: &str, at: u64, output: &Value) {
        let Some(index) = self.open.iter().position(|(open, _)| open == id) else {
            held.miss(id);
            return;
        };
        let (_, told) = self.open.remove(index);
        if told {
            held.withdraw(id);
            return;
        }
        held.change_call(id, |call| {
            call.state = CallState::Done;
            call.ended = Some(at);
            call.result = words(output);
        });
    }

    /// Messages imkr's hooks handed over: from `Stop` as a prompt that goes
    /// on, from `UserPromptSubmit` beside a prompt. No item tells of them.
    fn handed(&mut self, held: &mut Held, item: &Value, at: u64) {
        let text = words(&item["content"]);
        let goes_on = item["role"] == "user";
        let text = match item["role"].as_str() {
            Some("user") => hook_prompt(&text),
            Some("developer") => Some(text.as_str()),
            _ => None,
        };
        let Some(text) = text.filter(|text| text.starts_with(told::HANDED)) else {
            return;
        };
        let id = held.row_id();
        if goes_on {
            held.begin_turn(&id, at);
        }
        add_prompts(held, &id, at, text, (By::Imkr, 0, false));
    }

    /// The user wrote `text`: the beginning of a turn, or a word to one that
    /// goes on.
    fn prompted(&mut self, held: &mut Held, id: &str, at: u64, text: &str, images: usize) {
        let works = held.turn().is_some_and(|t| t.state == TurnState::Working);
        let queued = works && !self.awaits_prompt;
        self.awaits_prompt = false;
        if !queued {
            held.begin_turn(id, at);
        }
        add_prompts(held, id, at, text, (By::User, images, queued));
    }
}

/// What a `Stop` hook said, which Codex wraps to tell it from the user's.
fn hook_prompt(text: &str) -> Option<&str> {
    let (_, inside) = text.strip_prefix("<hook_prompt")?.split_once('>')?;
    Some(inside.trim_end().trim_end_matches("</hook_prompt>"))
}

/// Adds the messages in `text`, by whom, with how many images, and whether
/// the agent worked when they came.
fn add_prompts(
    held: &mut Held,
    id: &str,
    at: u64,
    text: &str,
    (by, images, queued): (By, usize, bool),
) {
    for told in told::messages(text, by) {
        let id = held.block_id(id);
        held.add(id, at, told.prompt(images, queued));
    }
}

/// The agent's words; `message` says whether they close the turn.
fn said(held: &mut Held, id: String, at: u64, text: String, message: &Value) {
    if !text.is_empty() {
        held.said(id, at, text, message["phase"] == "final_answer");
    }
}

/// The text of a string or of blocks, whatever their kind.
fn words(content: &Value) -> String {
    let blocks = content.as_array().into_iter().flatten();
    let texts: Vec<&str> = blocks.filter_map(|b| b["text"].as_str()).collect();
    let joined = texts.join("\n");
    content.as_str().unwrap_or(&joined).trim().to_owned()
}

fn state(status: &str) -> CallState {
    match status {
        "failed" => CallState::Failed,
        "declined" => CallState::Refused,
        _ => CallState::Done,
    }
}

/// A call told of only once it is over.
fn finished(tool: &Value, input: &Value) -> Call {
    Call {
        state: CallState::Done,
        ..Call::begun(tool, input)
    }
}

/// A call of an MCP server's tool, named as Claude Code names it.
fn mcp_call(call: &Value) -> Call {
    let part = |key: &str| call[key].as_str().unwrap_or_default();
    let name = format!("mcp__{}__{}", part("server"), part("tool"));
    finished(&name.into(), &call["arguments"])
}

/// A command as the user would type it, out of `bash -lc COMMAND`.
fn command(argv: &Value) -> String {
    let argv: Vec<&str> = argv
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    match argv[..] {
        [_, flag, command] if flag.starts_with('-') && flag.ends_with('c') => command.to_owned(),
        _ => argv.join(" "),
    }
}

fn file_change(item: &Value) -> Call {
    let changes = item["changes"].as_object();
    let files: Vec<FileChange> = changes
        .into_iter()
        .flatten()
        .map(|(path, change)| {
            let text = |key: &str| change[key].as_str().unwrap_or_default();
            match change["type"].as_str() {
                Some("add") => FileChange::created(path.clone(), text("content")),
                Some("delete") => FileChange::deleted(path.clone(), text("content")),
                _ => {
                    let path = change["move_path"].as_str().unwrap_or(path);
                    FileChange::from_patch(path.to_owned(), text("unified_diff").to_owned())
                }
            }
        })
        .collect();
    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let mut call = Call {
        state: state(item["status"].as_str().unwrap_or_default()),
        result: item["stderr"].as_str().unwrap_or_default().to_owned(),
        ..finished(&"apply_patch".into(), &paths.join("\n").into())
    };
    call.files = files;
    call
}
