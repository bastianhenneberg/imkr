//! `imkr status`, and the mail an agent hook hands over.

use std::io::Read;

use anyhow::{Result, bail};

use crate::agent::AgentState;
use crate::client;
use crate::layout::PaneId;
use crate::protocol::Request;

use super::codex_place::{Speaks, speaks_for};
use super::{take_pane, take_value};

/// `imkr status <working|blocked|idle|failed|clear> [--pane N] [--wait]`
///
/// Meant for agent hooks, so it stays quiet and succeeds when it runs
/// outside imkr or the server is gone: a hook must never break the agent.
/// With `--wait` a permission request waits for the user's answer in imkr.
pub fn status(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let pane_given = rest.iter().any(|arg| arg == "--pane");
    let pane = take_pane(&mut rest)?;
    let from = take_value(&mut rest, "--agent")?;
    let wait = super::take_flag(&mut rest, "--wait");
    let [state] = rest.as_slice() else {
        bail!(
            "usage: imkr status <working|blocked|idle|failed|clear> [--pane N] [--agent NAME] \
             [--wait]"
        );
    };
    let state = match state.as_str() {
        "working" => Some(AgentState::Working),
        "blocked" => Some(AgentState::Blocked),
        "idle" => Some(AgentState::Idle),
        "failed" => Some(AgentState::Failed),
        "clear" => None,
        other => bail!("unknown state {other:?}, use working, blocked, idle, failed or clear"),
    };
    let Some(mut pane) = pane else {
        return Ok(());
    };
    // Agent hooks pass what happened as JSON on stdin.
    let hook = read_hook_input();
    // The pane's own server, unless the hook turns out to be another's.
    let mut socket = None;
    if let (Some("codex"), false) = (from.as_deref(), pane_given) {
        match speaks_for(hook.as_ref()) {
            Speaks::AsItsEnvironmentSays => {}
            Speaks::For(place) => (pane, socket) = (place.pane, Some(place.socket)),
            Speaks::Unknown(_) => return Ok(()),
        }
    }
    let request = |request| match &socket {
        Some(socket) => client::request_at(socket, request),
        None => client::request(request),
    };
    if hook.as_ref().is_some_and(|hook| ignore_hook(hook, state)) {
        return Ok(());
    }
    let field = |name: &str| {
        hook.as_ref()
            .and_then(|hook| hook[name].as_str())
            .map(str::to_owned)
    };
    let agent = hook_agent(from.as_deref(), hook.as_ref());
    let taken = request(Request::Status {
        pane,
        state,
        session: field("session_id"),
        transcript: field("transcript_path").map(std::path::PathBuf::from),
        // `StopFailure` names the error, e.g. `rate_limit`.
        reason: (state == Some(AgentState::Failed))
            .then(|| crate::agent::failure_reason(&field("error").unwrap_or_default()).to_owned()),
        event: field("hook_event_name"),
        // What the agent took, so a typed message can be proven to have
        // gone off instead of merely counted.
        prompt: field("prompt"),
        agent: agent.clone(),
        asks: hook.as_ref().and_then(crate::conversation::Asks::of_hook),
        turn: field("turn_id"),
    });
    // The same call fetches the messages waiting for this pane and puts
    // them in front of the agent itself, so nothing is typed into the line
    // the user writes in. Measured for Claude Code and Codex 0.163;
    // pi's extension sends no `hook_event_name`.
    if hook_takes_mail(from.as_deref())
        && let Some(hook) = &hook
        && let Some(json) = mail_for_hook(hook, pane, agent, request)
    {
        println!("{json}");
    }
    if let (Some(hook), Ok(taken)) = (&hook, &taken) {
        keep_answers(hook, taken);
    }
    let unattended = std::env::var_os(ATTENDED).is_some_and(|value| value == "0");
    if let (true, Some(hook), Ok(_)) = (wait && !unattended, &hook, &taken)
        && let Some(ask) = asks_leave(hook, pane)
        && let Ok(answer) = request(ask)
        && let Some(json) = leave_json(&answer)
    {
        println!("{json}");
    }
    Ok(())
}

/// What Claude Code tells its hooks: `0` when nobody sits at it, as with
/// `claude -p` (measured with 2.1.357). That one has no dialog, and while
/// its hook waits it does nothing.
const ATTENDED: &str = "CLAUDE_CODE_SESSION_ATTENDED";

