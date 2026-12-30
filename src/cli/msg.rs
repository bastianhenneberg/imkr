//! `imkr msg`, `cp`, `overdue` and `outbox`: messages between agents.

use std::io::{IsTerminal, Read};

use anyhow::{Context, Result, bail};

use crate::client;
use crate::layout::PaneId;
use crate::protocol::{self, Request};

use super::{
    own_address, parse_address, refuse_unknown_options, split_text, take_flag, take_value,
    wants_help,
};

/// The working directory of the pane `address` means (as for `msg`): on
/// which machine (`None`: this one) and where.
fn pane_dir(address: &str) -> Result<(Option<String>, String)> {
    let (machine, session, who) = parse_address(address)?;
    let panes: serde_json::Value = match &machine {
        Some(host) => {
            let session = session
                .clone()
                .unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned());
            let text = client::remote_output(host, &["-s", &session, "list", "--json"], "")?;
            serde_json::from_str(&text).context("no pane list from there")?
        }
        None => match &session {
            Some(name) => {
                if !protocol::sessions().contains(name) {
                    bail!("no session {name} here");
                }
                client::request_at(&protocol::session_socket(name)?, Request::List)?
            }
            None => client::request(Request::List)?,
        },
    };
    let wanted = who.to_lowercase();
    let found = panes.as_array().into_iter().flatten().find(|p| {
        p["pane"].as_u64().map(|n| n.to_string()) == Some(who.clone())
            || p["name"].as_str().map(str::to_lowercase).as_deref() == Some(wanted.as_str())
            || p["program"].as_str().map(str::to_lowercase).as_deref() == Some(wanted.as_str())
    });
    let dir = found
        .and_then(|p| p["cwd"].as_str())
        .with_context(|| format!("no pane {address} with a directory"))?;
    Ok((machine, dir.to_owned()))
}

/// `imkr cp SOURCE… DEST`: copies files like scp; any of them may be
/// `machine:path`, or `@pane` (`@3`, `@api/claude`, `@server:api/claude`)
/// for the directory that pane works in, with `@pane/sub/path` below it.
pub fn cp(args: &[String]) -> Result<()> {
    if args.len() < 2 {
        bail!("usage: imkr cp SOURCE… DEST   (machine:path, or @pane for its directory)");
    }
    let mut remote = false;
    let mut resolved = Vec::new();
    for arg in args {
        let Some(address) = arg.strip_prefix('@') else {
            remote |= arg
                .split_once(':')
                .is_some_and(|(host, _)| !host.contains('/'));
            resolved.push(arg.clone());
            continue;
        };
        // `@api/claude:sub/path`: below the pane's directory.
        let (address, below) = match address.split_once("::") {
            Some((address, below)) => (address, Some(below)),
            None => (address, None),
        };
        let (machine, dir) = pane_dir(address)?;
        let path = match below {
            Some(below) => format!("{}/{below}", dir.trim_end_matches('/')),
            None => format!("{}/", dir.trim_end_matches('/')),
        };
        match machine {
            Some(host) => {
                remote = true;
                resolved.push(format!("{host}:{path}"));
            }
            None => resolved.push(path),
        }
    }
    let program = if remote { "scp" } else { "cp" };
    let mut command = std::process::Command::new(program);
    command.arg("-rp").args(&resolved);
    eprintln!("{program} -rp {}", resolved.join(" "));
    let status = command
        .status()
        .with_context(|| format!("could not run {program}"))?;
    if !status.success() {
        bail!("{program} failed");
    }
    Ok(())
}

