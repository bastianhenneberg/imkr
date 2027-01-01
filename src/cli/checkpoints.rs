//! `imkr checkpoints`: list, diff and restore (`crate::checkpoint`).

use std::path::Path;

use anyhow::{Result, bail};

use super::ask;
use crate::agent::AgentState;
use crate::checkpoint::{self, Restore};
use crate::client;
use crate::plain::print_row;
use crate::protocol::{self, Request};

const USAGE: &str = "usage: imkr checkpoints [ls] | diff N [-- PATH...] | \
                     restore N [--yes] [-- PATH...]; with several agents NAME:N";

/// How many files a restore names before it only counts them.
const FILES_SHOWN: usize = 30;

pub fn checkpoints(args: &[String]) -> Result<()> {
    let here = std::env::current_dir()?;
    let (options, paths) = match args.iter().position(|a| a == "--") {
        Some(i) => (&args[..i], &args[i + 1..]),
        None => (args, &[][..]),
    };
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    match options.as_slice() {
        [] | ["ls"] if paths.is_empty() => {
            print!("{}", checkpoint::list(&here)?);
            Ok(())
        }
        ["diff", wanted] => checkpoint::diff(&here, &checkpoint::find(&here, wanted)?, paths),
        ["restore", wanted] => restore(&here, wanted, paths, false),
        ["restore", wanted, "--yes"] | ["restore", "--yes", wanted] => {
            restore(&here, wanted, paths, true)
        }
        _ => bail!("{USAGE}"),
    }
}

/// Brings the files back. `yes` answers the question, and nothing else:
/// what stands in the way of a restore stands with it too.
fn restore(here: &Path, wanted: &str, paths: &[String], yes: bool) -> Result<()> {
    let checkpoint = checkpoint::find(here, wanted)?;
    let top = checkpoint::top_of(here)?;
    refuse_busy(&top)?;
    let plan = Restore::plan(here, &checkpoint, paths)?;
    if plan.changes.is_empty() {
        print_row!("the files are as in {} already", checkpoint.label());
        return Ok(());
    }
    print_row!("{} in {}:", checkpoint.label(), top.display());
    for change in plan.changes.iter().take(FILES_SHOWN) {
        print_row!("  {change}");
    }
    if let Some(more) = plan.changes.len().checked_sub(FILES_SHOWN)
        && more > 0
    {
        println!("  and {more} more");
    }
    if !yes && !ask("Bring the files back? Branch, index and commits stay as they are.")? {
        println!("nothing was touched");
        return Ok(());
    }
    // The question may have been open for a while.
    refuse_busy(&top)?;
    let before = plan.run()?;
    println!("done. To undo it: imkr checkpoints restore {before}");
    Ok(())
}

/// Refuses while an agent is in the middle of something in the checkout
/// `top`, the one calling this too: it would go on with files that are not
/// those it has read.
fn refuse_busy(top: &Path) -> Result<()> {
    for session in protocol::sessions() {
        let panes = protocol::session_socket(&session)
            .and_then(|socket| client::request_at(&socket, Request::List));
        let Ok(panes) = panes else {
            eprintln!(
                "session {session} does not answer: see yourself whether an agent works here"
            );
            continue;
        };
        for pane in panes.as_array().into_iter().flatten() {
            let state = pane["state"].as_str().and_then(AgentState::from_name);
            let Some(cwd) = pane["cwd"].as_str().filter(|_| busy(state)) else {
                continue;
            };
            if checkpoint::top_of(Path::new(cwd)).is_ok_and(|other| other == top) {
                bail!(
                    "{} in {session}/{} is {} in this folder: wait until its turn is over, \
                     or stop it. Nothing was touched",
                    pane["program"].as_str().unwrap_or("an agent"),
                    pane["pane"],
                    pane["state"].as_str().unwrap_or("busy"),
                );
            }
        }
    }
    Ok(())
}

/// Whether an agent in `state` goes on with its turn: one that asks does
/// once it is answered.
fn busy(state: Option<AgentState>) -> bool {
    matches!(
        state,
        Some(AgentState::Working | AgentState::Background | AgentState::Blocked)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_agent_between_two_turns_lets_files_be_moved() {
        for state in [
            AgentState::Working,
            AgentState::Background,
            AgentState::Blocked,
        ] {
            assert!(busy(Some(state)), "{state:?}");
        }
        for state in [AgentState::Idle, AgentState::Done, AgentState::Failed] {
            assert!(!busy(Some(state)), "{state:?}");
        }
        assert!(!busy(None));
    }

    #[test]
    fn a_wrong_call_says_how_it_goes() {
        for call in [
            &["restore"][..],
            &["diff"],
            &["restore", "1", "--force"],
            &["ls", "--", "a"],
            &["rm", "1"],
        ] {
            let args: Vec<String> = call.iter().map(ToString::to_string).collect();
            let error = checkpoints(&args).unwrap_err().to_string();
            assert!(error.starts_with("usage:"), "{call:?}: {error}");
        }
    }
}
