//! `imkr msg`, `cp`, `overdue` and `outbox`: messages between agents.

use std::io::{IsTerminal, Read, Write};

use anyhow::{Context, Result, bail};

use crate::client;
use crate::layout::PaneId;
use crate::plain::print_row;
use crate::protocol::{self, Request};

use super::msg_wait::{self, Outcome};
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
    let mut options = Vec::new();
    let mut resolved = Vec::new();
    // Where ssh goes for that machine scp goes too.
    let mut at = |host: &str, path: &str| -> Result<String> {
        crate::machines::say_where(host);
        let (its, host) = crate::machines::scp_to(host)?;
        options.extend(its);
        Ok(format!("{host}:{path}"))
    };
    for arg in args {
        let Some(address) = arg.strip_prefix('@') else {
            match arg.split_once(':').filter(|(host, _)| !host.contains('/')) {
                Some((host, path)) => {
                    remote = true;
                    resolved.push(at(host, path)?);
                }
                None => resolved.push(arg.clone()),
            }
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
                resolved.push(at(&host, &path)?);
            }
            None => resolved.push(path),
        }
    }
    let program = if remote { "scp" } else { "cp" };
    let mut command = std::process::Command::new(program);
    command.arg("-rp").args(&options).args(&resolved);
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
///
/// With `--wait` stdout is the answer alone, and the exit code says how it
/// ended: 0 answered, 1 failed or never arrived, `msg_wait::ASKS` when the
/// agent asks something, the question on stdout. Everything else goes to
/// stderr.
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
    let given = super::take_from(&mut rest)?;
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
    if machine.is_some() {
        super::refuse_to_pass_on(&from)?;
    }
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
        tell(wait, &crate::contacts::send(&contact, &to, &text, &from)?);
        if mine {
            note_sent(&rest[0], &text);
        }
        return no_waiting(wait);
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
    let since = crate::persist::now() * 1000;
    let reply = client::request_at(
        &socket,
        Request::Message {
            to: who.clone(),
            text,
            from,
        },
    )?;
    tell(wait, &receipt(&reply));
    if let Some(why) = reply["unkept"].as_str() {
        eprintln!("it would be lost should imkr's server there crash now: {why}");
    }
    if reply["board"].as_bool() == Some(true) {
        return no_waiting(wait);
    }
    let pane = PaneId::try_from(reply["pane"].as_u64().unwrap_or_default()).unwrap_or_default();
    if confirm {
        confirm_arrival(
            &socket,
            pane,
            reply["seq"].as_u64().unwrap_or_default(),
            wait,
        )?;
    }
    if wait {
        return end_with(&msg_wait::answer(&socket, pane, &reply, since)?);
    }
    Ok(())
}

/// Says `line` about the message on its way: on stderr when stdout is for
/// the answer.
fn tell(wait: bool, line: &str) {
    if wait {
        eprintln!("{line}");
    } else {
        println!("{line}");
    }
}

/// The end of an `imkr msg` that sent its message where no answer can be
/// waited for: a failure for whoever asked for one.
fn no_waiting(wait: bool) -> Result<()> {
    if wait {
        bail!("sent, but there is no waiting for an answer: it comes as a message of its own");
    }
    Ok(())
}

/// Prints what waiting brought and ends with the exit code that says so.
fn end_with(outcome: &Outcome) -> Result<()> {
    match outcome {
        Outcome::Answered(text) => println!("{text}"),
        Outcome::Asks(question) => {
            println!("{question}");
            eprintln!("it asks something: exit code {}", msg_wait::ASKS);
            std::io::stdout().flush()?;
            std::process::exit(msg_wait::ASKS);
        }
    }
    Ok(())
}

/// How the line begins that says what became of a message a server took.
const RECEIPTS: [&str; 4] = [
    "noted on the board of pane",
    "waiting for pane",
    "typed into pane",
    "delivered to pane",
];

/// The line that says what became of a message, by the server's `reply`.
///
/// Never "delivered" for something that has only been written: a receipt
/// that promised a delivery which never happened is what made two of the
/// user's decisions vanish once.
fn receipt(reply: &serde_json::Value) -> String {
    let pane = reply["pane"].as_u64().unwrap_or_default();
    let is = |what: &str| reply[what].as_bool() == Some(true);
    let [board, waiting, typed, delivered] = RECEIPTS;
    if is("board") {
        // A bee's done: the keeper's message pane shows it, its
        // conversation gets one line for all of them later.
        format!("{board} {pane}, not put into its conversation")
    } else if is("queued") {
        let why = reply["why"]
            .as_str()
            .unwrap_or("it is busy or asking something");
        format!(
            "{waiting} {pane}: {why} — not arrived yet. `imkr mail --follow` shows what \
             becomes of it, and you are told if it has not arrived in ten minutes."
        )
    } else if is("agent") {
        format!(
            "{typed} {pane}, not confirmed yet: its agent has to take the line. \
             `imkr msg --confirm` waits for its own word."
        )
    } else {
        format!("{delivered} {pane}")
    }
}

