//! What an agent waits for the user to say, as its hook tells it: only
//! there is it known for sure while the agent waits.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::Call;
use crate::plain;

/// How long a text of a question may be, in characters.
const TEXT: usize = 2000;
/// How many questions there may be, and options to each.
const MOST: usize = 12;

/// An open question of the agent's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Asks {
    pub kind: AskKind,
    /// The tool the agent wants to use.
    pub tool: String,
    /// What for, in a line, and what the tool would be given.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub input: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<Question>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AskKind {
    /// Whether it may use the tool.
    #[default]
    Permission,
    /// Questions with options to choose from.
    Question,
    /// Whether its plan is good.
    Plan,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Question {
    pub text: String,
    /// More than one option can be chosen.
    pub many: bool,
    pub options: Vec<Choice>,
}

/// An option of a question.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
}

impl Asks {
    /// What the hook event `hook` says the agent waits for: a permission, or
    /// a tool that asks by itself.
    pub fn of_hook(hook: &Value) -> Option<Self> {
        if hook["notification_type"] == "elicitation_dialog" {
            // A tool that runs asks by itself: not the question before.
            return Some(Self {
                kind: AskKind::Question,
                title: text(&hook["message"]),
                ..Self::default()
            });
        }
        let (tool, input) = (&hook["tool_name"], &hook["tool_input"]);
        let kind = match tool.as_str()? {
            "AskUserQuestion" => AskKind::Question,
            "ExitPlanMode" => AskKind::Plan,
            _ if hook["hook_event_name"] == "PermissionRequest" => AskKind::Permission,
            _ => return None,
        };
        let call = Call::begun(tool, input);
        let questions = input["questions"].as_array().into_iter().flatten();
        Some(Self {
            kind,
            tool: call.tool,
            title: call.title,
            input: match kind {
                AskKind::Permission => short(&call.input),
                AskKind::Question | AskKind::Unknown => String::new(),
                AskKind::Plan => text(&input["plan"]),
            },
            questions: questions.take(MOST).map(Question::of).collect(),
        })
    }

    /// What it asks in lines for a person, options numbered as the agent
    /// numbers them; at most `most` lines of each text. Nothing in them
    /// steers a terminal or reads as something else than it is.
    pub fn lines(&self, most: usize) -> Vec<String> {
        let first = match self.kind {
            AskKind::Permission => format!("may it use {}: {}", self.tool, self.title),
            AskKind::Plan => "is this plan good:".to_owned(),
            AskKind::Question | AskKind::Unknown => self.title.clone(),
        };
        let first = seen(first.trim_end_matches(": "));
        let mut found: Vec<String> = Some(first).filter(|f| !f.is_empty()).into_iter().collect();
        // A command without a description is its own title.
        if self.input != self.title {
            found.extend(indented(&self.input, most));
        }
        for question in &self.questions {
            found.extend(indented(&question.text, most));
            if question.many {
                found.push("  (more than one can be chosen)".to_owned());
            }
            for (n, option) in question.options.iter().enumerate() {
                let option = format!("  {}. {} {}", n + 1, option.label, option.text);
                found.push(seen(&option));
            }
        }
        found
    }
}

/// The first `most` lines of `text`, indented, and how many follow.
fn indented(text: &str, most: usize) -> Vec<String> {
    let mut lines = text.lines();
    let mut found: Vec<String> = lines
        .by_ref()
        .take(most)
        .map(|line| seen(&format!("  {line}")))
        .collect();
    let left = lines.count();
    if left > 0 {
        found.push(format!("  … {left} more lines"));
    }
    found
}

/// `line` in full view: what a terminal would act on or hide is written
/// out, as a command is allowed by how it reads.
fn seen(line: &str) -> String {
    plain::visible(&line.replace('\t', "    "))
        .trim_end()
        .to_owned()
}

impl Question {
    fn of(question: &Value) -> Self {
        let options = question["options"].as_array().into_iter().flatten();
        Self {
            text: text(&question["question"]),
            many: question["multiSelect"] == true,
            options: options
                .take(MOST)
                .map(|option| Choice {
                    label: text(&option["label"]),
                    text: text(&option["description"]),
                })
                .collect(),
        }
    }
}

