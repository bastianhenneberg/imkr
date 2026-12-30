//! Conversations from made-up transcripts, in the shape the agents write
//! them.

use serde_json::json;

use super::model::{Call, CallState, Entry, NoteKind, TurnState};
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
        ("ls", "ls\npwd")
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
    let file = open(&t.path).unwrap();
    let read = Conversation::read_from(&t.path, &file, 0, limits).unwrap();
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
    let file = open(&t.path).unwrap();
    let read = Conversation::read_from(&t.path, &file, 0, limits).unwrap();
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