/// Whether what `imkr msg` printed on another machine shows that a server
/// there took the message.
fn has_receipt(printed: &str) -> bool {
    printed
        .lines()
        .any(|line| RECEIPTS.iter().any(|receipt| line.starts_with(receipt)))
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
    crate::machines::say_where(machine);
    let sent = if wait {
        answer_elsewhere(machine, &args, to, &text)
    } else {
        client::remote_output(machine, &args, &text)
            .map(|out| print!("{}", crate::plain::output(&out)))
    };
    match sent {
        Ok(()) => {}
        Err(e) if e.downcast_ref::<client::RemoteRejected>().is_some() => return Err(e),
        // It may have arrived: queued, it could come twice.
        Err(e) if client::may_have_happened(&e) => return Err(may_have_arrived(&e, to)),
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
                returned: None,
            })?;
            // Said as the success it is: agents read "failed" in an ssh
            // error first and gave up on a message that did arrive.
            let queued = format!(
                "queued for {to}: {machine} picks it up from here within a minute while its \
                 imkr runs, nothing more to do; if it cannot be delivered there, `imkr outbox` \
                 says so (no direct way there: {})",
                e.to_string().lines().last().unwrap_or("").trim()
            );
            tell(wait, &queued);
            if let Some(why) = crate::machines::why_it_fetches_nothing(machine) {
                eprintln!("imkr: {machine} cannot fetch it as things are: {why}");
            }
            return no_waiting(wait);
        }
    }
    Ok(())
}

/// What to say when `e` leaves open whether the message for `to` arrived.
fn may_have_arrived(e: &anyhow::Error, to: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "{e}, so it is not known whether the message arrived. It is not sent again: \
         `imkr read {to}` shows the agent"
    )
}

/// Runs `imkr msg --wait` (`args`) on `machine` and ends as it does there:
/// what it printed, and its exit code.
///
/// An error other than `RemoteRejected`, unless it `may_have_happened`,
/// means the message never got there and can go another way. One that did must not: when the connection
/// breaks while waiting, the message has arrived and would come twice.
fn answer_elsewhere(machine: &str, args: &[&str], to: &str, text: &str) -> Result<()> {
    let taken = |why: &str| {
        client::RemoteRejected(format!(
            "{machine} has the message, it is not sent again, but its answer did not come back: \
             {why}. `imkr read {to}` shows the agent"
        ))
    };
    let Some(output) = client::remote_ended(machine, args, text, Some(msg_wait::ELSEWHERE_WITHIN))?
    else {
        return Err(taken("nothing came for too long").into());
    };
    let printed = crate::plain::output(&String::from_utf8_lossy(&output.stdout));
    let said = crate::plain::output(&String::from_utf8_lossy(&output.stderr));
    match output.status.code() {
        Some(0) => {
            eprint!("{said}");
            print!("{printed}");
            Ok(())
        }
        Some(code) if code != client::SSH_FAILED => {
            eprint!("{said}");
            print!("{printed}");
            std::io::stdout().flush()?;
            std::process::exit(code);
        }
        // An older imkr there gives its receipt on stdout.
        _ if has_receipt(&said) || has_receipt(&printed) => {
            Err(taken(said.lines().last().unwrap_or("the connection broke")).into())
        }
        _ => bail!("{machine}: {}", said.trim()),
    }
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
fn confirm_arrival(socket: &std::path::Path, pane: PaneId, seq: u64, wait: bool) -> Result<()> {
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
            tell(
                wait,
                &format!("confirmed: pane {pane} fetched it through its own hook"),
            );
            return Ok(());
        }
        if about("confirmed") {
            tell(
                wait,
                &format!("confirmed: pane {pane} took it, by its own word"),
            );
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

/// `imkr outbox`: the messages waiting here for machines out of reach;
/// and those that came back from there undelivered; `imkr outbox take MACHINE`
/// hands that machine its own, as JSON.
pub fn outbox(args: &[String]) -> Result<()> {
    match args {
        [cmd, machine] if cmd == "take" => {
            // Through the gate a machine gets its own, whatever it asked
            // for: its name there can be news here.
            let taken = match super::held_for_caller()? {
                Some(held) => client::take_outbox(held),
                None => client::take_outbox(crate::machines::is_held_for_name(machine)),
            };
            println!("{}", serde_json::to_string(&taken)?);
            Ok(())
        }
        // From the machine that picked it up, the message on stdin.
        [cmd] if cmd == "returned" => {
            let message: client::OutboxMessage = serde_json::from_reader(std::io::stdin())?;
            // Through the gate only what was for that machine.
            if let Some(held) = super::held_for_caller()?
                && !held(&message.machine)
            {
                bail!("only the machine a message is for brings it back");
            }
            client::take_back(message)
        }
        [] => {
            let mut messages = client::outbox();
            // What is held for others is not for a machine let in here.
            if let Some(held) = super::held_for_caller()? {
                messages.retain(|(_, message)| held(&message.machine));
            }
            for (_, message) in &messages {
                let to = format!(
                    "{}:{}/{} from {}: {}",
                    message.machine,
                    message.session.as_deref().unwrap_or("default"),
                    message.who,
                    message.from,
                    message.text.lines().next().unwrap_or("")
                );
                match &message.returned {
                    Some(why) => {
                        print_row!("came back, for {to}");
                        print_row!("  {why}");
                    }
                    None => print_row!("for {to}"),
                }
            }
            if messages.is_empty() {
                println!("the outbox is empty");
            }
            Ok(())
        }
        _ => bail!("usage: imkr outbox [take MACHINE]"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{has_receipt, receipt};

    /// What is not recognised goes into the outbox when the connection
    /// breaks, and arrives twice.
    #[test]
    fn every_receipt_is_known_as_one() {
        for reply in [
            json!({"pane": 3, "board": true}),
            json!({"pane": 3, "queued": true, "why": "you are typing", "agent": true}),
            json!({"pane": 3, "queued": false, "agent": true}),
            json!({"pane": 3, "queued": false, "agent": false}),
        ] {
            let line = receipt(&reply);
            assert!(line.contains("pane 3"), "{line}");
            assert!(has_receipt(&format!("motd\n{line}\n")), "{line}");
        }
        assert!(!has_receipt(
            "ssh: connect to host box port 22: No route to host"
        ));
    }
}
