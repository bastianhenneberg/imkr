//! Conversations from made-up transcripts, in the shape the agents write
//! them.

use serde_json::json;

use super::model::{FileChange, TurnState};
use super::*;

/// 24.12.2026, 11:00 UTC: the minute 0 of the transcripts here.
const START: u64 = 1_798_110_000_000;

/// A transcript that is written line by line.
struct Transcript {
    path: PathBuf,
    /// The id of the latest line, which the next one follows.
    latest: String,
    lines: u64,
}

impl Transcript {
    fn new(name: &str) -> Self {
        let dir = crate::testdir::root().join("conversation");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.jsonl"));
        std::fs::write(&path, "").unwrap();
        Self {
            path,
            latest: String::new(),
            lines: 0,
        }
    }

    fn write(&self, line: &str) {
        use std::io::Write;
        let mut file = File::options().append(true).open(&self.path).unwrap();
        writeln!(file, "{line}").unwrap();
    }

    /// Adds a line of Claude Code's: line n is `l<n>`, one minute after the
    /// one before, and follows it.
    fn line(&mut self, mut fields: Value) -> String {
        let id = format!("l{}", self.lines);
        fields["uuid"] = json!(id);
        fields["timestamp"] = json!(format!("2026-12-24T11:{:02}:00.000Z", self.lines));
        if fields["parentUuid"].is_null() {
            fields["parentUuid"] = json!(self.latest);
        }
        self.write(&fields.to_string());
        self.latest.clone_from(&id);
        self.lines += 1;
        id
    }

    fn asked(&mut self, text: &str) -> String {
        self.line(json!({"type": "user", "origin": {"kind": "human"},
            "message": {"content": text}}))
    }

    fn block(&mut self, block: &Value, stop: &str) -> String {
        self.line(json!({"type": "assistant", "message": {
            "model": "claude-opus-5-5", "stop_reason": stop, "content": [block]}}))
    }

    fn said(&mut self, text: &str, stop: &str) -> String {
        self.block(&json!({"type": "text", "text": text}), stop)
    }

    fn calls(&mut self, id: &str, tool: &str, input: &Value) -> String {
        let block = json!({"type": "tool_use", "id": id, "name": tool, "input": input});
        self.block(&block, "tool_use")
    }

    /// The call `id` ended with `text`; `row` has what else the line says.
    fn result(&mut self, id: &str, text: &str, mut row: Value) -> String {
        row["type"] = json!("user");
        let failed = row["failed"] == true;
        row["message"] = json!({"content": [
            {"type": "tool_result", "tool_use_id": id, "content": text, "is_error": failed}]});
        self.line(row)
    }

    fn read(&self) -> Conversation {
        Conversation::open(&self.path).unwrap()
    }

    fn read_with(&self, limits: Limits) -> Conversation {
        let file = open(&self.path).unwrap();
        Conversation::tail(&self.path, &file, u64::MAX, limits).unwrap()
    }
}

impl Conversation {
    fn entries(&self) -> Vec<&Entry> {
        self.held.kept().iter().map(|kept| &kept.entry).collect()
    }

    fn calls(&self) -> Vec<&Call> {
        self.entries()
            .into_iter()
            .filter_map(|entry| match &entry.what {
                What::Call(call) => Some(&**call),
                _ => None,
            })
            .collect()
    }

    fn turn_state(&self) -> TurnState {
        self.held.turn().unwrap().state
    }