/// What to ask the server for Claude Code's `PermissionRequest`, `None` for
/// every other event. Codex's hooks and dialogs differ: not for them.
fn asks_leave(hook: &serde_json::Value, pane: PaneId) -> Option<Request> {
    if hook["hook_event_name"] != "PermissionRequest" {
        return None;
    }
    let timeout = match &hook["tool_input"]["timeout"] {
        serde_json::Value::Null => None,
        // One that is no number cannot be told: the dialog decides.
        given => Some(given.as_u64()?),
    };
    let subagent = hook.get("agent_id").is_some_and(|id| !id.is_null());
    let kind = hook["agent_type"].as_str().unwrap_or("subagent");
    Some(Request::AskLeave {
        pane,
        agent: Some("claude".to_owned()),
        asks: crate::conversation::Asks::of_hook(hook)?,
        timeout,
        subagent: subagent.then(|| kind.to_owned()),
    })
}

/// What the hook prints for the user's answer, measured with Claude Code
/// 2.1.357. Without a clear yes or no it prints nothing, and the dialog in
/// the terminal decides. Never `updatedInput` or `updatedPermissions`: a
/// yes is for this one call, as it was shown.
fn leave_json(answer: &serde_json::Value) -> Option<String> {
    let decision = if answer["allow"].as_bool()? {
        serde_json::json!({ "behavior": "allow" })
    } else {
        serde_json::json!({ "behavior": "deny", "message": "The user said no, in imkr." })
    };
    let out = serde_json::json!({
        "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision }
    });
    Some(out.to_string())
}

/// At the end of a keeper's turn: keeps what it told the user on its
/// answers board. `taken` is the server's word on the pane's session. A
/// hook never breaks the agent, so a failure is only said on stderr.
fn keep_answers(hook: &serde_json::Value, taken: &serde_json::Value) {
    if hook["hook_event_name"] != "Stop" || taken["keeper"] != true {
        return;
    }
    let (Some(session), Some(transcript)) =
        (taken["name"].as_str(), hook["transcript_path"].as_str())
    else {
        return;
    };
    let kept = crate::reply::path(session)
        .and_then(|file| crate::reply::keep_heard(&file, std::path::Path::new(transcript)));
    if let Err(e) = kept {
        eprintln!("imkr: the answer was not kept: {e:#}");
    }
}

/// The hook events that fetch waiting messages, and so hand them to the
/// agent without typing. `Stop` blocks the end of the turn, which
/// sends the agent straight back into its loop with the messages as the
/// reason; `UserPromptSubmit` puts them beside what the user just sent.
/// Both measured against Claude Code 2.1.238 and Codex 0.163.
/// pi sends no `hook_event_name`.
const MAIL_EVENTS: &[&str] = &["Stop", "UserPromptSubmit"];

/// The agent a hook speaks for, so the server can tell it from the pane's
/// own (`Request::Status::agent`): `--agent` where the hook names it
/// (Codex's do), else Claude Code when it names its event — the hooks
/// `imkr hooks --install` writes for Claude Code pass no `--agent`. pi's
/// extension passes neither, nor does a hand-run `imkr status`: `None`,
/// which the server takes as it always did.
fn hook_agent(from: Option<&str>, hook: Option<&serde_json::Value>) -> Option<String> {
    if let Some(from) = from {
        return Some(from.to_owned());
    }
    hook.is_some_and(|hook| hook["hook_event_name"].is_string())
        .then(|| "claude".to_owned())
}

/// Whether the hook of `agent` (`--agent`, none = Claude Code) fetches
/// the messages waiting for its pane.
fn hook_takes_mail(agent: Option<&str>) -> bool {
    agent.is_none_or(crate::agent::hook_takes_mail)
}

/// What a hook has to print so its agent sees the messages waiting for
/// `pane`, or `None` for an event that does not carry them or no mail.
/// `request` asks the server the pane is in.
fn mail_for_hook(
    hook: &serde_json::Value,
    pane: PaneId,
    agent: Option<String>,
    request: impl FnOnce(Request) -> Result<serde_json::Value>,
) -> Option<String> {
    let event = hook["hook_event_name"].as_str()?;
    if !MAIL_EVENTS.contains(&event) {
        return None;
    }
    // A hook must never break the agent: no server, no mail, no output.
    // The line about bees that stopped rides along with the user's prompt,
    // never with `Stop`: there it would come back as a turn of its own.
    let digest = event == "UserPromptSubmit";
    let reply = request(Request::TakeMail {
        pane,
        digest,
        agent,
    })
    .ok()?;
    let messages: Vec<String> = reply["messages"]
        .as_array()?
        .iter()
        .filter_map(|m| m.as_str().map(str::to_owned))
        .collect();
    hook_mail_json(event, &messages)
}

