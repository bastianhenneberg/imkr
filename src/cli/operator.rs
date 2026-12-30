//! `imkr operator`, `explain` and `fleet`.

use anyhow::{Context, Result, bail};

use crate::client;
use crate::plain::print_row;
use crate::protocol::Request;

use super::{take_flag, take_pane, take_value};

/// `imkr operator [--json] [--here]`: the machine the user sits at, as
/// the client they last typed into tells. Asks every session here and,
/// without `--here`, the other machines too: the user may sit here while
/// their terminal shows a session elsewhere. For agents that want
/// to show something on the user's screen, e.g. a browser.
pub fn operator(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let json = take_flag(&mut rest, "--json");
    let here_only = take_flag(&mut rest, "--here");
    if let Some(extra) = rest.first() {
        bail!("unknown argument {extra}, see `imkr operator --json`");
    }
    // Asked only now, once per machine and all at once, while the sessions
    // here answer.
    let hosts = if here_only {
        Vec::new()
    } else {
        client::known_hosts()
    };
    let (tx, rx) = std::sync::mpsc::channel();
    for host in hosts.clone() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let answer = client::remote_output(&host, &["operator", "--json", "--here"], "")
                .and_then(|out| Ok(serde_json::from_str(&out)?));
            let _ = tx.send((host, answer));
        });
    }
    drop(tx);
    let mut answers: Vec<serde_json::Value> =
        client::request(Request::Operator).into_iter().collect();
    answers.extend(
        crate::protocol::sessions()
            .iter()
            .filter_map(|name| crate::protocol::session_socket(name).ok())
            .filter_map(|path| client::request_at(&path, Request::Operator).ok()),
    );
    let deadline = std::time::Instant::now() + OPERATOR_WAIT;
    let here = crate::protocol::machine_name();
    let mut silent: std::collections::BTreeMap<String, String> = hosts
        .into_iter()
        .map(|h| (h, format!("no answer within {} s", OPERATOR_WAIT.as_secs())))
        .collect();
    while let Ok((host, answer)) =
        rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
    {
        match answer {
            Ok(answer) => {
                silent.remove(&host);
                answers.push(seen_from_here(&host, answer, &here));
            }
            Err(e) => {
                let why = format!("{e:#}");
                let why = why.strip_prefix(&format!("{host}: ")).unwrap_or(&why);
                let why = why.lines().last().unwrap_or("did not answer").trim();
                silent.insert(host, why.to_owned());
            }
        }
    }
    // Nobody attached there is an answer too, not silence.
    silent.retain(|_, why| !why.contains("nobody is attached"));
    for (host, why) in &silent {
        eprintln!("imkr operator: {host} did not tell: {why}");
    }
    let found = freshest(answers).context(if here_only {
        "nobody is attached to an imkr session on this machine"
    } else {
        "nobody is attached to an imkr session, here or on the machines imkr knows"
    });
    let mut found = found?;
    if !here_only {
        found["unanswered"] = silent
            .iter()
            .map(|(host, why)| serde_json::json!({ "host": host, "why": why }))
            .collect::<Vec<_>>()
            .into();
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&found)?);
    } else {
        print_row!("{}", found["machine"].as_str().unwrap_or_default());
    }
    Ok(())
}

/// How long `imkr operator` waits for the other machines.
const OPERATOR_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

/// What `host` said about the user, as seen from `here`: a user at `host`
/// sits at `host`, and one whose client is on this machine sits here. `via`
/// is how the user's machine reaches `host`, not this one, so it goes.
fn seen_from_here(host: &str, mut answer: serde_json::Value, here: &str) -> serde_json::Value {
    let machine = if answer["here"].as_bool().unwrap_or(false) {
        host.to_owned()
    } else {
        answer["machine"].as_str().unwrap_or_default().to_owned()
    };
    answer["here"] = (machine == here).into();
    answer["machine"] = machine.into();
    answer["via"] = serde_json::Value::Null;
    answer
}

/// The answer whose user typed last. One that never typed comes after,
/// and of equals the first: the sessions here are asked first.
fn freshest(answers: Vec<serde_json::Value>) -> Option<serde_json::Value> {
    answers
        .into_iter()
        .filter(|a| a["machine"].as_str().is_some_and(|m| !m.is_empty()))
        .min_by_key(|a| a["idle"].as_u64().unwrap_or(u64::MAX))
}