    /// The words of the prompts and answers, taken back ones left out.
    fn words(&self) -> Vec<&str> {
        self.entries()
            .into_iter()
            .filter(|entry| !entry.gone)
            .filter_map(|entry| match &entry.what {
                What::Prompt { text, .. } | What::Said { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn a_turn_has_its_prompt_thoughts_calls_and_closing_words() {
    let mut t = Transcript::new("turn");
    let prompt = t.asked("fix the login");
    t.block(&json!({"type": "thinking", "thinking": ""}), "tool_use");
    t.said("Let me look.", "tool_use");
    t.calls("c1", "Bash", &json!({"command": "ls\npwd"}));
    t.result("c1", "src", json!({}));
    let closing = t.said("Fixed.", "end_turn");

    let read = t.read();
    let kinds: Vec<&str> = read
        .entries()
        .iter()
        .map(|entry| match &entry.what {
            What::Prompt { by: By::User, .. } => "prompt",
            What::Thought { .. } => "thought",
            What::Said { last: false, .. } => "said",
            What::Said { last: true, .. } => "closing",
            What::Call(_) => "call",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["prompt", "thought", "said", "call", "closing"]);
    assert!(read.entries().iter().all(|entry| entry.turn == prompt));
    assert_eq!(read.entries()[4].id, closing);
    let turn = read.held.turn().unwrap();
    assert_eq!((turn.began, turn.ended), (START, Some(START + 5 * 60_000)));
    assert_eq!(turn.state, TurnState::Done);
}

#[test]
fn a_call_runs_until_its_result_is_there() {
    let mut t = Transcript::new("call");
    t.asked("look");
    t.calls("c1", "Bash", &json!({"command": "ls\npwd"}));
    let running = t.read();
    let call = running.calls()[0];
    assert_eq!(
        (call.title.as_str(), call.input.as_str()),
        ("ls…", "ls\npwd")
    );
    assert_eq!((call.state, call.ended), (CallState::Running, None));

    t.result("c1", "src", json!({}));
    let done = t.read();
    let call = done.calls()[0];
    assert_eq!((call.state, call.result.as_str()), (CallState::Done, "src"));
    assert_eq!(call.ended, Some(START + 2 * 60_000));
}

#[test]
fn a_call_that_did_not_go_through_says_why() {
    let mut t = Transcript::new("states");
    t.asked("look");
    let ends = [
        json!({"failed": true}),
        json!({"failed": true, "permissionDecision": {"decision": "reject", "source": "hook"}}),
        json!({"toolUseResult": {"interrupted": true}}),
    ];
    for (n, end) in ends.into_iter().enumerate() {
        let id = format!("c{n}");
        t.calls(&id, "Bash", &json!({"command": "x"}));
        t.result(&id, "no", end);
    }
    let states: Vec<CallState> = t.read().calls().iter().map(|call| call.state).collect();
    let expected = [CallState::Failed, CallState::Refused, CallState::Stopped];
    assert_eq!(states, expected);
}

/// Claude Code notes that a call runs at once, but may write the words
/// before it, and the call itself, only later.
#[test]
fn a_call_noted_early_still_stands_after_the_words_before_it() {
    let mut t = Transcript::new("early");
    t.asked("look");
    t.write(
        &json!({"type": "call-started", "toolUseId": "c1", "name": "Bash",
            "input": {"command": "ls"}, "timestamp": "2026-12-24T11:01:00.000Z"})
        .to_string(),
    );
    assert_eq!(t.read().calls()[0].state, CallState::Running);

    t.said("Let me look.", "tool_use");
    t.calls("c1", "Bash", &json!({"command": "ls"}));
    let read = t.read();
    let entries = read.entries();
    assert_eq!(read.calls().len(), 1, "one call, told of twice");
    assert!(matches!(entries[1].what, What::Said { .. }));
    assert!(entries.is_sorted_by_key(|entry| entry.order));
}

#[test]
fn changed_files_come_with_their_diff() {
    let hunk = json!([{"oldStart": 3, "oldLines": 2, "newStart": 3, "newLines": 2,
        "lines": [" fn a() {", "-  old", "+  new"]}]);
    let mut t = Transcript::new("files");
    t.asked("change them");
    let ends = [
        json!({"filePath": "/w/a.rs", "structuredPatch": hunk.clone()}),
        json!({"type": "create", "filePath": "/w/b.rs", "structuredPatch": [], "content": "x\ny\n"}),
        json!({"bashEditDiff": {"files": [{"filePath": "/w/c.rs", "hunks": hunk}]}}),
    ];
    for (n, end) in ends.into_iter().enumerate() {
        let id = format!("c{n}");
        t.calls(&id, "Edit", &json!({"file_path": "x"}));
        t.result(&id, "ok", json!({"toolUseResult": end}));
    }
    let read = t.read();
    let files: Vec<&FileChange> = read.calls().iter().map(|call| &call.files[0]).collect();
    let counts: Vec<_> = files
        .iter()
        .map(|f| (f.path.as_str(), f.added, f.removed))
        .collect();
    assert_eq!(
        counts,
        [("/w/a.rs", 1, 1), ("/w/b.rs", 2, 0), ("/w/c.rs", 1, 1)]
    );
    assert_eq!(
        files[0].patch,
        "@@ -3,2 +3,2 @@\n fn a() {\n-  old\n+  new\n"
    );
    assert_eq!(files[1].patch, "@@ -0,0 +1,2 @@\n+x\n+y\n");
}

#[test]
fn background_jobs_and_subagents_are_named() {
    let mut t = Transcript::new("jobs");
    t.asked("run them");
    t.calls("c1", "Bash", &json!({"command": "sleep 9"}));
    t.result(
        "c1",
        "",
        json!({"toolUseResult": {"backgroundTaskId": "job7"}}),
    );
    t.calls("c2", "Agent", &json!({"description": "Look around"}));
    t.result("c2", "", json!({"toolUseResult": {"agentId": "a9"}}));
    let read = t.read();
    assert_eq!(read.calls()[0].job.as_deref(), Some("job7"));
    assert_eq!(read.calls()[1].subagent.as_deref(), Some("a9"));
}

#[test]
fn what_is_not_conversation_is_passed_over() {
    let mut t = Transcript::new("noise");
    t.asked("hello");
    t.write(r#"{"type":"api-request-body","blob":"user"}"#);
    t.write("not json at all");
    t.write(r#"{"type":"something-new","message":{"content":"x"}}"#);
    // A skill's text, added for the agent.
    t.line(json!({"type": "user", "isMeta": true, "message": {"content": "skill"}}));
    // A subagent's own words.
    t.line(json!({"type": "assistant", "isSidechain": true,
        "message": {"content": [{"type": "text", "text": "inner"}]}}));
    t.said("Hello.", "end_turn");
    assert_eq!(t.read().words(), ["hello", "Hello."]);
}

#[test]
fn a_prompt_typed_while_the_agent_works_joins_the_turn() {
    let mut t = Transcript::new("queued");
    let first = t.asked("fix it");
    t.line(
        json!({"type": "attachment", "attachment": {"type": "queued_command",
        "origin": {"kind": "human"}, "prompt": "and the test"}}),
    );
    t.said("Both done.", "end_turn");
    let read = t.read();
    let queued = read.entries()[1];
    assert_eq!(queued.turn, first);
    assert!(matches!(
        queued.what,
        What::Prompt {
            queued: true,
            by: By::User,
            ..
        }
    ));
}

/// `imkr msg --wait` goes by it: words said before the stop are no answer,
/// and neither is what the agent says to the next prompt.
#[test]
fn a_turn_the_user_stopped_is_told_by_its_message() {
    let mut t = Transcript::new("stopped");
    t.asked("something else");
    t.said("Something.", "end_turn");
    t.asked(MESSAGE);
    t.said("Looking.", "tool_use");
    assert!(!t.read().stopped(MESSAGE, START));
    let interrupted = json!([{"type": "text", "text": "[Request interrupted by user]"}]);
    t.line(json!({"type": "user", "message": {"content": interrupted}}));
    assert!(t.read().stopped(MESSAGE, START));
    t.asked("and now");
    t.said("Now this.", "end_turn");
    let read = t.read();
    assert!(read.stopped(MESSAGE, START));
    assert!(!read.stopped("and now", START) && !read.stopped("something else", START));
}

#[test]
fn an_interrupted_turn_stops_with_its_calls() {
    let mut t = Transcript::new("interrupted");
    t.asked("go");
    t.calls("c1", "Bash", &json!({"command": "sleep 9"}));
    let interrupted = json!([{"type": "text", "text": "[Request interrupted by user]"}]);
    t.line(json!({"type": "user", "message": {"content": interrupted}}));
    let read = t.read();
    assert_eq!(read.turn_state(), TurnState::Stopped);
    assert_eq!(read.calls()[0].state, CallState::Stopped);
    assert!(matches!(
        read.entries()[2].what,
        What::Note {
            note: NoteKind::Interrupted,
            ..
        }
    ));
}

#[test]
fn an_error_of_the_service_fails_the_turn() {
    let mut t = Transcript::new("error");
    t.asked("go");
    t.line(
        json!({"type": "assistant", "isApiErrorMessage": true, "message": {
        "model": "<synthetic>", "content": [{"type": "text", "text": "API Error: 529"}]}}),
    );
    let read = t.read();
    assert_eq!(read.turn_state(), TurnState::Failed);
    assert_eq!(read.words(), ["go"], "nobody said that");
}

#[test]
fn commands_read_as_they_were_typed() {
    let mut t = Transcript::new("commands");
    t.asked(
        "<command-message>review</command-message>\n<command-name>/review</command-name>\n\
         <command-args>main</command-args>",
    );
    t.asked("<bash-input>ls</bash-input>");
    t.asked("<bash-stdout>src</bash-stdout><bash-stderr></bash-stderr>");
    let read = t.read();
    assert_eq!(read.words(), ["/review main", "!ls"]);
    let printed = What::Note {
        note: NoteKind::Command,
        text: "src".into(),
    };
    assert_eq!(read.entries()[2].what, printed);
    assert_eq!(read.turn_state(), TurnState::Done, "nothing more comes");
}

#[test]
fn a_rewind_takes_back_what_came_after() {
    let mut t = Transcript::new("rewind");
    t.asked("first");
    let kept = t.said("One.", "end_turn");
    t.asked("second");
    t.said("Two.", "end_turn");
    t.line(
        json!({"type": "user", "origin": {"kind": "human"}, "parentUuid": kept,
        "message": {"content": "another second"}}),
    );
    let read = t.read();
    assert_eq!(read.words(), ["first", "One.", "another second"]);
    let gone = read.entries()[2];
    assert!(gone.gone && gone.rev == read.read, "told of as a change");
}

/// Calls that run side by side follow the same line: their results lie on
/// branches, and going on from one of them takes nothing back.
#[test]
fn a_prompt_after_calls_side_by_side_takes_nothing_back() {
    let mut t = Transcript::new("branches");
    t.asked("both");
    let first = t.calls("c1", "Bash", &json!({"command": "a"}));
    let second = t.calls("c2", "Bash", &json!({"command": "b"}));
    let one = t.result("c1", "a", json!({"parentUuid": first}));
    t.result("c2", "b", json!({"parentUuid": second}));
    t.line(
        json!({"type": "user", "origin": {"kind": "human"}, "parentUuid": one,
        "message": {"content": "next"}}),
    );
    assert!(t.read().entries().iter().all(|entry| !entry.gone));
}

#[test]
fn only_the_latest_entries_are_held() {
    let mut t = Transcript::new("window");
    for n in 0..5 {
        t.asked(&format!("prompt {n}"));
    }
    let limits = Limits {
        entries: 2,
        ..Limits::LIST
    };
    let read = t.read_with(limits);
    assert_eq!(read.words(), ["prompt 3", "prompt 4"]);
    let first = read.entries()[0];
    assert!(0 < read.held.lost && read.held.lost < first.rev);
}

#[test]
fn a_long_text_is_cut_and_says_by_how_much() {
    let mut t = Transcript::new("cut");
    // Two bytes each: a cut never parts a character.
    t.asked(&"ä".repeat(600));
    let limits = Limits {
        words: 1001,
        ..Limits::LIST
    };
    let read = t.read_with(limits);
    assert_eq!((read.words()[0].len(), read.entries()[0].cut), (1000, 200));
}

/// The message as imkr delivers it.
const MESSAGE: &str =
    "[imkr message from box:a/0, answer with: imkr msg box:a/0 <text>] are the tests green?";

#[test]
fn an_answer_is_found_however_the_message_came() {
    let handed = format!(
        "Messages came in for you through imkr while you worked. Work on them now and answer \
         as each one says:\n\n[imkr message from box:b/0] other\n\n{MESSAGE}"
    );
    let typed = json!({"type": "user", "origin": {"kind": "human"},
        "message": {"content": MESSAGE.replace("are the", "are\nthe")}});
    let stop = json!({"type": "user", "isMeta": true,
        "message": {"content": format!("Stop hook feedback:\n{handed}")}});
    let beside = json!({"type": "attachment", "attachment": {
        "type": "hook_additional_context", "hookEvent": "UserPromptSubmit",
        "content": [handed.clone()]}});
    for (name, line) in [("typed", typed), ("stop", stop), ("beside", beside)] {
        let mut t = Transcript::new(&format!("answer-{name}"));
        t.asked("something else");
        t.said("Something.", "end_turn");
        if name == "beside" {
            t.asked("and now");
        }
        t.line(line);
        // The copy Claude Code keeps of what a hook said is no prompt.
        t.line(json!({"type": "attachment", "attachment": {
            "type": "hook_blocking_error", "blockingError": {"blockingError": handed.clone()}}}));
        t.said("Looking.", "tool_use");
        t.calls("c1", "Bash", &json!({"command": "cargo test"}));
        t.result("c1", "ok", json!({}));
        t.said("All green.\n\n- 12 passed", "end_turn");
        t.asked("thanks");
        t.said("You're welcome.", "end_turn");
        let answer = t.read().answer_to(MESSAGE, START).unwrap();
        assert_eq!(answer.text, "All green.\n\n- 12 passed", "{name}");
        assert!(answer.done);
    }
}

#[test]
fn an_answer_belongs_to_the_latest_message_since() {
    let mut t = Transcript::new("answer-since");
    t.asked(MESSAGE);
    t.said("Not yet.", "end_turn");
    let read = t.read();
    // The caller knows the second, not the millisecond.
    assert_eq!(
        read.answer_to(MESSAGE, START + 999).unwrap().text,
        "Not yet."
    );
    assert_eq!(read.answer_to(MESSAGE, START + 60_000), None);
    assert_eq!(read.answer_to("something else", START), None);

    t.asked(MESSAGE);
    assert_eq!(t.read().answer_to(MESSAGE, START), None, "no word yet");
    t.said("Looking.", "tool_use");
    let answer = t.read().answer_to(MESSAGE, START).unwrap();
    assert_eq!((answer.text.as_str(), answer.done), ("Looking.", false));
}

#[test]
fn only_a_file_is_read() {
    let dir = crate::testdir::root();
    let error = Conversation::open(&dir).unwrap_err().to_string();
    assert!(error.ends_with("is not a file"), "{error}");
}

impl Transcript {
    /// A transcript of Codex's.
    fn codex(name: &str) -> Self {
        let mut t = Self::new(&format!("codex-{name}"));
        t.row("session_meta", &json!({"cli_version": "0.175.0"}));
        t
    }

    fn row(&mut self, kind: &str, payload: &Value) {
        let at = format!("2026-12-24T11:{:02}:00.000Z", self.lines);
        self.write(&json!({"timestamp": at, "type": kind, "payload": payload}).to_string());
        self.lines += 1;
    }

    fn event(&mut self, kind: &str, mut event: Value) {
        event["type"] = json!(kind);
        self.row("event_msg", &event);
    }

    /// An item that took the minute before its line.
    fn item(&mut self, kind: &str, mut item: Value) {
        item["type"] = json!(kind);
        let ended = START + self.lines * 60_000;
        self.event(
            "item_completed",
            json!({"item": item, "started_at_ms": ended - 60_000, "completed_at_ms": ended}),
        );
    }

    fn codex_asked(&mut self, id: &str, text: &str) {
        self.event("task_started", json!({}));
        let content = json!([{"type": "text", "text": text}]);
        self.item("UserMessage", json!({"id": id, "content": content}));
    }

    fn codex_said(&mut self, id: &str, text: &str, phase: &str) {
        let content = json!([{"type": "Text", "text": text}]);
        self.item(
            "AgentMessage",
            json!({"id": id, "content": content, "phase": phase}),
        );
    }
}

#[test]
fn codex_tells_a_turn_by_its_items() {
    let mut t = Transcript::codex("turn");
    t.codex_asked("u1", "fix the login");
    t.item(
        "Reasoning",
        json!({"id": "r1", "summary_text": ["Where is it?"]}),
    );
    t.codex_said("m1", "Let me look.", "commentary");
    t.item(
        "CommandExecution",
        json!({"id": "e1", "command": ["/bin/zsh", "-lc", "ls src"], "status": "failed",
            "aggregated_output": "none"}),
    );
    t.codex_said("m2", "Fixed.", "final_answer");
    t.event("task_complete", json!({}));

    let read = t.read();
    assert_eq!(read.words(), ["fix the login", "Let me look.", "Fixed."]);
    let thought = What::Thought {
        text: "Where is it?".into(),
        millis: Some(60_000),
    };
    assert_eq!(read.entries()[1].what, thought);
    let call = read.calls()[0];
    assert_eq!(
        (call.input.as_str(), call.state),
        ("ls src", CallState::Failed)
    );
    assert_eq!(call.result, "none");
    assert!(read.entries().iter().all(|entry| entry.turn == "u1"));
    assert_eq!(read.turn_state(), TurnState::Done);
}

#[test]
fn a_codex_call_gives_way_to_the_commands_it_ran() {
    let mut t = Transcript::codex("nested");
    t.codex_asked("u1", "look");
    let call = json!({"type": "custom_tool_call", "call_id": "c1", "name": "exec",
        "input": "run(\"ls\")\nrun(\"pwd\")"});
    t.row("response_item", &call);
    let running = t.read();
    assert_eq!(running.calls()[0].title, "run(\"ls\")…");
    assert_eq!(running.calls()[0].state, CallState::Running);

    t.item(
        "CommandExecution",
        json!({"id": "e1", "command": ["ls"], "status": "completed"}),
    );
    let output = json!({"type": "custom_tool_call_output", "call_id": "c1", "output": "ok"});
    t.row("response_item", &output);
    let read = t.read();
    let gone: Vec<(&str, bool)> = read
        .entries()
        .iter()
        .map(|entry| (entry.id.as_str(), entry.gone))
        .collect();
    assert_eq!(gone, [("u1", false), ("c1", true), ("e1", false)]);
}

#[test]
fn a_codex_call_nothing_else_tells_of_has_its_own_result() {
    let mut t = Transcript::codex("alone");
    t.codex_asked("u1", "wait");
    t.row(
        "response_item",
        &json!({"type": "function_call", "call_id": "c1", "name": "wait",
            "arguments": "{\"query\":\"a while\"}"}),
    );
    t.row(
        "response_item",
        &json!({"type": "function_call_output", "call_id": "c1",
            "output": [{"type": "output_text", "text": "waited"}]}),
    );
    let read = t.read();
    let call = read.calls()[0];
    assert_eq!(
        (call.title.as_str(), call.result.as_str()),
        ("a while", "waited")
    );
    assert_eq!(call.state, CallState::Done);
    assert!(!read.entries()[1].gone);
}

#[test]
fn codex_tells_of_changed_files_and_other_tools() {
    let mut t = Transcript::codex("tools");
    t.codex_asked("u1", "change them");
    let changes = json!({
        "/w/a.rs": {"type": "update", "unified_diff": "@@ -1 +1 @@\n-x\n+y\n", "move_path": null},
        "/w/b.rs": {"type": "add", "content": "x\ny\n"},
        "/w/c.rs": {"type": "delete", "content": "x\n"}});
    t.item(
        "FileChange",
        json!({"id": "f1", "changes": changes, "status": "completed"}),
    );
    t.item(
        "McpToolCall",
        json!({"id": "m1", "server": "brain", "tool": "find", "arguments": {"query": "imkr"},
            "status": "completed", "result": {"content": [{"type": "text", "text": "found"}]}}),
    );
    t.item(
        "Extension",
        json!({"id": "w1", "kind": "web.search", "query": "rust"}),
    );
    let read = t.read();
    let calls = read.calls();
    let mut files: Vec<_> = calls[0]
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.added, f.removed))
        .collect();
    files.sort_unstable();
    assert_eq!(
        files,
        [("/w/a.rs", 1, 1), ("/w/b.rs", 2, 0), ("/w/c.rs", 0, 1)]
    );
    let told: Vec<_> = calls[1..]
        .iter()
        .map(|c| (c.tool.as_str(), c.title.as_str(), c.result.as_str()))
        .collect();
    let expected = [
        ("mcp__brain__find", "imkr", "found"),
        ("web.search", "rust", ""),
    ];
    assert_eq!(told, expected);
}

/// The events before 0.156.
#[test]
fn an_older_codex_is_read_as_well() {
    let mut t = Transcript::codex("older");
    t.event("task_started", json!({}));
    t.event("user_message", json!({"message": "look", "images": []}));
    t.row(
        "response_item",
        &json!({"type": "function_call", "call_id": "c1", "name": "find", "arguments": "{}"}),
    );
    t.event(
        "mcp_tool_call_end",
        json!({"call_id": "c1", "invocation": {"server": "brain", "tool": "find",
            "arguments": {}}, "result": {"Err": "timed out"}}),
    );
    t.row(
        "response_item",
        &json!({"type": "function_call_output", "call_id": "c1", "output": "err"}),
    );
    t.event("web_search_end", json!({"call_id": "s1", "query": "rust"}));
    t.event(
        "agent_message",
        json!({"message": "No.", "phase": "final_answer"}),
    );
    let read = t.read();
    assert_eq!(read.words(), ["look", "No."]);
    let calls = read.calls();
    let first = (
        calls[0].tool.as_str(),
        calls[0].state,
        calls[0].result.as_str(),
    );
    assert_eq!(first, ("mcp__brain__find", CallState::Failed, "timed out"));
    assert_eq!((calls.len(), calls[1].title.as_str()), (2, "rust"));
    assert!(read.entries().iter().all(|entry| !entry.gone));
}

#[test]
fn a_word_to_a_working_codex_joins_the_turn_and_an_abort_ends_it() {
    let mut t = Transcript::codex("abort");
    t.codex_asked("u1", "go");
    let content = json!([{"type": "text", "text": "and this"}]);
    t.item("UserMessage", json!({"id": "u2", "content": content}));
    t.event("turn_aborted", json!({"reason": "interrupted"}));
    let read = t.read();
    assert_eq!(read.entries()[1].turn, "u1");
    assert_eq!(read.turn_state(), TurnState::Stopped);

    t.codex_asked("u3", "again");
    let read = t.read();
    assert_eq!(read.entries().last().unwrap().turn, "u3");
}

#[test]
fn an_answer_of_codex_is_found_however_the_message_came() {
    let handed = format!("Messages came in for you through imkr:\n\n{MESSAGE}");
    let message = |role: &str, text: &str| {
        json!({"type": "message", "role": role,
            "content": [{"type": "input_text", "text": text}]})
    };
    let mut t = Transcript::codex("answer-typed");
    t.codex_asked("u1", MESSAGE);
    t.codex_said("m1", "All green.", "final_answer");
    assert_eq!(
        t.read().answer_to(MESSAGE, START).unwrap().text,
        "All green."
    );

    // Beside a prompt.
    let mut t = Transcript::codex("answer-beside");
    t.codex_asked("u1", "and now");
    t.row("response_item", &message("developer", &handed));
    t.codex_said("m1", "All green.", "final_answer");
    assert_eq!(
        t.read().answer_to(MESSAGE, START).unwrap().text,
        "All green."
    );

    // At the end of a turn, which goes on with it.
    let mut t = Transcript::codex("answer-stop");
    t.codex_asked("u1", "something else");
    t.codex_said("m1", "Something.", "final_answer");
    let prompt = format!("<hook_prompt hook_run_id=\"h1\">{handed}</hook_prompt>");
    t.row("response_item", &message("user", &prompt));
    t.codex_said("m2", "All green.", "final_answer");
    assert_eq!(
        t.read().answer_to(MESSAGE, START).unwrap().text,
        "All green."
    );
}

impl Conversation {
    fn ask(&self, query: &Query) -> Page {
        self.page(query).unwrap()
    }

    fn since_cursor(&self, page: &Page) -> Page {
        self.ask(&Query {
            since: page.cursor.clone(),
            ..Query::default()
        })
    }
}

fn ids(page: &Page) -> Vec<&str> {
    page.entries.iter().map(|entry| entry.id.as_str()).collect()
}

#[test]
fn a_cursor_tells_only_what_changed_since() {
    let mut t = Transcript::new("cursor");
    t.asked("go");
    t.calls("c1", "Bash", &json!({"command": "ls"}));
    let mut read = t.read();
    let first = read.ask(&Query::default());
    assert!(first.fresh && !first.older);
    assert_eq!(ids(&first), ["l0", "c1"]);
    assert_eq!(ids(&read.since_cursor(&first)), [""; 0]);

    t.result("c1", "src", json!({}));
    let said = t.said("Done.", "end_turn");
    let whole = std::fs::metadata(&t.path).unwrap().len();
    let before = read.read;
    read.refresh().unwrap();
    assert!(before < read.read && read.read == whole);
    let next = read.since_cursor(&first);
    assert!(!next.fresh);
    assert_eq!(ids(&next), ["c1", said.as_str()], "the call changed");
    assert_eq!(next.answer.as_ref().unwrap().text, "Done.");

    // Another reader, as after a restart of the server.
    assert_eq!(t.read().since_cursor(&first), next);
}

#[test]
fn a_cursor_that_is_too_old_or_not_ours_begins_anew() {
    let mut t = Transcript::new("cursor-old");
    t.asked("one");
    let limits = Limits {
        entries: 2,
        ..Limits::LIST
    };
    let mut read = t.read_with(limits);
    let first = read.ask(&Query::default());
    t.asked("two");
    t.asked("three");
    read.refresh().unwrap();
    // "one" is not held any more, but this cursor had seen it.
    assert_eq!(ids(&read.since_cursor(&first)), ["l1", "l2"]);
    t.asked("four");
    read.refresh().unwrap();
    let anew = read.since_cursor(&first);
    assert!(anew.fresh && anew.older);
    assert_eq!(ids(&anew), ["l2", "l3"]);

    // Another file in its place.
    let other = Transcript::new("cursor-other");
    // Longer than the first, so that its length does not tell.
    let text = "new ".repeat(1000);
    other.write(&json!({"type": "user", "uuid": "x", "message": {"content": text}}).to_string());
    std::fs::rename(&other.path, &t.path).unwrap();
    read.refresh().unwrap();
    let replaced = read.since_cursor(&anew);
    assert!(replaced.fresh && replaced.id != anew.id);
    assert_eq!(ids(&replaced), ["x"]);
}

#[test]
fn a_change_to_what_is_not_held_makes_cursors_begin_anew() {
    let mut t = Transcript::new("cursor-missed");
    t.calls("c1", "Bash", &json!({"command": "ls"}));
    t.asked("one");
    t.asked("two");
    let limits = Limits {
        entries: 2,
        ..Limits::LIST
    };
    let mut read = t.read_with(limits);
    let first = read.ask(&Query::default());
    assert_eq!(ids(&first), ["l1", "l2"]);
    // Whoever has the call from an earlier look still sees it running.
    t.result("c1", "src", json!({}));
    read.refresh().unwrap();
    assert!(read.since_cursor(&first).fresh);
}

#[test]
fn entries_of_one_line_are_not_parted_by_a_page() {
    let mut t = Transcript::new("pages-line");
    t.asked("go");
    let mut read = t.read();
    let first = read.ask(&Query::default());
    let words = |text: &str| json!({"type": "text", "text": text});
    t.line(json!({"type": "assistant", "message": {"content": [words("a"), words("b")]}}));
    t.said("c", "end_turn");
    read.refresh().unwrap();
    let page = read.ask(&Query {
        since: first.cursor,
        limit: Some(1),
        ..Query::default()
    });
    assert!(page.more);
    assert_eq!(ids(&page), ["l1", "l1#1"]);
    assert_eq!(ids(&read.since_cursor(&page)), ["l2"]);
}

#[test]
fn news_is_what_the_last_page_did_not_have() {
    let mut t = Transcript::new("news");
    t.asked("go");
    let mut read = t.read();
    let shown = |page: Page| Shown {
        source: Source::Transcript,
        page,
        ..Shown::default()
    };
    let first = shown(read.ask(&Query::default()));
    assert!(first.is_news(None) && first.begins_anew(None));
    let same = shown(read.since_cursor(&first.page));
    assert!(!same.is_news(Some(&first)));
    // A call changes neither the turn nor the answer.
    t.calls("c1", "Bash", &json!({"command": "ls"}));
    read.refresh().unwrap();
    let next = shown(read.since_cursor(&same.page));
    assert!(next.is_news(Some(&same)) && !next.begins_anew(Some(&same)));
}

#[test]
fn more_than_a_page_comes_in_several() {
    let mut t = Transcript::new("pages");
    t.asked("0");
    let mut read = t.read();
    let mut page = read.ask(&Query::default());
    for n in 1..6 {
        t.asked(&n.to_string());
    }
    read.refresh().unwrap();
    let mut told = Vec::new();
    loop {
        page = read.ask(&Query {
            since: page.cursor.clone(),
            limit: Some(2),
            ..Query::default()
        });
        told.push(ids(&page).join(" "));
        if !page.more {
            break;
        }
    }
    assert_eq!(told, ["l1 l2", "l3 l4", "l5"]);
}

#[test]
fn older_entries_are_read_from_the_file() {
    let mut t = Transcript::new("older");
    t.asked("0");
    t.calls("c1", "Bash", &json!({"command": "sleep 9"}));
    t.said("Meanwhile.", "end_turn");
    t.asked("3");
    // The call ends after what is asked for.
    t.result("c1", "slept", json!({}));
    let limits = Limits {
        entries: 1,
        ..Limits::LIST
    };
    let read = t.read_with(limits);
    let latest = read.ask(&Query::default());
    assert!(latest.older);
    let older = |before: u64, limit: usize| {
        read.ask(&Query {
            before: Some(before),
            limit: Some(limit),
            ..Query::default()
        })
    };
    let page = older(latest.entries[0].order, 2);
    assert_eq!(ids(&page), ["c1", "l2"]);
    assert!(page.older && page.cursor.is_none());
    let What::Call(call) = &page.entries[0].what else {
        panic!("not a call");
    };
    assert_eq!(
        (call.state, call.result.as_str()),
        (CallState::Done, "slept")
    );
    let first = older(page.entries[0].order, 2);
    assert_eq!((ids(&first), first.older), (vec!["l0"], false));
}

#[test]
fn a_cut_entry_is_to_be_had_whole() {
    let mut t = Transcript::new("whole");
    t.asked("go");
    t.calls("c1", "Bash", &json!({"command": "ls"}));
    t.said("Meanwhile.", "tool_use");
    let long = "x".repeat(5000);
    t.result("c1", &long, json!({}));
    let read = t.read_with(Limits::LIST);
    let listed = &read.ask(&Query::default()).entries[1];
    assert_eq!(listed.cut, 5000 - Limits::LIST.result);
    let whole = |order: u64| {
        read.page(&Query {
            entry: Some(order),
            ..Query::default()
        })
    };
    let page = whole(listed.order).unwrap();
    let What::Call(call) = &page.entries[0].what else {
        panic!("not a call");
    };
    assert_eq!((page.entries.len(), call.result.len()), (1, long.len()));
    assert_eq!(
        (page.entries[0].cut, page.entries[0].turn.as_str()),
        (0, "l0")
    );
    assert!(whole(read.read).is_err(), "nothing there");
}

/// The first prompt follows no line: going back to it takes everything back.
#[test]
fn going_back_to_the_first_prompt_takes_everything_back() {
    let mut t = Transcript::new("first");
    t.asked("first");
    t.said("One.", "end_turn");
    t.latest.clear();
    t.asked("another first");
    assert_eq!(t.read().words(), ["another first"]);
}

#[test]
fn older_pages_leave_out_what_was_taken_back() {
    let mut t = Transcript::new("older-gone");
    t.asked("first");
    let kept = t.said("One.", "end_turn");
    t.asked("second");
    t.said("Two.", "end_turn");
    t.latest = kept;
    t.asked("another second");
    let read = t.read_with(Limits::LIST);
    assert_eq!(ids(&read.ask(&Query::default())), ["l0", "l1", "l4"]);
    let latest = read.ask(&Query {
        limit: Some(1),
        ..Query::default()
    });
    let older = read.ask(&Query {
        before: Some(latest.entries[0].order),
        ..Query::default()
    });
    assert_eq!(ids(&older), ["l0", "l1"]);
}

/// Where reading began in the middle, a prompt can go back to before that.
#[test]
fn going_back_to_before_what_was_read_takes_all_of_it_back() {
    let mut t = Transcript::new("before-tail");
    let first = t.asked("first");
    t.said("One.", "end_turn");
    let begins = std::fs::metadata(&t.path).unwrap().len();
    t.asked("second");
    t.said("Two.", "end_turn");
    let end = std::fs::metadata(&t.path).unwrap().len();
    let mut read = {
        let file = open(&t.path).unwrap();
        Conversation::tail(&t.path, &file, end - begins, Limits::LIST).unwrap()
    };
    let latest = read.ask(&Query::default());
    assert_eq!(ids(&latest), ["l2", "l3"]);
    t.latest = first;
    t.asked("another second");
    read.refresh().unwrap();
    // The first answer went too, and is not held: begin anew.
    let next = read.ask(&Query {
        since: latest.cursor,
        ..Query::default()
    });
    assert!(next.fresh);
    assert_eq!(ids(&next), ["l4"]);
}

/// Read from its beginning on, a line that is not known is of a kind passed
/// over: the prompt after it goes on.
#[test]
fn a_prompt_after_a_line_of_an_unread_kind_takes_nothing_back() {
    let mut t = Transcript::new("unread-kind");
    t.asked("first");
    t.line(json!({"type": "assistant", "message": {"content": []}}));
    t.latest = "of-a-new-kind".into();
    t.asked("second");
    assert_eq!(t.read().words(), ["first", "second"]);
}

/// Claude Code sums up in between: that line follows none, and is no prompt.
#[test]
fn a_summary_takes_nothing_back_but_can_be_gone_back_over() {
    let mut t = Transcript::new("summed-up");
    let first = t.asked("first");
    let said = t.said("One.", "end_turn");
    let boundary = json!({"type": "system", "subtype": "compact_boundary",
        "parentUuid": false, "logicalParentUuid": said});
    t.line(boundary);
    t.line(json!({"type": "user", "isCompactSummary": true, "message": {"content": "Sum."}}));
    t.asked("second");
    t.said("Two.", "end_turn");
    assert_eq!(t.read().words(), ["first", "One.", "second", "Two."]);
    t.latest = first;
    t.asked("another second");
    assert_eq!(t.read().words(), ["first", "another second"]);
}

#[test]
fn a_codex_transcript_that_was_empty_at_first_is_read() {
    let mut t = Transcript::new("empty");
    let mut read = Conversation::latest(&t.path).unwrap();
    t.row("session_meta", &json!({"id": "x"}));
    t.codex_asked("u1", "go");
    t.codex_said("m1", "Went.", "final_answer");
    read.refresh().unwrap();
    assert_eq!(read.words(), ["go", "Went."]);
}

#[test]
fn a_call_that_never_ended_does_not_hide_older_entries() {
    let mut t = Transcript::new("orphan");
    t.asked("first");
    t.said("One.", "end_turn");
    t.calls("lost", "Bash", &json!({"command": "x"}));
    let second = t.asked("second");
    for n in 0..1100 {
        t.said(&format!("line {n}"), "tool_use");
    }
    let read = t.read_with(Limits::LIST);
    let order = {
        let file = open(&t.path).unwrap();
        let all = Conversation::tail(&t.path, &file, u64::MAX, Limits::WORDS).unwrap();
        all.held.entry(&second).unwrap().order
    };
    let older = read.ask(&Query {
        before: Some(order),
        ..Query::default()
    });
    assert_eq!(ids(&older), ["l0", "l1", "lost"]);
}

#[test]
fn a_transcript_rewritten_in_place_is_read_anew() {
    let mut t = Transcript::new("in-place");
    t.asked("old");
    let mut read = Conversation::latest(&t.path).unwrap();
    let seen = read.ask(&Query::default()).cursor;
    std::fs::write(&t.path, "").unwrap();
    t.lines = 10;
    t.latest.clear();
    t.asked("new one, and longer than the old one was");
    t.asked("new two");
    read.refresh().unwrap();
    let words = read.words();
    assert_eq!(
        words,
        ["new one, and longer than the old one was", "new two"]
    );
    let next = read.ask(&Query {
        since: seen,
        ..Query::default()
    });
    assert!(next.fresh, "a cursor of what stood there before");
}

#[test]
fn the_users_own_words_about_imkr_stay_the_users() {
    let asks = "Where does this come from: \"Messages came in for you through imkr\"?\n\nLook.";
    let pastes = "Messages came in for you through imkr\n\n[imkr message from a:b/0] is what I saw";
    for (n, words) in [asks, pastes].into_iter().enumerate() {
        let mut t = Transcript::new(&format!("quote-{n}"));
        t.asked(words);
        let read = t.read();
        let What::Prompt { by, text, .. } = &read.entries()[0].what else {
            panic!("not a prompt");
        };
        assert_eq!((*by, text.as_str()), (By::User, words));
    }
}

#[test]
fn what_codex_says_about_imkr_is_no_prompt() {
    let mut t = Transcript::codex("codex-quote");
    t.codex_asked("u1", "go");
    t.row("response_item", &json!({"type": "message", "role": "assistant", "content": [
        {"type": "output_text", "text": "It prints: Messages came in for you through imkr.\n\nThat is all."}]}));
    assert_eq!(t.read().words(), ["go"]);
}

#[test]
fn a_page_fits_a_frame_however_many_files_a_call_changed() {
    let mut t = Transcript::new("files");
    t.asked("go");
    let files: Vec<Value> = (0..30_000)
        .map(|n| json!({"filePath": format!("/w/{n}/{}", "d".repeat(150)),
            "hunks": [{"oldStart": 1, "oldLines": 0, "newStart": 1, "newLines": 1, "lines": ["+"]}]}))
        .collect();
    for n in 0..4 {
        let id = format!("c{n}");
        t.calls(&id, "Bash", &json!({"command": "x"}));
        t.result(
            &id,
            "ok",
            json!({"toolUseResult": {"bashEditDiff": {"files": files}}}),
        );
    }
    let page = t.read_with(Limits::LIST).ask(&Query::default());
    let size = serde_json::to_vec(&page).unwrap().len();
    assert!(size < 16 * 1024 * 1024, "{size}");
    // What is left out is counted, and a path has an end too.
    assert!(page.entries[1].cut > 1024 * 1024);
    let patch = json!([{"lines": ["+"]}]);
    t.calls("far", "Edit", &json!({}));
    let known = json!({"filePath": "d/".repeat(10_000), "structuredPatch": patch});
    t.result("far", "ok", json!({"toolUseResult": known}));
    let read = t.read_with(Limits::LIST);
    let calls = read.calls();
    assert_eq!(calls[0].files.len(), Limits::LIST.files);
    assert_eq!(calls[4].files[0].path.len(), 4096);
}

#[test]
fn a_long_answer_is_whole_or_says_what_is_missing() {
    let mut t = Transcript::new("answer");
    t.asked("go");
    t.said(&"x".repeat(40_000), "end_turn");
    let answer = t
        .read_with(Limits::LIST)
        .ask(&Query::default())
        .answer
        .unwrap();
    assert_eq!((answer.text.len(), answer.cut), (40_000, 0));
    let more = "y".repeat(300 * 1024);
    t.said(&more, "end_turn");
    let answer = t.read_with(Limits::LIST).ask(&Query::default()).answer;
    let answer = answer.unwrap();
    let whole = 40_000 + "\n\n".len() + more.len();
    assert!(answer.cut > 0);
    assert_eq!(answer.text.len() + answer.cut, whole);
}

#[test]
fn what_a_newer_imkr_tells_does_not_break_the_page() {
    let shown = json!({"pane": 1, "source": "transcript", "id": "a", "entries": [
        {"id": "x", "order": 1, "rev": 2, "at": 0, "kind": "brand-new", "text": "t"},
        {"id": "y", "order": 2, "rev": 3, "at": 0, "kind": "prompt", "by": "a-phone", "text": "t"},
        {"id": "z", "order": 3, "rev": 4, "at": 0, "kind": "call", "tool": "t", "state": "paused"},
        {"id": "n", "order": 4, "rev": 5, "at": 0, "kind": "note", "note": "new"}],
        "turn": {"id": "y", "state": "paused", "began": 0},
        "asks": {"kind": "a-sum", "tool": "t"}});
    let shown: Shown = serde_json::from_value(shown).unwrap();
    assert_eq!(shown.page.entries[0].what, What::Unknown);
    assert_eq!(ids(&shown.page), ["x", "y", "z", "n"]);
    let shown: Shown = serde_json::from_value(json!({"source": "elsewhere"})).unwrap();
    assert_eq!(shown.source, Source::Unknown);
}

/// Model and context stand with the last answer: of a long transcript only
/// the end is read for them.
#[test]
fn model_and_context_are_read_from_the_end_of_a_long_transcript() {
    let mut t = Transcript::new("long-meta");
    let answered = |model: &str, tokens: u64, text: &str| {
        json!({"type": "assistant", "message": {"model": model, "stop_reason": "end_turn",
            "usage": {"input_tokens": tokens}, "content": [{"type": "text", "text": text}]}})
    };
    t.asked("first");
    t.line(answered(
        "claude-haiku-5-5",
        7,
        &"x".repeat(3 * 1024 * 1024),
    ));
    t.asked("second");
    let begins = std::fs::metadata(&t.path).unwrap().len();
    t.line(answered("claude-opus-5-5", 42_000, "Done."));
    let read = Conversation::latest(&t.path).unwrap();
    let meta = read.meta.as_ref().unwrap();
    assert_eq!(
        (meta.model.as_str(), meta.context),
        ("claude-opus-5-5", 42_000)
    );
    assert!(
        read.held.from > 0 && read.held.from < begins,
        "not the end alone"
    );
    assert_eq!(read.words(), ["second", "Done."]);
}

/// Whoever names another user's file through a hook gets nothing of it.
#[test]
fn a_file_of_another_user_is_not_read() {
    let path = Path::new("/etc/hosts");
    if crate::protocol::is_own(&std::fs::metadata(path).unwrap()) {
        return; // run as root, as in a container
    }
    let error = Conversation::open(path).unwrap_err().to_string();
    assert!(error.ends_with("belongs to another user"), "{error}");
}

/// Its own words stay its own, also when they begin as imkr's hook does.
#[test]
fn what_codex_says_in_the_words_of_the_hook_is_no_prompt() {
    let mut t = Transcript::codex("codex-hook-words");
    t.codex_asked("u1", "go");
    t.row("response_item", &json!({"type": "message", "role": "assistant", "content": [
        {"type": "output_text", "text": "Messages came in for you through imkr:\n\n[imkr message from a:b/0] x"}]}));
    assert_eq!(t.read().words(), ["go"]);
}

/// What delivered the message left its control characters out.
#[test]
fn an_answer_is_found_to_a_message_with_control_characters() {
    let mut t = Transcript::new("answer-steers");
    t.asked("[imkr message from box:b/0] go[201~ on");
    t.said("Gone on.", "end_turn");
    let sent = "[imkr message from box:b/0] go\u{1b}[201~\u{3} on";
    let answer = t.read().answer_to(sent, START);
    assert_eq!(answer.unwrap().text, "Gone on.");
}

#[test]
fn the_names_a_call_brings_have_an_end() {
    let long = "n".repeat(10_000);
    let mut t = Transcript::new("names");
    t.asked("go");
    t.calls("c1", &long, &json!({}));
    let known = json!({"backgroundTaskId": long, "agentId": long});
    t.result("c1", "ok", json!({"toolUseResult": known}));
    let read = t.read();
    let call = read.calls()[0];
    let lengths = [&call.tool, call.job.as_ref().unwrap()].map(String::len);
    assert_eq!(lengths, [200, 200]);
    assert_eq!(call.subagent.as_ref().unwrap().len(), 200);
}

/// Read from its first line on, but more entries came than are held.
#[test]
fn going_back_to_a_line_no_longer_held_takes_the_rest_back() {
    let mut t = Transcript::new("back-to-dropped");
    t.asked("first");
    let early = t.said("early answer", "end_turn");
    for n in 0..1200 {
        t.said(&format!("later {n}"), "end_turn");
    }
    t.line(
        json!({"type": "user", "origin": {"kind": "human"}, "parentUuid": early,
        "message": {"content": "back"}}),
    );
    let read = Conversation::latest(&t.path).unwrap();
    let words = read.words();
    assert_eq!(words, ["back"], "{} still count", words.len());
}

/// The same when it is the lines that became too many, not the entries.
#[test]
fn going_back_past_the_lines_remembered_takes_all_of_it_back() {
    let mut held = Held::new(Limits::LIST, 0);
    let mut before = String::new();
    for n in 0..=10_000 {
        held.at_row(n, n + 1);
        let id = format!("line-{n}");
        held.remember_line(&id, &before);
        before = id;
    }
    held.note("note".into(), 0, NoteKind::Command, "ran".into());
    held.follows("line-0");
    assert!(held.kept()[0].entry.gone);
}

/// What came before the line gone back to is still to be had.
#[test]
fn an_older_page_after_going_far_back_has_what_still_counts() {
    for padding in [0, 3000] {
        let mut t = Transcript::new(&format!("far-back-{padding}"));
        t.asked("first");
        let early = t.said("early answer", "end_turn");
        for n in 0..1200 {
            t.said(&format!("later {n} {}", "x".repeat(padding)), "end_turn");
        }
        let back = t.line(
            json!({"type": "user", "origin": {"kind": "human"}, "parentUuid": early,
            "message": {"content": "back"}}),
        );
        let read = Conversation::latest(&t.path).unwrap();
        let order = read.held.entry(&back).unwrap().order;
        let page = read.ask(&Query {
            before: Some(order),
            ..Query::default()
        });
        assert_eq!(
            page.entries.len(),
            2,
            "padding {padding}: older {}",
            page.older
        );
    }
}

/// Every part of a page is within its limit, also the answer: one can have
/// been closed by many texts.
#[test]
fn a_page_fits_a_frame_however_long_its_answer() {
    let mut t = Transcript::new("long-closing");
    t.asked("go");
    for _ in 0..15 {
        t.said(&format!("a{}", "\u{1}".repeat(255 * 1024)), "end_turn");
    }
    let page = t.read_with(Limits::LIST).ask(&Query::default());
    let size = serde_json::to_vec(&page).unwrap().len();
    assert!(size < crate::protocol::MAX_FRAME, "{size}");
    let answer = page.answer.unwrap();
    assert_eq!(answer.text.len(), Limits::LIST.words);
    let all = 15 * (1 + 255 * 1024) + 14 * "\n\n".len();
    assert_eq!(answer.text.len() + answer.cut, all);
}

/// More lines were gone back over than are remembered. The line gone back to
/// is the very last before the first page, and comes after the second one.
#[test]
fn older_pages_end_when_more_was_taken_back_than_is_remembered() {
    let mut t = Transcript::new("far-back-lines");
    t.asked("first");
    let early = t.said("early answer", "end_turn");
    for n in 0..10_050 {
        t.said(&format!("later {n}"), "end_turn");
    }
    let back = t.line(
        json!({"type": "user", "origin": {"kind": "human"}, "parentUuid": early,
        "message": {"content": "back"}}),
    );
    let read = Conversation::latest(&t.path).unwrap();
    let order = read.held.entry(&back).unwrap().order;
    let (told, pages) = std::sync::mpsc::channel();
    // On a thread of its own: it once read on for ever.
    std::thread::spawn(move || {
        let page = |before: u64| {
            read.ask(&Query {
                before: Some(before),
                ..Query::default()
            })
        };
        let first = page(order);
        let second = first.entries.last().map(|entry| page(entry.order));
        told.send([first.entries, second.unwrap_or_default().entries])
    });
    let pages = pages
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("still reading");
    assert_eq!(pages.map(|entries| entries.len()), [2, 1]);
}