/// What a hook prints so its agent sees `messages`, by event.
///
/// Measured against Claude Code 2.1.238: `Stop` with `decision: block`
/// sends the agent straight back into its loop with `reason` as context,
/// in the same run — it answered the message instead of its own last
/// word. `UserPromptSubmit` puts `additionalContext` beside the prompt as
/// a system reminder, which the agent reads with it.
fn hook_mail_json(event: &str, messages: &[String]) -> Option<String> {
    if messages.is_empty() || !MAIL_EVENTS.contains(&event) {
        return None;
    }
    let text = messages.join("\n\n");
    let json = if event == "Stop" {
        serde_json::json!({
            "decision": "block",
            "reason": format!(
                "Messages came in for you through imkr while you worked. Work on them now \
                 and answer as each one says:\n\n{text}"
            ),
        })
    } else {
        serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": event,
                "additionalContext": format!("Messages came in for you through imkr:\n\n{text}"),
            }
        })
    };
    Some(json.to_string())
}

/// The JSON a hook got on stdin, `None` when stdin is a terminal or holds
/// no JSON.
fn read_hook_input() -> Option<serde_json::Value> {
    // SAFETY: isatty only looks at the file descriptor.
    if unsafe { libc::isatty(0) } == 1 {
        return None;
    }
    let mut text = String::new();
    std::io::stdin()
        .take(1024 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    serde_json::from_str(&text).ok()
}

/// Hook events that must not change the pane's state: a subagent finishing
/// is not the agent finishing, so it must not make the pane look done.
fn ignore_hook(hook: &serde_json::Value, state: Option<AgentState>) -> bool {
    if hook["hook_event_name"] == "SubagentStop" {
        return true;
    }
    let subagent = hook.get("agent_id").is_some_and(|id| !id.is_null());
    subagent && matches!(state, Some(AgentState::Idle | AgentState::Failed) | None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_answer_is_handed_to_the_agent() {
        let said = |answer| leave_json(&answer).map(|json| serde_json::from_str(&json).unwrap());
        let decision = |answer| -> Option<serde_json::Value> {
            let json: serde_json::Value = said(answer)?;
            assert_eq!(
                json["hookSpecificOutput"]["hookEventName"],
                "PermissionRequest"
            );
            Some(json["hookSpecificOutput"]["decision"].clone())
        };
        let yes = decision(serde_json::json!({ "allow": true })).unwrap();
        assert_eq!(yes, serde_json::json!({ "behavior": "allow" }));
        let no = decision(serde_json::json!({ "allow": false })).unwrap();
        assert_eq!(no["behavior"], "deny");
        for unclear in [
            serde_json::json!({ "allow": null }),
            serde_json::json!({}),
            serde_json::json!({ "allow": "true" }),
            serde_json::json!({ "allow": 1 }),
        ] {
            assert_eq!(decision(unclear), None);
        }
    }

    #[test]
    fn only_a_permission_request_waits_and_a_subagent_says_so() {
        let hook = |event: &str| {
            serde_json::json!({
                "hook_event_name": event, "tool_name": "Bash", "tool_input": { "command": "ls" },
            })
        };
        // A question is told of before its tool runs: to wait there would
        // hold the agent up with no dialog to answer.
        let mut question = hook("PreToolUse");
        question["tool_name"] = "AskUserQuestion".into();
        assert!(crate::conversation::Asks::of_hook(&question).is_some());
        assert!(asks_leave(&question, 3).is_none());
        let of = |hook| match asks_leave(&hook, 3) {
            Some(Request::AskLeave {
                pane: 3, subagent, ..
            }) => subagent,
            other => panic!("{other:?}"),
        };
        let mut asks = hook("PermissionRequest");
        assert_eq!(of(asks.clone()), None);
        let timeout = |given: serde_json::Value| {
            let mut asks = asks.clone();
            asks["tool_input"]["timeout"] = given;
            asks_leave(&asks, 3)
        };
        assert!(matches!(
            timeout(120_000.into()),
            Some(Request::AskLeave {
                timeout: Some(120_000),
                ..
            })
        ));
        assert!(timeout("for ever".into()).is_none());
        asks["agent_id"] = "a1".into();
        assert_eq!(of(asks.clone()).as_deref(), Some("subagent"));
        asks["agent_type"] = "Explore".into();
        assert_eq!(of(asks).as_deref(), Some("Explore"));
    }

    /// What the hooks print so an agent gets its messages without anything
    /// being typed into its input line. Measured against Claude
    /// Code 2.1.238, see `hook_mail_json`.
    #[test]
    fn the_hooks_hand_messages_over_without_typing() {
        let one = vec!["[imkr message from laptop:imker/0] look at the login bug".to_owned()];
        // Stop: block the end of the turn, the messages as the reason.
        let stop: serde_json::Value =
            serde_json::from_str(&hook_mail_json("Stop", &one).unwrap()).unwrap();
        assert_eq!(stop["decision"], "block");
        assert!(
            stop["reason"]
                .as_str()
                .unwrap()
                .contains("look at the login bug")
        );
        // A prompt of the user's: beside it, as context.
        let ups: serde_json::Value =
            serde_json::from_str(&hook_mail_json("UserPromptSubmit", &one).unwrap()).unwrap();
        let out = &ups["hookSpecificOutput"];
        assert_eq!(out["hookEventName"], "UserPromptSubmit");
        assert!(
            out["additionalContext"]
                .as_str()
                .unwrap()
                .contains("look at the login bug")
        );
        assert!(ups["decision"].is_null());
        // Several messages go in one go, nothing is left behind.
        let two = vec!["first".to_owned(), "second".to_owned()];
        let both: serde_json::Value =
            serde_json::from_str(&hook_mail_json("Stop", &two).unwrap()).unwrap();
        let reason = both["reason"].as_str().unwrap();
        assert!(reason.contains("first") && reason.contains("second"));
        // No mail, nothing printed: a hook must never speak up for nothing.
        assert_eq!(hook_mail_json("Stop", &[]), None);
        // Events that carry no mail, and the ones other agents send.
        assert_eq!(hook_mail_json("PreToolUse", &one), None);
        assert_eq!(hook_mail_json("SessionStart", &one), None);
        assert_eq!(hook_mail_json("", &one), None);
    }

    /// Codex's hooks fetch its mail like Claude Code's (measured at
    /// Codex 0.163); pi's extension sends no `hook_event_name`, its mail
    /// stays typed.
    #[test]
    fn codex_hooks_fetch_their_mail() {
        assert!(hook_takes_mail(None));
        assert!(hook_takes_mail(Some("claude")));
        assert!(hook_takes_mail(Some("codex")));
        assert!(!hook_takes_mail(Some("pi")));
    }

    /// Who a hook speaks for: what `--agent` says, else Claude Code when
    /// the hook names its event; pi and a hand-run `imkr status` say
    /// nothing (#1972).
    #[test]
    fn a_hook_says_which_agent_it_is() {
        let claude = serde_json::json!({"hook_event_name": "Stop", "session_id": "s"});
        let pi = serde_json::json!({"session_id": "s"});
        assert_eq!(
            hook_agent(Some("codex"), Some(&claude)).as_deref(),
            Some("codex")
        );
        assert_eq!(hook_agent(None, Some(&claude)).as_deref(), Some("claude"));
        assert_eq!(hook_agent(None, Some(&pi)), None);
        assert_eq!(hook_agent(None, None), None);
        assert_eq!(hook_agent(Some("pi"), None).as_deref(), Some("pi"));
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn subagents_do_not_finish_the_agent() {
        let sub = serde_json::json!({"hook_event_name": "Stop", "agent_id": "a1"});
        assert!(ignore_hook(&sub, Some(AgentState::Idle)));
        assert!(!ignore_hook(&sub, Some(AgentState::Working)));
        let main = serde_json::json!({"hook_event_name": "Stop", "session_id": "s"});
        assert!(!ignore_hook(&main, Some(AgentState::Idle)));
        let stop = serde_json::json!({"hook_event_name": "SubagentStop"});
        assert!(ignore_hook(&stop, Some(AgentState::Working)));
    }

    #[test]
    fn status_outside_imkr_is_a_quiet_no_op() {
        // No --pane and, in the test environment, no IMKR_PANE.
        if std::env::var_os("IMKR_PANE").is_none() {
            assert!(status(&args(&["working"])).is_ok());
        }
        assert!(status(&args(&["sleeping"])).is_err());
    }
}
