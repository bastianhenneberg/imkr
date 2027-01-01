//! Which turn of a shared Codex server is a pane's own.
//!
//! Every Codex of one `CODEX_HOME` shares an app-server, and what runs in it
//! — hooks, commands — cannot be told apart by its environment, its
//! directory or the session last seen: a Codex goes on in another session
//! or directory without imkr being told. What does tell is the prompt. It is
//! what stood in this pane's composer when Enter was pressed, or what imkr
//! typed there, and the hook that begins the turn names it (measured at
//! 0.175: word for word, trimmed). From then on the turn's id is the proof.

use serde::{Deserialize, Serialize};

/// How many sent texts are kept that no turn has begun with yet.
const SENT_KEPT: usize = 8;

/// How much longer or shorter than its placeholder says a prompt with a
/// collapsed paste may be: Codex trims it.
const TRIMMED: usize = 8;

/// How long a text may take to begin its turn, in seconds, while its Codex does
/// not work. One that began none by then — another pane sent the same, and
/// neither was believed — must not stand for a prompt that comes later.
const SENT_WITHIN: u64 = 30;

/// A process group in the foreground of a pane: the Codex that did it. Another
/// Codex in the same pane is another group.
type Group = u32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Turn {
    session: String,
    turn: String,
    group: Group,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Sent {
    group: Group,
    text: String,
    /// When, or when its Codex was last at work with this queued, in unix
    /// seconds.
    at: u64,
}

/// What a pane sent to its Codex, and the turn that is its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turns {
    /// Texts sent, oldest first, each proving one turn.
    sent: Vec<Sent>,
    /// The turn its Codex is in, or was in last.
    own: Option<Turn>,
    /// The last Codex here that began a turn: the prompt on its command
    /// line is used up.
    begun: Option<Group>,
}

impl Turns {
    /// `text` went off from the composer of `group`.
    pub fn sent(&mut self, group: Group, text: &str, now: u64) {
        if text.trim().is_empty() {
            return;
        }
        self.sent.push(Sent {
            group,
            text: text.to_owned(),
            at: now,
        });
        if self.sent.len() > SENT_KEPT {
            self.sent.remove(0);
        }
    }

    /// Drops what was sent too long ago. What waits for the turn that runs
    /// (`working`) is not late.
    pub fn expire(&mut self, working: bool, now: u64) {
        for sent in &mut self.sent {
            if working {
                sent.at = now;
            }
        }
        self.sent
            .retain(|sent| now.saturating_sub(sent.at) <= SENT_WITHIN);
    }

    /// Whether `group` sent `prompt` and no turn began with it yet. `given`:
    /// it has it on its command line (`codex PROMPT`).
    pub fn has_sent(&self, group: Group, prompt: &str, given: bool) -> bool {
        (given && self.begun != Some(group))
            || self
                .sent
                .iter()
                .any(|sent| sent.group == group && fits(&sent.text, prompt))
    }

    /// The Codex `group` began `turn` of `session` with `prompt`, or goes on
    /// in it with one.
    pub fn begins(&mut self, group: Group, session: &str, turn: &str, prompt: &str) {
        let used = self
            .sent
            .iter()
            .position(|sent| sent.group == group && fits(&sent.text, prompt));
        // Older ones began no turn: a `/command`, an answer.
        if let Some(used) = used {
            self.sent.drain(..=used);
        }
        self.begun = Some(group);
        self.own = Some(Turn {
            session: session.to_owned(),
            turn: turn.to_owned(),
            group,
        });
    }

    /// Whether the Codex `group` is in one of `sessions` (none given: in any),
    /// in `turn` if given.
    pub fn is_own(&self, group: Group, sessions: &[String], turn: Option<&str>) -> bool {
        self.own.as_ref().is_some_and(|own| {
            own.group == group
                && (sessions.is_empty() || sessions.contains(&own.session))
                && turn.is_none_or(|turn| own.turn == turn)
        })
    }

    /// A turn of `session` begins: another one of it is over, wherever
    /// that one is.
    pub fn another_began(&mut self, session: &str, turn: &str) {
        self.own
            .take_if(|own| own.session == session && own.turn != turn);
    }

    /// Forgets the turn: its Codex may show another session by now. Whether
    /// there was one.
    pub fn left(&mut self) -> bool {
        self.own.take().is_some()
    }

    /// Whether the turn is of another Codex than `group`, the one in front.
    pub fn is_of_another(&self, group: Option<Group>) -> bool {
        self.own
            .as_ref()
            .is_some_and(|own| Some(own.group) != group)
    }
}

/// The text of `bytes` before an Enter in them, `None` without one. An Enter
/// inside of a paste is part of its text.
pub fn before_enter(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let (pasted, rest) = text.rsplit_once("\x1b[201~").unwrap_or(("", &text));
    let (typed, _) = rest.split_once('\r')?;
    let pasted = pasted.strip_prefix("\x1b[200~").unwrap_or(pasted);
    Some(format!("{pasted}{typed}"))
}

/// Whether `prompt` is what `sent`, as read off a composer, stands for. Its
/// rows are wrapped, so white space does not count; a long paste is shown as
/// `[Pasted Content 1444 chars]`, and then its length does.
fn fits(sent: &str, prompt: &str) -> bool {
    let squeezed = |text: &str| text.split_whitespace().collect::<String>();
    let (sent, text) = (squeezed(sent), squeezed(prompt));
    if sent.is_empty() || sent == text {
        return !sent.is_empty();
    }
    let mut pasted = 0;
    let mut typed = Vec::new();
    let mut rest = sent.as_str();
    while let Some((before, count, after)) = paste(rest) {
        typed.push(before);
        pasted = usize::saturating_add(pasted, count);
        rest = after;
    }
    let (Some(first), last) = (typed.first(), rest) else {
        return false;
    };
    let Some(mut between) = text
        .strip_prefix(first)
        .and_then(|text| text.strip_suffix(last))
    else {
        return false;
    };
    for part in &typed[1..] {
        let Some(at) = between.find(part) else {
            return false;
        };
        between = &between[at + part.len()..];
    }
    let typed: usize = typed.iter().map(|part| part.chars().count()).sum();
    let typed = typed + last.chars().count();
    let length = prompt.chars().count();
    // Of what was typed the white space is not known: less than as much again.
    length + TRIMMED >= pasted.saturating_add(typed)
        && length <= pasted.saturating_add(2 * typed + TRIMMED)
}

