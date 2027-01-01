//! `imkr send`: typing into a pane.

use std::io::Read;

use anyhow::{Context, Result, bail};

use crate::client;
use crate::layout::PaneId;
use crate::protocol::Request;

use super::{
    own_address, refuse_unknown_options, short, split_text, take_flag, take_value, wants_help,
};

/// `imkr send --pane N [--no-enter] [--stdin] [--append | --clear]
/// [--from ADDRESS] <text>...`, with `--stdin` the text as it comes, e.g.
/// an answer sent through ssh.
///
/// Refuses, typing nothing, when something unsent stands in the pane's
/// input line — by default, because a check one has to
/// remember is no check. `--append` types after it as before, `--clear`
/// throws it away first and sends nothing of it (alone: only that).
/// `--for-the-user` is for the board and `imkr remote` reaching another machine
/// over ssh. From inside a pane it is an agent asking, and an agent does not
/// answer for the user.
fn for_the_user_refused(inside_a_pane: bool) -> Option<&'static str> {
    inside_a_pane.then_some(
        "--for-the-user is how the board and imkr remote type the user's own answer \
         on another machine; from inside a pane it is refused — a question about \
         rights is the user's to answer",
    )
}

pub fn send(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr send --pane N [--no-enter] [--stdin] \
                         [--append | --clear] [--from ADDRESS] [--] <text>...\n       \
                         imkr send --pane N --key NAME[,NAME...] [--from ADDRESS]";
    // Before anything else: `--help` was typed into the own pane.
    if wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let (mut rest, after) = split_text(args);
    // Only `--pane`, never `$IMKR_PANE`: see `send_needs_a_pane`.
    let pane = take_value(&mut rest, "--pane")?;
    let enter = !take_flag(&mut rest, "--no-enter");
    let append = take_flag(&mut rest, "--append");
    let clear = take_flag(&mut rest, "--clear");
    let stdin = take_flag(&mut rest, "--stdin");
    let given = super::take_from(&mut rest)?;
    // Not in the usage on purpose: the board and `imkr remote` pass it when they
    // type the user's answer on another machine over ssh, where the answer
    // would otherwise count as an agent's and be refused at a rights question.
    let for_the_user = take_flag(&mut rest, "--for-the-user");
    // Nor this one: `imkr remote` passes it on for what is typed in a
    // conversation, which does not show a dialog of the agent.
    let no_dialog = take_flag(&mut rest, "--no-dialog");
    // Named keys for a menu or dialog; several as `--key a,b` or
    // `--key a --key b`.
    let mut keys = Vec::new();
    while let Some(named) = take_value(&mut rest, "--key")? {
        keys.extend(
            named
                .split(',')
                .map(|k| k.trim().to_lowercase())
                .filter(|k| !k.is_empty()),
        );
    }
    // Before `own_address`, which already asks the session.
    refuse_unknown_options(&rest, USAGE)?;
    let pane: PaneId = match pane {
        Some(v) => v
            .parse()
            .with_context(|| format!("{v:?} is not a pane number"))?,
        None => bail!(send_needs_a_pane(
            std::env::var("IMKR_PANE").ok().as_deref()
        )),
    };
    if for_the_user && let Some(why) = for_the_user_refused(std::env::var_os("IMKR_PANE").is_some())
    {
        bail!(why);
    }
    if append && clear {
        bail!("--append keeps what stands in the input line, --clear throws it away: one of them");
    }
    let from = given.unwrap_or_else(own_address);
    if !keys.is_empty() {
        if stdin || append || clear || !enter || !after.is_empty() || !rest.is_empty() {
            bail!(
                "--key types keys and nothing else: no text, --stdin, --append, --clear or --no-enter with it"
            );
        }
        client::request(Request::Keys {
            pane,
            keys: keys.clone(),
            from: Some(from),
            for_the_user,
            no_dialog,
        })
        .map_err(|e| anyhow::anyhow!(older_without_keys(&e.to_string())))?;
        println!("typed {} into pane {pane}", keys.join(" "));
        return Ok(());
    }
    let text = if stdin {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        text
    } else {
        rest.extend(after);
        rest.join(" ")
    };
    if clear {
        clear_input(pane, &from)?;
        if text.is_empty() {
            println!("cleared the input line of pane {pane}, nothing sent");
            return Ok(());
        }
    } else if text.is_empty() && !enter {
        bail!(USAGE);
    }
    let reply = client::request(Request::Send {
        pane,
        text,
        enter,
        guard: !append,
        clear: false,
        no_rights: !for_the_user,
        no_dialog,
        from: Some(from),
    })?;
    if !append && reply.get("guarded").is_none() {
        eprintln!(
            "imkr: this session runs an older imkr, which typed without looking at the \
             input line first — `imkr update` brings it up to date"
        );
    }
    Ok(())
}