fn text(value: &Value) -> String {
    short(value.as_str().unwrap_or_default())
}

fn short(text: &str) -> String {
    text.trim().chars().take(TEXT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_hook_tells_what_the_agent_waits_for() {
        let hook = |event: &str, tool: &str, input: Value| {
            Asks::of_hook(&json!({"hook_event_name": event, "tool_name": tool,
                "tool_input": input}))
        };
        let command = json!({"command": "rm -r build", "description": "Clean up"});
        let asks = hook("PermissionRequest", "Bash", command.clone()).unwrap();
        assert_eq!(asks.kind, AskKind::Permission);
        assert_eq!(
            (asks.title.as_str(), asks.input.as_str()),
            ("Clean up", "rm -r build")
        );
        // Allowed already, it just runs.
        assert_eq!(hook("PreToolUse", "Bash", command), None);

        let input = json!({"questions": [{"question": "Which?", "multiSelect": true,
            "options": [{"label": "A", "description": "the first"}, {"label": "B"}]}]});
        let asks = hook("PreToolUse", "AskUserQuestion", input).unwrap();
        assert_eq!(asks.kind, AskKind::Question);
        let question = &asks.questions[0];
        assert!(question.many && question.text == "Which?");
        assert_eq!(question.options[0].text, "the first");
        assert_eq!(question.options.len(), 2);

        // A tool that runs and asks: named by its message alone.
        let asks = Asks::of_hook(&json!({"hook_event_name": "Notification",
            "notification_type": "elicitation_dialog", "message": "Which city?"}))
        .unwrap();
        assert_eq!(asks.lines(5), ["Which city?"]);
        // Claude Code says a second time that it waits for a permission.
        let again = json!({"hook_event_name": "Notification",
            "notification_type": "permission_prompt", "message": "needs your permission"});
        assert_eq!(Asks::of_hook(&again), None);

        let plan = json!({"plan": "p".repeat(9000)});
        let asks = hook("PreToolUse", "ExitPlanMode", plan).unwrap();
        assert_eq!((asks.kind, asks.input.len()), (AskKind::Plan, TEXT));
    }

    #[test]
    fn a_question_is_told_in_lines() {
        let asks = |kind, title: &str, input: &str| Asks {
            kind,
            tool: "Bash".into(),
            title: title.into(),
            input: input.into(),
            questions: Vec::new(),
        };
        let permission = asks(AskKind::Permission, "Clean up", "rm -r build\ny\nz");
        assert_eq!(
            permission.lines(1),
            [
                "may it use Bash: Clean up",
                "  rm -r build",
                "  … 2 more lines"
            ]
        );
        let bare = asks(AskKind::Permission, "ls", "ls");
        assert_eq!(bare.lines(5), ["may it use Bash: ls"]);

        let question = Asks {
            kind: AskKind::Question,
            questions: vec![Question {
                text: "Which?".into(),
                many: true,
                options: vec![
                    Choice {
                        label: "A".into(),
                        text: "the first".into(),
                    },
                    Choice {
                        label: "B".into(),
                        text: String::new(),
                    },
                ],
            }],
            ..Asks::default()
        };
        assert_eq!(
            question.lines(5),
            [
                "  Which?",
                "  (more than one can be chosen)",
                "  1. A the first",
                "  2. B"
            ]
        );
    }

    /// Allowed by how it reads: an order turned around or a control
    /// character is written out, not obeyed and not dropped.
    #[test]
    fn a_command_cannot_read_as_another_one() {
        let asks = Asks {
            tool: "Bash".into(),
            title: "x\u{1b}[2J".into(),
            input: "echo \u{202e}fr- mr\u{1b}[1A\tx".into(),
            ..Asks::default()
        };
        assert_eq!(
            asks.lines(5),
            [
                "may it use Bash: x\\u{1b}[2J",
                "  echo \\u{202e}fr- mr\\u{1b}[1A    x"
            ]
        );
    }
}