/// The first collapsed paste in `text`, without white space: what is before
/// it, its length, what is after it.
fn paste(text: &str) -> Option<(&str, usize, &str)> {
    let (before, rest) = text.split_once("[PastedContent")?;
    let (count, after) = rest.split_once("chars]")?;
    Some((before, count.parse().ok()?, after))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: Group = 7;

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    /// As measured with Codex 0.175.
    #[test]
    fn a_prompt_fits_what_stood_in_the_composer() {
        let long = "word ".repeat(60) + "END";
        let wrapped = long.replace("word word word word ", "word word word word\n  ");
        let pasted = "line of a paste\n".repeat(90) + "LAST";
        for (sent, prompt) in [
            ("go on", "go on"),
            ("  two  spaces   here", "two  spaces   here"),
            ("Prüfe “quotes” und 日本", "Prüfe “quotes” und 日本"),
            (wrapped.as_str(), long.as_str()),
            ("[Pasted Content 1444 chars]", pasted.as_str()),
            ("[Pasted\n  Content 1444 chars]", pasted.as_str()),
        ] {
            assert!(fits(sent, prompt), "{sent:?}");
        }
        assert!(fits(
            "read this: [Pasted Content 1444 chars] and go on",
            &format!("read this: {pasted} and go on")
        ));
        for (sent, prompt) in [
            ("", ""),
            ("go", "go on"),
            ("go on", "go"),
            ("[Pasted Content 1444 chars]", "go on"),
            ("[Pasted Content 1300 chars]", pasted.as_str()),
            ("other: [Pasted Content 1444 chars]", pasted.as_str()),
        ] {
            assert!(!fits(sent, prompt), "{sent:?}");
        }
    }

    #[test]
    fn a_sent_text_proves_one_turn_of_the_codex_that_sent_it() {
        let mut turns = Turns::default();
        turns.sent(OWN, "/new", 0);
        turns.sent(OWN, "go on", 0);
        assert!(turns.has_sent(OWN, "go on", false));
        assert!(!turns.has_sent(OWN, "something else", false));
        // Another Codex in the same pane did not send it.
        assert!(!turns.has_sent(OWN + 1, "go on", false));
        turns.begins(OWN, "S", "1", "go on");
        assert!(!turns.has_sent(OWN, "go on", false));
        assert!(!turns.has_sent(OWN, "/new", false));
    }

    #[test]
    fn a_sent_text_that_began_no_turn_proves_none_later() {
        let mut turns = Turns::default();
        turns.sent(OWN, "go on", 100);
        // Queued behind a long turn it waits for that.
        turns.expire(true, 1000);
        turns.expire(false, 1000 + SENT_WITHIN);
        assert!(turns.has_sent(OWN, "go on", false));
        turns.expire(false, 1001 + SENT_WITHIN);
        assert!(!turns.has_sent(OWN, "go on", false));
    }

    #[test]
    fn a_prompt_on_the_command_line_proves_the_first_turn_only() {
        let mut turns = Turns::default();
        assert!(turns.has_sent(OWN, "do it", true));
        turns.begins(OWN, "S", "1", "do it");
        assert!(!turns.has_sent(OWN, "do it", true));
        assert!(turns.has_sent(OWN + 1, "do it", true));
    }

    #[test]
    fn what_is_of_the_own_turn_is_the_panes() {
        let mut turns = Turns::default();
        let mine = ids(&["sub", "S"]);
        assert!(!turns.is_own(OWN, &mine, None));
        turns.begins(OWN, "S", "1", "go on");
        assert!(turns.is_own(OWN, &mine, None));
        assert!(turns.is_own(OWN, &mine, Some("1")));
        assert!(turns.is_own(OWN, &[], None));
        assert!(!turns.is_own(OWN, &mine, Some("2")));
        assert!(!turns.is_own(OWN, &ids(&["other"]), None));
        // That Codex was closed, another one is in front.
        assert!(!turns.is_own(OWN + 1, &mine, Some("1")));
        assert!(turns.is_of_another(Some(OWN + 1)) && !turns.is_of_another(Some(OWN)));
    }

    /// The session went on elsewhere: in another pane, or unseen.
    #[test]
    fn a_session_has_one_turn_at_a_time() {
        let mut turns = Turns::default();
        turns.begins(OWN, "S", "1", "go on");
        turns.another_began("other", "9");
        turns.another_began("S", "1");
        assert!(turns.is_own(OWN, &ids(&["S"]), None));
        turns.another_began("S", "2");
        assert!(!turns.is_own(OWN, &ids(&["S"]), None));
    }

    #[test]
    fn an_enter_sends_what_came_before_it() {
        let before = |bytes: &str| before_enter(bytes.as_bytes());
        assert_eq!(before("\r").as_deref(), Some(""));
        assert_eq!(before("go on\r").as_deref(), Some("go on"));
        assert_eq!(before("go on"), None);
        assert_eq!(before("\x1b[200~a\rb\x1b[201~"), None);
        assert_eq!(before("\x1b[200~a\rb\x1b[201~\r").as_deref(), Some("a\rb"));
    }
}