/// `imkr msg [--wait] <to> <text>...`
///
/// Sends a message to an agent, here or on another machine. The server
/// types it in once the agent is idle, never into a question, with this
/// pane's address to answer to. `--stdin` reads the text, `--from` keeps
/// the sender when the message is passed on over ssh.
pub fn msg(args: &[String]) -> Result<()> {
    const USAGE: &str =
        "usage: imkr msg [--wait] [--confirm] <to> [--] <text>... (or the text on stdin)";
    if wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let (mut rest, after) = split_text(args);
    let wait = take_flag(&mut rest, "--wait");
    let confirm = take_flag(&mut rest, "--confirm");
    let stdin = take_flag(&mut rest, "--stdin");
    let given = take_value(&mut rest, "--from")?;
    refuse_unknown_options(&rest, USAGE)?;
    rest.extend(after);
    // Sent from a pane here (not passed on for one elsewhere): its session
    // notes it for the orchestration view.
    let mine = given.is_none();
    let from = given.unwrap_or_else(own_address);
    let Some((to, words)) = rest.split_first() else {
        bail!(USAGE);
    };
    // Without words a piped text is the message, e.g. a long one from a file.
    let text = if stdin || (words.is_empty() && !std::io::stdin().is_terminal()) {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        text
    } else {
        words.join(" ")
    };
    if text.trim().is_empty() {
        bail!(USAGE);
    }
    let (machine, session, who) = parse_address(to)?;
    // Another person's imkr: through its remote server (`imkr remote`), never ssh.
    if let Some(contact) = machine.as_deref().and_then(crate::contacts::find) {
        if crate::machines::is_machine(&contact.name) {
            bail!(
                "{0} is both a contact and one of your machines, so nothing was sent: end the \
                 contact (`imkr connect rm {0}`) and pair again, with `--name` for another name, \
                 or give the machine another `name` in its config",
                contact.name
            );
        }
        let to = match &session {
            Some(session) => format!("{session}/{who}"),
            None => who.clone(),
        };
        println!("{}", crate::contacts::send(&contact, &to, &text, &from)?);
        if mine {
            note_sent(&rest[0], &text);
        }
        if wait {
            println!("not waiting for an answer: it comes as a message of its own");
        }
        return Ok(());
    }
    if let Some(machine) = machine {
        if mine {
            note_sent(to, &text);
        }
        return msg_elsewhere(&machine, session, &who, to, text, from, wait);
    }
    let socket = match &session {
        Some(session) => protocol::session_socket(session)?,
        None => protocol::socket_path()?,
    };
    if mine {
        note_sent(to, &text);
    }
    let reply = client::request_at(
        &socket,
        Request::Message {
            to: who.clone(),
            text,
            from,
        },
    )?;
    let pane = PaneId::try_from(reply["pane"].as_u64().unwrap_or_default()).unwrap_or_default();
    let seq = reply["seq"].as_u64().unwrap_or_default();
    // Never say "delivered" for something that has only been written: a
    // receipt that promised a delivery which never happened is what made
    // two of the user's decisions vanish once.
    if reply["board"].as_bool() == Some(true) {
        // A bee's done: the keeper's message pane shows it, its
        // conversation gets one line for all of them later.
        println!("noted on the board of pane {pane}, not put into its conversation");
        return Ok(());
    }
    if reply["queued"].as_bool() == Some(true) {
        let why = reply["why"]
            .as_str()
            .unwrap_or("it is busy or asking something");
        println!(
            "waiting for pane {pane}: {why} — not arrived yet. `imkr mail --follow` shows what \
             becomes of it, and you are told if it has not arrived in ten minutes."
        );
    } else if reply["agent"].as_bool() == Some(true) {
        println!(
            "typed into pane {pane}, not confirmed yet: its agent has to take the line. \
             `imkr msg --confirm` waits for its own word."
        );
    } else {
        println!("delivered to pane {pane}");
    }
    if confirm {
        confirm_arrival(&socket, pane, seq)?;
    }
    if wait {
        wait_for_answer(&socket, pane)?;
    }
    Ok(())
}

/// `imkr msg` to an agent on another machine: over ssh, or into the outbox
/// when that machine is out of reach from here.
fn msg_elsewhere(
    machine: &str,
    session: Option<String>,
    who: &str,
    to: &str,
    text: String,
    from: String,
    wait: bool,
) -> Result<()> {
    let session = session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned());
    let mut args = vec!["-s", &session, "msg", "--stdin", "--from", &from];
    if wait {
        args.push("--wait");
    }
    args.push(who);
    match client::remote_output(machine, &args, &text) {
        Ok(out) => print!("{out}"),
        Err(e) if e.downcast_ref::<client::RemoteRejected>().is_some() => return Err(e),
        // Out of reach from here, e.g. a laptop seen from a server: it
        // picks the message up when it next asks this machine.
        Err(e) => {
            client::queue_outbox(&client::OutboxMessage {
                machine: machine.to_owned(),
                session: Some(session.clone()),
                who: who.to_owned(),
                text,
                from,
                at: crate::persist::now(),
            })?;
            // Said as the success it is: agents read "failed" in an ssh
            // error first and gave up on a message that did arrive.
            println!(
                "queued for {to}: {machine} picks it up from here within a minute while its \
                 imkr runs, nothing more to do (no direct way there: {})",
                e.to_string().lines().last().unwrap_or("").trim()
            );
            if wait {
                println!("not waiting for an answer: it comes as a message of its own");
            }
        }
    }
    Ok(())
}

/// `imkr overdue <pane> --to ADDRESS --why TEXT` (message text on stdin)
///
/// Says in this session that a message its pane `pane` sent has not
/// arrived. The far end of `App::tell_sender` over ssh — not a
/// command to use by hand, and quiet like the other hook-side commands: a
/// notice must never be the thing that breaks.
pub fn overdue(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr overdue <pane> --to ADDRESS --why TEXT (text on stdin)";
    let mut rest = args.to_vec();
    let to = take_value(&mut rest, "--to")?.unwrap_or_default();
    let why = take_value(&mut rest, "--why")?.unwrap_or_default();
    let [pane] = rest.as_slice() else {
        bail!(USAGE);
    };
    let pane: PaneId = pane.parse().context(USAGE)?;
    let mut text = String::new();
    if !std::io::stdin().is_terminal() {
        std::io::stdin().read_to_string(&mut text)?;
    }
    client::request(Request::Overdue {
        pane,
        to,
        text,
        why,
    })?;
    Ok(())
}