/// `imkr explain [--pane N] [--json]`: why a pane counts as the agent it
/// is, in its state.
pub fn explain(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let json = take_flag(&mut rest, "--json");
    let pane = take_pane(&mut rest)?.context("which pane? use --pane N")?;
    let e = client::request(Request::Explain { pane })?;
    if json {
        println!("{}", serde_json::to_string_pretty(&e)?);
        return Ok(());
    }
    let text = |key: &str| match &e[key] {
        serde_json::Value::Null => "-".to_owned(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let argv: Vec<&str> = e["argv"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str())
        .collect();
    print_row!("pane {pane}");
    print_row!("  runs         {}", argv.join(" "));
    match e["agent"].as_str() {
        Some(agent) => print_row!("  agent        {agent} ({} name)", text("known_by")),
        None => println!("  agent        none"),
    }
    print_row!("  hooks said   {}", text("reported"));
    print_row!("  quiet for    {} ms", text("quiet_ms"));
    print_row!("  question     {}", text("question"));
    print_row!("  state        {}", text("state"));
    print_row!("  because      {}", text("why"));
    Ok(())
}

/// `imkr fleet NAME [-n N] [--agent A] PROMPT…` starts N agents on the
/// same prompt, each in a worktree window of its own (`NAME-1` …);
/// `imkr fleet NAME --diff` shows what each changed since.
pub fn fleet(args: &[String]) -> Result<()> {
    const USAGE: &str =
        "usage: imkr fleet NAME [-n N] [--agent claude] PROMPT… | imkr fleet NAME --diff";
    let mut rest = args.to_vec();
    let diff = take_flag(&mut rest, "--diff");
    let count: usize = take_value(&mut rest, "-n")?
        .map(|n| n.parse())
        .transpose()
        .context("-n wants a number")?
        .unwrap_or(3);
    let agent = take_value(&mut rest, "--agent")?.unwrap_or_else(|| "claude".into());
    let Some((name, prompt)) = rest.split_first() else {
        bail!(USAGE);
    };
    if !crate::worktree::valid_name(name) {
        bail!("{name:?} is no branch name: letters, digits, - _ . and /");
    }
    let here = std::env::current_dir()?;
    let main = crate::worktree::main_root(&here)?;
    let base = format!("refs/imkr/fleets/{name}");
    if diff {
        return fleet_diff(&main, name, &base);
    }
    if prompt.is_empty() {
        bail!(USAGE);
    }
    if !(1..=8).contains(&count) {
        bail!("a fleet has 1 to 8 agents");
    }
    // One start for all, fresh from upstream, and recorded: `--diff`
    // compares against it.
    if let Some(warning) = crate::worktree::fetch_upstream(&main, crate::worktree::FETCH_WITHIN) {
        crate::worktree::warn(&warning);
    }
    let start = crate::worktree::base(&main)?;
    if let Some(warning) = &start.warning {
        crate::worktree::warn(warning);
    }
    git(&main, &["update-ref", &base, &start.commit])?;
    let prompt = prompt.join(" ");
    for i in 1..=count {
        let member = format!("{name}-{i}");
        let reply = client::request(Request::Worktree {
            name: member.clone(),
            // A plain agent name as a placeholder: started with this
            // machine's `agent_commands`.
            command: vec![
                if agent
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.@".contains(c))
                {
                    format!("<{agent}>")
                } else {
                    agent.clone()
                },
                prompt.clone(),
            ],
            cwd: Some(here.clone()),
            fresh: false,
            by: None,
            base: Some(start.commit.clone()),
        })?;
        print_row!(
            "{member}: window {} in {}",
            reply["window"],
            reply["dir"].as_str().unwrap_or_default()
        );
    }
    print_row!("compare them with: imkr fleet {name} --diff");
    Ok(())
}

/// `git -C DIR ARGS…`: its output, or what it said went wrong.
fn git(dir: &std::path::Path, args: &[&str]) -> Result<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}

/// `imkr fleet NAME --diff`: what each agent of the fleet changed since
/// it started from `base`.
fn fleet_diff(main: &std::path::Path, name: &str, base: &str) -> Result<()> {
    let start = git(main, &["rev-parse", "--verify", base])
        .with_context(|| format!("no fleet {name} in this repository"))?;
    for i in 1.. {
        let member = format!("{name}-{i}");
        let Ok(crate::worktree::Info { dir, .. }) = crate::worktree::find(main, &member) else {
            break;
        };
        print_row!("== {member}  ({})", dir.display());
        let commits = git(&dir, &["log", "--oneline", &format!("{start}..HEAD")])?;
        if !commits.is_empty() {
            println!("{}", crate::plain::lines(&commits));
        }
        let stat = git(&dir, &["diff", "--stat", &start])?;
        let new = git(&dir, &["ls-files", "--others", "--exclude-standard"])?;
        match (stat.is_empty(), new.is_empty()) {
            (true, true) if commits.is_empty() => println!("  no changes"),
            _ => {
                if !stat.is_empty() {
                    println!("{}", crate::plain::lines(&stat));
                }
                for file in new.lines() {
                    print_row!(" {file} (new)");
                }
            }
        }
        println!();
    }
    print_row!(
        "git -C <dir> diff {} shows one in full",
        &start[..start.len().min(12)]
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user sits where they last typed, not where a terminal last
    /// attached; whoever never typed counts only when nobody did.
    #[test]
    fn the_operator_is_where_the_user_last_typed() {
        let answer = |machine: &str, idle: Option<u64>| serde_json::json!({ "machine": machine, "via": null, "here": false, "idle": idle });
        let picked = freshest(vec![
            answer("desktop", Some(600)),
            answer("workstation", None),
            answer("laptop", Some(3)),
        ]);
        assert_eq!(picked.unwrap()["machine"], "laptop");
        let picked = freshest(vec![answer("desktop", None), answer("laptop", None)]);
        assert_eq!(
            picked.unwrap()["machine"],
            "desktop",
            "the sessions here come first"
        );
        assert!(freshest(vec![answer("", Some(1))]).is_none());
    }

    /// Another machine's answer, read from here: its own user sits at it,
    /// a client from this machine means the user sits here.
    #[test]
    fn another_machines_operator_is_read_from_here() {
        let there =
            serde_json::json!({ "machine": "omarchy", "via": null, "here": true, "idle": 4 });
        let seen = seen_from_here("workstation", there, "laptop");
        assert_eq!(seen["machine"], "workstation");
        assert_eq!(seen["here"], false);
        assert_eq!(seen["idle"], 4);
        let ours = serde_json::json!({ "machine": "laptop", "via": "workstation", "here": false, "idle": 2 });
        let seen = seen_from_here("workstation", ours, "laptop");
        assert_eq!(seen["machine"], "laptop");
        assert_eq!(seen["here"], true);
        assert!(
            seen["via"].is_null(),
            "via named the way to workstation, not here"
        );
    }
}
