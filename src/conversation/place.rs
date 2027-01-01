//! Asking for a conversation wherever it is: in a session here, or on
//! another machine.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};

use super::page::{Query, Shown};
use crate::client;
use crate::layout::PaneId;
use crate::protocol::Request;

/// How often whoever follows a conversation asks, here and through ssh.
const HERE: Duration = Duration::from_millis(250);
const THERE: Duration = Duration::from_secs(3);

/// How long another machine may take to answer.
const WITHIN: Duration = Duration::from_secs(15);

/// The pane whose conversation is asked for.
#[derive(Clone, Debug)]
pub enum Place {
    /// A session's socket here.
    Here(PathBuf, PaneId),
    There {
        machine: String,
        session: String,
        /// The pane as an address in that session names it.
        who: String,
    },
}

impl Place {
    pub fn pause(&self) -> Duration {
        match self {
            Self::Here(..) => HERE,
            Self::There { .. } => THERE,
        }
    }

    /// Whether `e` says that the question got no answer, but may get one
    /// when it is asked again.
    pub fn may_answer_yet(&self, e: &anyhow::Error) -> bool {
        match self {
            Self::Here(..) => client::cut_off(e),
            Self::There { .. } => {
                !e.is::<client::RemoteRejected>() && !e.is::<client::PrintedTooMuch>()
            }
        }
    }

    pub fn ask(&self, query: &Query) -> Result<Shown> {
        match self {
            Self::Here(socket, pane) => {
                let request = Request::Conversation {
                    pane: *pane,
                    query: query.clone(),
                };
                let reply = client::request_at(socket, request)?;
                understood(serde_json::from_value(reply), "the session")
            }
            Self::There {
                machine,
                session,
                who,
            } => {
                let words = words_there(session, who, query);
                let words: Vec<&str> = words.iter().map(String::as_str).collect();
                let out = client::remote_output_within(machine, &words, "", WITHIN)?;
                understood(serde_json::from_str(&out), machine)
            }
        }
    }
}

/// The answer `read` from `who`. Why it cannot be read is left out: that
/// would quote the conversation.
fn understood(read: serde_json::Result<Shown>, who: &str) -> Result<Shown> {
    read.ok()
        .with_context(|| format!("{who}: its answer made no sense, is another imkr running there?"))
}

/// The command that asks the same on the machine itself.
fn words_there(session: &str, who: &str, query: &Query) -> Vec<String> {
    let mut words = ["-s", session, "conversation", who, "--json"]
        .map(str::to_owned)
        .to_vec();
    let given = [
        ("--since", query.since.clone()),
        ("--before", query.before.map(|n| n.to_string())),
        ("--entry", query.entry.map(|n| n.to_string())),
        ("--last", query.limit.map(|n| n.to_string())),
    ];
    for (name, value) in given {
        words.extend(value.into_iter().flat_map(|v| [name.to_owned(), v]));
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_machine_is_asked_the_same() {
        let query = Query {
            since: Some("abc.1f:20".into()),
            limit: Some(5),
            ..Query::default()
        };
        let words = words_there("api", "claude", &query).join(" ");
        let same = "-s api conversation claude --json --since abc.1f:20 --last 5";
        assert_eq!(words, same);
    }

    /// The cursor comes from a device: it stays one word on the other machine.
    #[test]
    fn a_cursor_cannot_run_a_command_there() {
        let query = Query {
            since: Some("a'; touch /tmp/x; '".into()),
            ..Query::default()
        };
        let words = words_there("api", "1", &query);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let command = client::remote_command_with(&[], &words);
        let out = std::process::Command::new("sh")
            .args([
                "-c",
                &command.replacen("exec \"${SHELL:-sh}\" -lc", "printf %s", 1),
            ])
            .output()
            .unwrap();
        let inner = String::from_utf8(out.stdout).unwrap();
        let inner = inner.split_once("exec imkr ").unwrap().1.to_owned();
        let out = std::process::Command::new("sh")
            .args(["-c", &format!("printf '%s\\n' {inner}")])
            .output()
            .unwrap();
        let seen = String::from_utf8(out.stdout).unwrap();
        assert_eq!(seen.lines().last(), Some("a'; touch /tmp/x; '"));
    }

    #[test]
    fn an_error_does_not_say_what_an_answer_held() {
        let shown = serde_json::json!({"pane": 1, "entries": [{"id": "x", "order": "SECRET",
            "rev": 2, "at": 0, "kind": "said", "text": "t"}]});
        let error = understood(serde_json::from_value(shown), "box").unwrap_err();
        let said = format!("{error:#}");
        assert!(
            said.starts_with("box: ") && !said.contains("SECRET"),
            "{said}"
        );
    }
}