/// Tells the session of the pane this runs in that its agent sent `to` a
/// message, for the orchestration view. Older servers do not know the
/// request, and outside imkr there is no pane: never an error.
pub(crate) fn note_sent(to: &str, text: &str) {
    let Some(pane) = std::env::var("IMKR_PANE")
        .ok()
        .and_then(|p| p.parse::<PaneId>().ok())
    else {
        return;
    };
    let _ = client::request(Request::Sent {
        pane,
        to: to.to_owned(),
        text: text.to_owned(),
    });
}

/// How long `imkr msg --confirm` waits for the agent's own word, in
/// seconds. A little longer than the server's `MAIL_OVERDUE`, so that the
/// server has said the message is overdue before this gives up: then the
/// reason printed here is the server's, not a guess of this process.
const CONFIRM_WITHIN: u64 = 630;

/// Waits until the message `seq` for `pane` has provably arrived, and fails
/// if it has not.
///
/// Arrived means the agent's own word: its hook fetched the message
/// (`taken`), or it submitted a prompt carrying what was typed in
/// (`confirmed`). Anything else — still waiting, typed in and never taken —
/// is not an arrival, and a caller that asked to be sure gets a non-zero
/// exit instead of a promise.
fn confirm_arrival(socket: &std::path::Path, pane: PaneId, seq: u64) -> Result<()> {
    let start = std::time::Instant::now();
    loop {
        let state = client::request_at(socket, Request::Mail { who: None })?;
        let empty = Vec::new();
        let notes = state["notes"].as_array().unwrap_or(&empty);
        let about = |what: &str| {
            notes
                .iter()
                .any(|n| n["about"].as_u64() == Some(seq) && n["what"].as_str() == Some(what))
        };
        if about("taken") {
            println!("confirmed: pane {pane} fetched it through its own hook");
            return Ok(());
        }
        if about("confirmed") {
            println!("confirmed: pane {pane} took it, by its own word");
            return Ok(());
        }
        if let Some(note) = notes
            .iter()
            .find(|n| n["about"].as_u64() == Some(seq) && n["what"].as_str() == Some("overdue"))
        {
            bail!(
                "NOT arrived at pane {pane}: {}",
                note["why"].as_str().unwrap_or("it is overdue")
            );
        }
        if start.elapsed() >= std::time::Duration::from_secs(CONFIRM_WITHIN) {
            bail!("NOT arrived at pane {pane} within {CONFIRM_WITHIN}s, and nothing says why");
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

/// Waits until the agent in `pane` has taken up a message and finished,
/// then prints the end of its screen.
fn wait_for_answer(socket: &std::path::Path, pane: PaneId) -> Result<()> {
    let state = |socket: &std::path::Path| -> Result<Option<String>> {
        let panes = client::request_at(socket, Request::List)?;
        let entry = panes
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["pane"].as_u64() == Some(pane as u64))
            .with_context(|| format!("pane {pane} is gone"))?;
        Ok(entry["state"].as_str().map(str::to_owned))
    };
    let start = std::time::Instant::now();
    let mut started = false;
    loop {
        let now = state(socket)?;
        match now.as_deref() {
            Some("working") => started = true,
            Some("blocked") if started => {
                println!("pane {pane} is asking something, see it with `imkr read --pane {pane}`");
                break;
            }
            Some("failed") if started => {
                bail!("pane {pane} stopped with an error, see it with `imkr read --pane {pane}`")
            }
            // Never an agent, or done with it.
            None if start.elapsed() > std::time::Duration::from_secs(5) => break,
            Some("idle" | "done") if started => break,
            _ => {}
        }
        if start.elapsed() > std::time::Duration::from_mins(30) {
            bail!("pane {pane} did not finish in 30 minutes");
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let screen = client::request_at(
        socket,
        Request::Read {
            pane,
            lines: Some(40),
            styled: false,
            as_shown: false,
        },
    )?;
    println!("{}", screen["text"].as_str().unwrap_or_default());
    Ok(())
}

/// `imkr outbox`: the messages waiting here for machines out of reach;
/// `imkr outbox take MACHINE` hands that machine its own, as JSON.
pub fn outbox(args: &[String]) -> Result<()> {
    match args {
        [cmd, machine] if cmd == "take" => {
            println!("{}", serde_json::to_string(&client::take_outbox(machine))?);
            Ok(())
        }
        [] => {
            let dir = crate::persist::state_dir()?.join("outbox");
            let mut count = 0;
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let Some(message) = std::fs::read_to_string(entry.path())
                    .ok()
                    .and_then(|t| serde_json::from_str::<client::OutboxMessage>(&t).ok())
                else {
                    continue;
                };
                count += 1;
                println!(
                    "for {}:{}/{} from {}: {}",
                    message.machine,
                    message.session.as_deref().unwrap_or("default"),
                    message.who,
                    message.from,
                    message.text.lines().next().unwrap_or("")
                );
            }
            if count == 0 {
                println!("the outbox is empty");
            }
            Ok(())
        }
        _ => bail!("usage: imkr outbox [take MACHINE]"),
    }
}