/// An error of `send --key`, with the hint an older server needs: it does
/// not know the request and typed nothing.
fn older_without_keys(error: &str) -> String {
    if error.contains("unknown variant") || error.contains("keys") && error.contains("cmd") {
        format!(
            "{error}\nthis session runs an older imkr without `send --key`, nothing was typed — `imkr update` brings it up to date"
        )
    } else {
        error.to_owned()
    }
}

/// Why `imkr send` without `--pane` is refused, naming what changed: up
/// to v0.21.114 it filled a missing `--pane` from `$IMKR_PANE`, which
/// every pane has — so a forgotten `--pane` (or `imkr send --help`)
/// typed the text into the caller's own pane and pressed Enter, where
/// an agent reads it as the user's message. Counted before
/// removing it: no caller used that on purpose. `own` is `$IMKR_PANE`.
fn send_needs_a_pane(own: Option<&str>) -> String {
    let own = match own {
        Some(pane) => format!(" (your own pane would be --pane {pane})"),
        None => String::new(),
    };
    format!(
        "which pane? use --pane N{own}. imkr send no longer falls back to $IMKR_PANE: \
         up to v0.21.114 a missing --pane meant your own pane, so a forgotten --pane \
         typed the text into it with Enter — removed on purpose"
    )
}

/// How long `imkr send --clear` waits for the input line to be empty.
const CLEAR_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

/// Empties the input line of `pane` without sending anything,
/// and reads it back until it is seen empty: the keys are only keys, and
/// a program that takes them differently must not leave the caller
/// believing the line is empty.
fn clear_input(pane: PaneId, from: &str) -> Result<()> {
    // Each reply says what stood there BEFORE its keys went in, so an
    // empty one means the keys of the round before did it.
    let start = std::time::Instant::now();
    loop {
        let reply = client::request(Request::Send {
            pane,
            text: String::new(),
            enter: false,
            guard: false,
            clear: true,
            no_rights: true,
            no_dialog: false,
            from: Some(from.to_owned()),
        })?;
        let Some(standing) = reply.get("input") else {
            bail!(
                "this session runs an older imkr, which cannot clear an input line — `imkr update`"
            );
        };
        let Some(standing) = standing.as_str() else {
            bail!("imkr cannot see the input line of pane {pane}, so it cleared nothing");
        };
        if standing.is_empty() {
            return Ok(());
        }
        if start.elapsed() > CLEAR_WITHIN {
            bail!(
                "the input line of pane {pane} is still not empty, nothing was sent: «{}»",
                short(standing, 60)
            );
        }
        // Time for the program to take the keys and draw the line again.
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The board and imkr remote answer for the user over ssh, where no pane
    /// is set; an agent in a pane gets no such answer through.
    #[test]
    fn only_a_caller_outside_a_pane_answers_for_the_user() {
        assert!(for_the_user_refused(false).is_none());
        assert!(for_the_user_refused(true).unwrap().contains("refused"));
    }
}
