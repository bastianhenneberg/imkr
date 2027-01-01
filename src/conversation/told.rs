//! What an agent was told, taken apart: who wrote it, and the words.

use super::model::{By, What};

/// How a message begins that `imkr msg` delivered.
const MESSAGE: &str = "[imkr message from ";
/// What follows the sender where it can be answered.
const ANSWER: &str = ", answer with";
/// What of a header names the pane it was typed into (`for_pane`).
const FOR_PANE: &str = " for pane ";
/// What imkr's hooks put before the messages they hand over (`cli::status`).
pub const HANDED: &str = "Messages came in for you through imkr";
/// What Claude Code puts before the words of a `Stop` hook.
pub const STOP_HOOK: &str = "Stop hook feedback:";

/// One message an agent was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub by: By,
    pub address: Option<String>,
    pub text: String,
}

impl Told {
    fn new(by: By, text: &str) -> Self {
        Self {
            by,
            address: None,
            text: text.trim().to_owned(),
        }
    }

    /// Whether a prompt from `address` with the words `text` is this
    /// message, however the way there broke its lines.
    pub fn is(&self, address: Option<&str>, text: &str) -> bool {
        self.address.as_deref() == address
            && self.text.split_whitespace().eq(text.split_whitespace())
    }

    pub fn prompt(self, images: usize, queued: bool) -> What {
        What::Prompt {
            by: self.by,
            address: self.address,
            text: self.text,
            images,
            queued,
        }
    }
}

/// The messages in `text`, which came to the agent from `by`: imkr puts a
/// header before what others wrote, and its hooks may hand over several at
/// once. What a user types is one, whatever it quotes.
pub fn messages(text: &str, by: By) -> Vec<Told> {
    let text = text.trim();
    if matches!(by, By::Harness | By::Imkr)
        && let Some(handed) = handed(text)
    {
        return starts(handed)
            .map(|message| message_of(message, By::Imkr))
            .collect();
    }
    vec![message_of(text, by)]
}

/// The messages imkr's hook handed over in `text`, which begins with its
/// sentence, or with Claude Code's own for what a hook says.
fn handed(text: &str) -> Option<&str> {
    let text = text.strip_prefix(STOP_HOOK).unwrap_or(text).trim_start();
    let (_, messages) = text.strip_prefix(HANDED)?.split_once("\n\n")?;
    Some(messages)
}

/// The parts of `handed`, each from imkr's header to the next one.
fn starts(handed: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(handed);
    std::iter::from_fn(move || {
        let text = rest?;
        // Two line breaks also part the paragraphs of a message.
        let next = text
            .match_indices("\n\n[imkr")
            .map(|(at, _)| at)
            .find(|at| *at > 0);
        let (message, after) = next.map_or((text, None), |at| {
            (&text[..at], Some(text[at..].trim_start()))
        });
        rest = after;
        Some(message)
    })
}

/// The message `text` with the pane `place` (`SESSION/PANE`) named in its
/// header: the same message typed into two panes is not the same prompt then.
/// Without a header it stays as it is.
pub fn for_pane(text: &str, place: &str) -> String {
    let Some(header) = text
        .strip_prefix(MESSAGE)
        .and_then(|rest| rest.split_once(']'))
        .map(|(header, _)| header)
        .filter(|header| !header.contains(FOR_PANE))
    else {
        return text.to_owned();
    };
    let from = header.split(ANSWER).next().unwrap_or(header);
    let (before, after) = text.split_at(MESSAGE.len() + from.len());
    format!("{before}{FOR_PANE}{place}{after}")
}

/// A single message, its header taken off.
fn message_of(text: &str, by: By) -> Told {
    let text = text.trim();
    if text.starts_with("[imkr] ") {
        return Told::new(By::Imkr, text);
    }
    let Some((header, words)) = text
        .strip_prefix(MESSAGE)
        .and_then(|rest| rest.split_once("] "))
    else {
        return Told::new(by, text);
    };
    let from = header.split(ANSWER).next().unwrap_or(header);
    let from = from.split(FOR_PANE).next().unwrap_or(from);
    if from.starts_with("the user ") {
        return Told::new(By::User, words);
    }
    Told {
        address: Some(from.to_owned()),
        ..Told::new(By::Agent, words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_tells_who_wrote() {
        let typed = "[imkr message from claude@box:bee/0, answer with: imkr msg \
                     claude@box:bee/0 <text>] the tests pass";
        assert_eq!(
            messages(typed, By::User),
            [Told {
                by: By::Agent,
                address: Some("claude@box:bee/0".into()),
                text: "the tests pass".into(),
            }]
        );
        let phone = "[imkr message from the user on pixel] go on";
        assert_eq!(messages(phone, By::User), [Told::new(By::User, "go on")]);
        let own = "[imkr] bee a (box:a/0) is done";
        assert_eq!(messages(own, By::User), [Told::new(By::Imkr, own)]);
    }

    #[test]
    fn the_pane_a_message_is_for_changes_nothing_else() {
        for text in [
            "[imkr message from claude@box:bee/0, answer with: imkr msg claude@box:bee/0 <text>] stop",
            "[imkr message from the user on pixel] stop, please",
        ] {
            let there = for_pane(text, "one/1");
            assert!(there.contains(" for pane one/1"), "{there}");
            assert_ne!(there, for_pane(text, "one/2"));
            assert_eq!(for_pane(&there, "one/1"), there);
            assert_eq!(messages(&there, By::User), messages(text, By::User));
        }
        assert_eq!(for_pane("a note of mine", "one/1"), "a note of mine");
    }

    #[test]
    fn messages_handed_over_together_are_told_apart() {
        let handed = "Stop hook feedback:\nMessages came in for you through imkr while you \
                      worked. Work on them now and answer as each one says:\n\n\
                      [imkr message from a:x/0] one\n\nstill one\n\n\
                      [imkr message from b:y/1] two";
        let found = messages(handed, By::Harness);
        let texts: Vec<&str> = found.iter().map(|told| told.text.as_str()).collect();
        assert_eq!(texts, ["one\n\nstill one", "two"]);
        assert_eq!(found[1].address.as_deref(), Some("b:y/1"));
    }
}
