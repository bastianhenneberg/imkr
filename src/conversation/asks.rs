//! What an agent waits for the user to say, as its hook tells it: only
//! there is it known for sure while the agent waits.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::Call;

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

        let plan = json!({"plan": "p".repeat(9000)});
        let asks = hook("PreToolUse", "ExitPlanMode", plan).unwrap();
        assert_eq!((asks.kind, asks.input.len()), (AskKind::Plan, TEXT));
    }
}
