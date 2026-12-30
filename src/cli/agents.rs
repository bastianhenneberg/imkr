//! `imkr agents` and `imkr subscribe`.

use anyhow::{Context, Result, bail};

use crate::client;
use crate::layout::PaneId;
use crate::plain::print_row;
use crate::protocol::{self, Request};

use super::{parse_address, same_address, take_flag, take_value};

/// `imkr agents [--all] [--json]`: every agent in every session on this
/// machine, with `--all` also on the other machines known, each with its
/// address for `imkr msg`.
pub fn agents(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let json = take_flag(&mut rest, "--json");
    let all = take_flag(&mut rest, "--all");
    // `--by ADDRESS`: only the agents of sessions started for that pane
    // (`imkr new --by`) — an orchestrator asking after its own.
    let by = take_value(&mut rest, "--by")?;
    if let Some(by) = &by {
        parse_address(by).with_context(|| format!("--by {by}"))?;
    }
    if !rest.is_empty() {
        bail!("usage: imkr agents [--all] [--json] [--by ADDRESS]");
    }
    let here = protocol::machine_name();
    let mut machines = vec![(here.clone(), Ok(client::local_sessions()))];
    if all {
        for host in client::known_hosts() {
            let sessions = client::remote_sessions(&host);
            machines.push((host, sessions));
        }
    }
    let mut out = Vec::new();
    for (machine, sessions) in machines {
        let sessions = match sessions {
            Ok(sessions) => sessions,
            Err(e) => {
                if !json {
                    print_row!("{machine}: offline ({e:#})");
                }
                continue;
            }
        };
        for session in sessions {
            // The same pane written two ways is the same orchestrator.
            if let Some(wanted) = &by
                && !same_address(wanted, &session.by)
            {
                continue;
            }
            for agent in session.agent_panes {
                let address = format!("{machine}:{}/{}", session.name, agent.pane);
                let state = agent
                    .agent_state()
                    .map_or_else(|| agent.state.clone(), |s| s.name().to_owned());
                if json {
                    out.push(serde_json::json!({
                        "address": address,
                        "machine": machine,
                        "session": session.name,
                        "pane": agent.pane,
                        "program": agent.program,
                        "state": state,
                        "window": agent.workspace,
                        "window_name": agent.dir,
                        "meta": agent.meta,
                        "title": agent.title,
                        "by": session.by,
                        "keeper": session.keeper,
                    }));
                } else {
                    let at = format!("{} {} › {}", agent.workspace, agent.dir, agent.program);
                    let meta = if agent.meta.is_empty() {
                        String::new()
                    } else {
                        format!("  ({})", agent.meta)
                    };
                    let title = if agent.title.is_empty() {
                        String::new()
                    } else {
                        format!("  · {}", agent.title)
                    };
                    let by = if session.by.is_empty() {
                        String::new()
                    } else {
                        format!("  · by {}", session.by)
                    };
                    // At the end: the address stays the first word to copy.
                    let keeper = if session.keeper {
                        format!("  · {} keeper", crate::keeper::MARK)
                    } else {
                        String::new()
                    };
                    print_row!("{address:<24} {state:<10} {at}{meta}{title}{by}{keeper}");
                }
            }
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    }
    Ok(())
}

/// What `subscribe` compares: per (session, pane) its state (empty
/// without an agent), program and window.
type Snapshot = std::collections::BTreeMap<(String, PaneId), (String, String, u64)>;

/// The panes of `sessions` (all running here when empty) as they are now.
/// Sessions that do not answer are left out.
fn snapshot(sessions: &[String]) -> Snapshot {
    let names = if sessions.is_empty() {
        protocol::sessions()
    } else {
        sessions.to_vec()
    };
    let mut out = Snapshot::new();
    for name in names {
        let Ok(reply) = protocol::session_socket(&name)
            .and_then(|path| client::request_at(&path, Request::List))
        else {
            continue;
        };
        for pane in reply.as_array().into_iter().flatten() {
            let Some(id) = pane["pane"].as_u64().and_then(|p| PaneId::try_from(p).ok()) else {
                continue;
            };
            let program = pane["name"]
                .as_str()
                .or(pane["program"].as_str())
                .unwrap_or_default();
            out.insert(
                (name.clone(), id),
                (
                    pane["state"].as_str().unwrap_or_default().to_owned(),
                    program.to_owned(),
                    pane["workspace"].as_u64().unwrap_or(0),
                ),
            );
        }
    }
    out
}

/// What happened between `old` and `new`: panes opened and closed, agent
/// states changed, panes moved to another window.
fn changes(old: &Snapshot, new: &Snapshot) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    let event = |kind: &str,
                 (session, pane): &(String, PaneId),
                 (state, program, window): &(String, String, u64)| {
        serde_json::json!({
            "event": kind,
            "session": session,
            "pane": pane,
            "program": program,
            "window": window,
            "state": if state.is_empty() { None } else { Some(state) },
        })
    };
    for (key, now) in new {
        match old.get(key) {
            None => out.push(event("pane-opened", key, now)),
            Some(was) => {
                if was.0 != now.0 {
                    let mut e = event("state", key, now);
                    e["from"] =
                        serde_json::json!(if was.0.is_empty() { None } else { Some(&was.0) });
                    out.push(e);
                }
                if was.2 != now.2 {
                    let mut e = event("pane-moved", key, now);
                    e["from_window"] = serde_json::json!(was.2);
                    out.push(e);
                }
            }
        }
    }
    for (key, was) in old {
        if !new.contains_key(key) {
            out.push(event("pane-closed", key, was));
        }
    }
    out
}

/// `imkr subscribe [-s NAME …] [--snapshot]`: what changes in the sessions
/// here, as one JSON object per line, until stdin's reader goes away.
/// `--snapshot` first lists every pane as `pane-opened`.
pub fn subscribe(args: &[String], only: Option<String>) -> Result<()> {
    use std::io::Write;
    let mut rest = args.to_vec();
    let with_snapshot = take_flag(&mut rest, "--snapshot");
    if let Some(unknown) = rest.first() {
        bail!("unknown option {unknown:?}; usage: imkr subscribe [--snapshot]");
    }
    let sessions: Vec<String> = only.into_iter().collect();
    let mut last = if with_snapshot {
        Snapshot::new()
    } else {
        snapshot(&sessions)
    };
    let mut out = std::io::stdout().lock();
    loop {
        let now = snapshot(&sessions);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        for mut change in changes(&last, &now) {
            change["time"] = serde_json::json!(time);
            // The reader is gone: done.
            if writeln!(out, "{change}")
                .and_then(|()| out.flush())
                .is_err()
            {
                return Ok(());
            }
        }
        last = now;
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribe_reports_what_changed() {
        let pane = |state: &str, window| (state.to_owned(), "claude".to_owned(), window);
        let old: Snapshot = [
            (("a".into(), 1), pane("working", 1)),
            (("a".into(), 2), pane("", 1)),
        ]
        .into();
        let new: Snapshot = [
            (("a".into(), 1), pane("blocked", 2)),
            (("a".into(), 3), pane("", 1)),
        ]
        .into();
        let events: Vec<String> = changes(&old, &new)
            .iter()
            .map(|e| e["event"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            events,
            ["state", "pane-moved", "pane-opened", "pane-closed"]
        );
        let state = &changes(&old, &new)[0];
        assert_eq!(state["from"], "working");
        assert_eq!(state["state"], "blocked");
        assert_eq!(changes(&new, &new), Vec::<serde_json::Value>::new());
    }
}
