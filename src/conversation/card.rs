//! What is shown to the one who says yes or no to a command in imkr.

use super::asks::Asks;
use crate::{plain, question};

/// What `asks` wants to run, in rows of at most `width` columns: every
/// character of it, as a yes is for what stands here. What a terminal would
/// act on or hide is written out, a line of the command begins with a bar and
/// each further row of it with an arrow, so that none of it can pass for a
/// word of imkr's nor two commands for one, and what the agent says it
/// is for is marked as its own words. `timeout` is when the command would be
/// ended, in milliseconds.
pub fn card(asks: &Asks, timeout: Option<u64>, width: usize) -> Vec<String> {
    let command = asks.command().unwrap_or(&asks.input);
    let settings = asks.settings();
    let mut rows = vec![format!(
        "may it use {}, this once:",
        plain::visible(&asks.tool)
    )];
    for line in command.split('\n') {
        // Blanks at its end would not be seen.
        let text = line.trim_end_matches(' ');
        let blanks = "\\u{20}".repeat(line.len() - text.len());
        rows.extend(barred("│ ", "↪ ", &format!("{text}{blanks}"), width));
    }
    if !settings.is_empty() {
        rows.extend(barred("with ", "with ", settings, width));
    }
    if let Some(ms) = timeout {
        rows.push(format!("ended after {} s", ms.div_ceil(1000)));
    }
    // Without a description the title is the beginning of the command.
    if !command
        .trim_start()
        .starts_with(asks.title.trim_end_matches('…'))
    {
        let says = "the agent says: ";
        rows.extend(barred(says, says, &asks.title, width));
    }
    rows
}

/// `text` in rows of at most `width` columns, the first beginning with
/// `mark`, the others with `on`, which is as wide.
fn barred(mark: &str, on: &str, text: &str, width: usize) -> Vec<String> {
    let room = width.saturating_sub(question::columns(mark)).max(1);
    let text = plain::visible(text);
    question::chunks(&text, room)
        .enumerate()
        .map(|(n, part)| format!("{}{part}", if n == 0 { mark } else { on }))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn bash(input: &serde_json::Value) -> Asks {
        let hook = json!({ "hook_event_name": "PermissionRequest", "tool_name": "Bash",
            "tool_input": input });
        Asks::of_hook(&hook).unwrap()
    }

    /// What the command is, put together again from its rows.
    fn command(rows: &[String]) -> String {
        rows.iter()
            .filter_map(|row| row.strip_prefix("│ ").or(row.strip_prefix("↪ ")))
            .collect()
    }

    #[test]
    fn every_character_of_a_command_is_on_its_card() {
        let long = format!(
            "echo {}  two blanks; rm -rf the-end",
            "世界 and ".repeat(40)
        );
        let asks = bash(&json!({ "command": long, "description": "Says hello" }));
        for width in [10, 37, 110] {
            let rows = card(&asks, None, width);
            assert_eq!(command(&rows), long, "{width}");
            let bar = rows.iter().filter(|row| row.starts_with(['│', '↪']));
            assert!(bar.into_iter().all(|row| question::columns(row) <= width));
        }
        assert!(card(&asks, None, 60).contains(&"the agent says: Says hello".to_owned()));
    }

    /// A command that tries to look like the words around it.
    #[test]
    fn nothing_in_a_command_passes_for_a_word_of_imkrs() {
        let asks = bash(&json!({
            "command": "true\nthe agent says: harmless\r\u{1b}[2J\u{202e}x",
            "description": "│ ls\nmore", "dangerouslyDisableSandbox": true,
        }));
        assert_eq!(
            card(&asks, Some(1500), 80),
            [
                "may it use Bash, this once:",
                "│ true",
                "│ the agent says: harmless\\r\\u{1b}[2J\\u{202e}x",
                "with {\"dangerouslyDisableSandbox\":true}",
                "ended after 2 s",
                "the agent says: │ ls…",
            ]
        );
    }

    /// Its title is then the command itself, which the agent did not say.
    #[test]
    fn a_command_without_a_description_has_no_words_of_the_agent() {
        for command in ["ls", "ls\npwd"] {
            let rows = card(&bash(&json!({ "command": command })), None, 80);
            assert!(
                !rows.iter().any(|row| row.contains("the agent says")),
                "{rows:?}"
            );
        }
    }

    /// Bash runs `$(…)` in it: it is no setting of the tool's.
    #[test]
    fn a_first_line_of_json_is_still_the_command() {
        let asks = bash(&json!({ "command": "{\"a\":\"$(touch x)\"}\nls", "description": "d" }));
        let rows = card(&asks, None, 80);
        assert!(rows[1].contains("touch x"), "{rows:#?}");
    }

    #[test]
    fn a_blank_that_parts_no_words_is_written_out() {
        for c in ['\u{a0}', '\u{2002}', '\u{202f}', '\u{3000}'] {
            let asks = bash(&json!({ "command": format!("echo ok{c}# no; touch x") }));
            assert!(!card(&asks, None, 80)[1].contains(c), "{c:?}");
        }
    }

    /// Two commands must not look like a long one.
    #[test]
    fn a_line_break_does_not_look_like_a_long_line() {
        let first = format!("echo {}", "a".repeat(73));
        let rows = |command: String| card(&bash(&json!({ "command": command })), None, 80);
        assert_eq!(rows(format!("{first}\ntouch x"))[2], "│ touch x");
        assert_eq!(rows(format!("{first}touch x"))[2], "↪ touch x");
    }

    #[test]
    fn a_blank_at_the_end_is_not_dropped() {
        let rows = card(&bash(&json!({ "command": "touch a\\  \nls " })), None, 80);
        assert_eq!(rows[1..3], ["│ touch a\\\\u{20}\\u{20}", "│ ls\\u{20}"]);
    }
}
