//! Whether Claude Code took the answer a hook gave it for the user.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

use serde_json::Value;

use super::asks::Asks;

/// How far before the answer the call it is for is looked for, in bytes.
const BEFORE: u64 = 256 * 1024;

/// What was decided about `asks` by the hook's answer, and by nothing else, as
/// the transcript at `path` tells it after its first `from` bytes. Measured
/// with Claude Code 2.1.357: it notes `hook_permission_decision` when it took
/// the hook's answer, and nothing when the user answered in the terminal.
/// `None` while it does not say.
pub fn taken(path: &Path, from: u64, asks: &Asks) -> io::Result<Option<bool>> {
    let mut file = File::open(path)?;
    let mut at = from.saturating_sub(BEFORE);
    file.seek(SeekFrom::Start(at))?;
    let mut lines = BufReader::new(file);
    let mut calls = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = lines.read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(None);
        }
        let begins = at;
        at += read as u64;
        // One that is cut, at either end, is no JSON.
        let Ok(entry) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let content = entry["message"]["content"].as_array();
        let uses = content
            .into_iter()
            .flatten()
            .filter(|c| c["type"] == "tool_use");
        calls.extend(
            uses.filter(|call| is_for(call, asks))
                .map(|call| call["id"].clone()),
        );
        let noted = &entry["attachment"];
        if begins >= from
            && noted["type"] == "hook_permission_decision"
            && noted["hookEvent"] == "PermissionRequest"
            && calls.contains(&noted["toolUseID"])
        {
            match noted["decision"].as_str() {
                Some("allow") => return Ok(Some(true)),
                Some("deny") => return Ok(Some(false)),
                _ => {}
            }
        }
    }
}

/// Whether the tool call `call` is the one `asks` is about.
fn is_for(call: &Value, asks: &Asks) -> bool {
    let hook = serde_json::json!({
        "hook_event_name": "PermissionRequest",
        "tool_name": call["name"],
        "tool_input": call["input"],
    });
    Asks::of_hook(&hook).is_some_and(|asked| asked.uses_the_same(asks))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(id: &str, command: &str) -> String {
        json!({ "type": "assistant", "message": { "content": [
            { "type": "text", "text": "hook_permission_decision" },
            { "type": "tool_use", "id": id, "name": "Bash",
              "input": { "command": command, "description": "probe" } }] } })
        .to_string()
    }

    /// As Claude Code 2.1.357 writes it.
    fn decided(id: &str, decision: &str) -> String {
        json!({ "type": "attachment", "attachment": { "type": "hook_permission_decision",
            "decision": decision, "toolUseID": id, "hookEvent": "PermissionRequest" } })
        .to_string()
    }

    #[test]
    fn only_its_own_note_after_the_answer_proves_that_it_was_taken() {
        let path = crate::testdir::root().join(format!("imkr-taken-{}", std::process::id()));
        let asks = Asks {
            tool: "Bash".into(),
            input: "touch a".into(),
            command_at: Some(0),
            ..Asks::default()
        };
        // The same command was allowed before, and is asked for again.
        let before = [
            call("t0", "touch a"),
            decided("t0", "allow"),
            call("t1", "touch a"),
        ];
        let before = before.join("\n") + "\n";
        let after = |lines: &[String]| {
            std::fs::write(&path, format!("{before}{}", lines.join("\n"))).unwrap();
            taken(&path, before.len() as u64, &asks).unwrap()
        };
        let other = [call("t2", "touch b"), decided("t2", "allow")];
        assert_eq!(after(&[]), None);
        assert_eq!(after(&other), None, "another command");
        assert_eq!(after(&[decided("t1", "allow")]), Some(true));
        assert_eq!(after(&[decided("t1", "deny")]), Some(false));
        assert_eq!(after(&[decided("t1", "ask")]), None);
        assert_eq!(
            after(&[decided("t1", "allow")[..40].to_owned()]),
            None,
            "half"
        );
        std::fs::remove_file(&path).unwrap();
        assert!(taken(&path, 0, &asks).is_err());
    }
}
