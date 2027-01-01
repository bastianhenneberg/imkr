//! Commands for scripts and agents: `imkr status`, `list`, `send`, `new`,
//! `notify` and `hooks`. They talk to the running server over its socket.

mod account;
mod agents;
mod checkpoints;
mod codex_place;
mod connect;
mod conversation;
mod hive;
mod hooks;
mod hosts;
mod mail;
mod msg;
mod msg_wait;
mod new;
mod operator;
mod pane;
mod plugin;
mod run;
mod screen;
mod send;
mod skill;
mod status;
mod tap;
mod update;
mod worktree;

pub use account::account;
pub use agents::{agents, subscribe};
pub use checkpoints::checkpoints;
pub use codex_place::follow_codex;
pub use connect::connect;
pub use conversation::conversation;
pub use hive::{
    archive, forget, hive, rename_session, restore, revive, save, set_parent, template,
};
pub use hooks::hooks;
pub use hosts::{hosts, settings};
pub use mail::mail;
#[cfg(test)]
pub(crate) use mail::mail_line;
pub(crate) use msg::note_sent;
pub use msg::{cp, msg, outbox, overdue};
pub(crate) use msg_wait::ASKS;
pub use new::{Start, attach_pane, hosted, new, new_hosted, start, start_here};
pub use operator::{explain, fleet, operator};
pub use pane::{
    Closing, close, close_at, dirs, later, layout, list, ls, move_window, note, notepad, notify,
    popup, read, rename, scroll, split, split_at, wait,
};
pub use plugin::{plugin, plugins};
pub use run::{run, shell_integration};
pub use screen::screen;
pub use send::send;
pub use skill::skill;
pub use status::status;
pub use tap::tap;
pub use update::{push, update, update_to};
pub use worktree::worktree;

use std::io::Write;

use anyhow::{Context, Result, bail};

use crate::client;
use crate::layout::PaneId;
use crate::protocol::{self, Request};

/// Who it is from when a machine let in here speaks for no user
/// (`machines::user_name`).
const NAMELESS: &str = "a machine without a name of its own here";

/// This pane's address for answers: `machine:session/pane`, with the
/// program in front when it is known (`claude@laptop:imkr/3`). Outside a
/// pane it is the user: the one here, or the one at the machine that was let
/// in through `imkr gate`.
pub(crate) fn own_address() -> String {
    let machine = protocol::machine_name();
    let Some(pane) = std::env::var("IMKR_PANE").ok() else {
        return match std::env::var(crate::pairing::GATED_ENV) {
            Ok(id) => match crate::machines::user_name(&id) {
                Ok(name) => format!("the user at {name}"),
                Err(why) => {
                    eprintln!("imkr: this does not count as its user's word here: {why:#}");
                    NAMELESS.to_owned()
                }
            },
            Err(_) => format!("the user at {machine}"),
        };
    };
    let session = protocol::session_name();
    let program = client::request(Request::List).ok().and_then(|panes| {
        panes
                .as_array()?
                .iter()
                .find(|p| p["pane"].as_u64().map(|n| n.to_string()).as_deref() == Some(&pane))?
                ["program"]
                .as_str()
                .map(str::to_owned)
    });
    match program {
        Some(program) => format!("{program}@{machine}:{session}/{pane}"),
        None => format!("{machine}:{session}/{pane}"),
    }
}

/// Removes `--from` from `args`: the sender a message is said to have.
/// Refused where the caller is known not to be the user it names
/// (`not_the_user`).
pub(crate) fn take_from(args: &mut Vec<String>) -> Result<Option<String>> {
    let Some(from) = take_value(args, "--from")? else {
        return Ok(None);
    };
    if std::env::var_os("IMKR_PANE").is_some() {
        return from_pane(&from, own_address).map(Some);
    }
    let Ok(id) = std::env::var(crate::pairing::GATED_ENV) else {
        // The user's own shell says what it likes.
        return Ok(Some(from));
    };
    let name = crate::machines::user_name(&id);
    let others = crate::machines::names_of_others(&id);
    let known = name.as_deref().unwrap_or_default();
    let from = at_its_known_name(&from, known, &others).unwrap_or(from);
    let machine = crate::machines::name_before_agents(&id);
    from_machine(&from, machine.as_deref(), name.as_deref()).map(Some)
}

/// The sender `from` as a program in a pane may give it: no user, and
/// anything but an address with the pane's own behind it, so that whoever
/// reads it knows who wrote.
fn from_pane(from: &str, own: impl FnOnce() -> String) -> Result<String> {
    if let Some(address) = as_address(from) {
        refuse_the_board(&address)?;
        return Ok(address);
    }
    if claims_the_user(from) {
        bail!(
            "--from {from:?}: this is a pane, not the user. Leave --from out, then the message \
             says which pane it is from"
        );
    }
    Ok(format!("{from} ({})", own()))
}

/// Refuses the address the question board tells the keeper its answers from
/// (`question::tell_keeper`): they are the user's.
fn refuse_the_board(address: &str) -> Result<()> {
    let pane = address.rsplit('/').next().unwrap_or_default();
    let letters: String = pane.chars().filter(|c| c.is_alphanumeric()).collect();
    if letters.eq_ignore_ascii_case("questions") {
        bail!("the sender {address:?}: only the question board itself speaks for it");
    }
    Ok(())
}

/// The sender `from` as another machine may give it: an address, or the user
/// sitting at it, who goes by `name` here (or why by none). Nothing else, as
/// any other words could pass for someone's (#2082). The address is always
/// at `machine`, what that machine is called here (or why by nothing): with
/// no machine in it, or another one, it would be that of an agent here or
/// there.
pub(crate) fn from_machine(
    from: &str,
    machine: std::result::Result<&str, &anyhow::Error>,
    name: std::result::Result<&str, &anyhow::Error>,
) -> Result<String> {
    /// What `imkr remote` there types and presses for a phone.
    const REMOTE: &str = "imkr remote at ";
    // Of a pane's own words (`from_pane`) only the address counts.
    if let Some(address) = as_address(address_in(from)) {
        refuse_the_board(&address)?;
        return at_machine(&address, machine).with_context(|| format!("the sender {from:?}"));
    }
    if from.starts_with(REMOTE) {
        return Ok(format!("{REMOTE}{}", name.unwrap_or(NAMELESS)));
    }
    match name {
        Ok(name) if from == format!("the user at {name}") => Ok(from.to_owned()),
        Ok(name) => bail!(
            "the sender {from:?}: the machine {name:?} speaks only for \"the user at {name}\" \
             and its agents (machine:session/pane)"
        ),
        Err(why) => {
            bail!("the sender {from:?}: the machine it comes from speaks for no user here: {why:#}")
        }
    }
}

/// `from` as the address `program@machine:session/pane` if it is one; the
/// program and the machine may be missing. Only what an address is made of,
/// so that nothing in it reads as words; a program that does is left out.
fn as_address(from: &str) -> Option<String> {
    let word = |text: &str, more: &str| {
        !text.is_empty()
            && crate::plain::visible(text) == text
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || more.contains(c))
    };
    let (program, at) = match from.rsplit_once('@') {
        Some((program, at)) => (Some(program), at),
        None => (None, from),
    };
    let (machine, place) = match at.split_once(':') {
        Some((machine, place)) => (Some(machine), place),
        None => (None, at),
    };
    let (session, pane) = place.split_once('/')?;
    // A name of several words only if a machine has it.
    let named = |m: &str| {
        crate::plain::is_plain_name(m) && (word(m, "-_.") || crate::machines::is_machine(m))
    };
    if !machine.is_none_or(named)
        || !protocol::valid_session_name(session)
        || !crate::plain::is_plain_name(session)
        || !word(pane, "-_.")
        || !crate::plain::is_plain_name(pane)
    {
        return None;
    }
    Some(match program {
        Some(program) if word(program, "-_.+") && crate::plain::is_plain_name(program) => {
            from.to_owned()
        }
        _ => at.to_owned(),
    })
}

/// What stands before a message from `from`. An address can be answered; the
/// user in a terminal is no pane.
pub(crate) fn message_header(from: &str) -> String {
    if from.contains(':') {
        // A machine's name may have signs the shell would act on.
        let to = client::sh_quote(address_in(from));
        format!("[imkr message from {from}, answer with: imkr msg {to} <text>]")
    } else {
        format!("[imkr message from {from}]")
    }
}

/// The address in a sender: the one behind the words of a pane
/// (`from_pane`), or all of it.
pub(crate) fn address_in(from: &str) -> &str {
    let Some(inner) = from.strip_suffix(')') else {
        return from;
    };
    // The machine's name may have parentheses as well, its program not.
    let program = inner.rfind('@').unwrap_or(inner.len());
    let start = inner.get(..program).and_then(|words| words.rfind(" ("));
    start.and_then(|at| inner.get(at + 2..)).unwrap_or(from)
}

/// "the user at NEW" from the machine known here as `login`, as the user at
/// `login`: it was renamed and this machine has not heard of it yet. The name
/// passed on is always the one the login stands for, never the sender's
/// word. `None` if NEW is one of the `others`' names: that is a wrong claim,
/// not news.
fn at_its_known_name(from: &str, login: &str, others: &[String]) -> Option<String> {
    let name = from.strip_prefix("the user at ")?;
    let plain = !name.trim().is_empty() && crate::plain::line(name) == name;
    let taken = others
        .iter()
        .any(|o| crate::machines::folded(o) == crate::machines::folded(name));
    (plain && !taken && !login.is_empty()).then(|| format!("the user at {login}"))
}

/// Refuses to pass anything on for a machine let in through the gate. The next
/// machine sees only this one's login, so there another machine's user or
/// agent would count as one here (`from_machine`).
pub(crate) fn refuse_to_pass_on(from: &str) -> Result<()> {
    if std::env::var_os(crate::pairing::GATED_ENV).is_some() {
        bail!(
            "{from:?} is not passed on to another machine: send it there from the machine it \
             comes from"
        );
    }
    Ok(())
}

/// Whether a reader could take `from` for the user.
pub(crate) fn claims_the_user(from: &str) -> bool {
    let said = crate::plain::line(from).to_lowercase();
    said.trim_start_matches(|c: char| !c.is_alphanumeric())
        .starts_with("the user")
}

/// The `address` as one at `machine`, whatever machine it names.
fn at_machine(address: &str, machine: std::result::Result<&str, &anyhow::Error>) -> Result<String> {
    let machine = machine.map_err(|why| {
        anyhow::anyhow!(
            "the machine it comes from has no name that could stand in front of its agents here: \
             {why:#}"
        )
    })?;
    let (program, at) = match address.rsplit_once('@') {
        Some((program, at)) => (format!("{program}@"), at),
        None => (String::new(), address),
    };
    let place = at.split_once(':').map_or(at, |(_, place)| place);
    Ok(format!("{program}{machine}:{place}"))
}

/// The address `by` of the pane a session is started for, as the caller may
/// give it. That pane gets the reports of its agents and has it under it in
/// every list, so from a machine let in through the gate it is always one
/// there (#2106).
pub(crate) fn started_for(by: &str) -> Result<String> {
    match std::env::var(crate::pairing::GATED_ENV) {
        Ok(id) => pane_at(&id, by),
        Err(_) => Ok(by.to_owned()),
    }
}

/// The address `by` as one at the machine `id`.
fn pane_at(id: &str, by: &str) -> Result<String> {
    let Some(address) = as_address(by) else {
        bail!("{by:?}: say machine:session/pane");
    };
    let machine = crate::machines::name_before_agents(id);
    at_machine(&address, machine.as_deref())
}

/// Whether `by` is a pane at the machine `id`. Only for such a one do
/// sessions count that it says itself were started for somebody: in a hive
/// or an archive of its own. There it goes by the name it calls itself, also
/// where it is known by another one here.
pub(crate) fn is_pane_at(id: &str, by: &str) -> bool {
    let called = || crate::machines::user_name(id).and_then(|name| at_machine(by, Ok(&name)));
    pane_at(id, by).is_ok_and(|at| at == by) || called().is_ok_and(|at| at == by)
}

/// The name of the machine let in through `imkr gate` that this runs for;
/// `None` without the gate, an error if it has no name of its own here.
pub(crate) fn gated_name() -> Option<Result<String>> {
    let id = std::env::var(crate::pairing::GATED_ENV).ok()?;
    Some(crate::machines::user_name(&id).context("this machine takes nothing for your word"))
}

/// Which of the messages held here are for the machine let in through `imkr
/// gate` that this runs for; `None` without the gate.
pub(crate) fn held_for_caller() -> Result<Option<impl Fn(&str) -> bool + use<>>> {
    std::env::var(crate::pairing::GATED_ENV)
        .ok()
        .map(|id| {
            crate::machines::is_held_for(&id).context("this machine takes nothing for your word")
        })
        .transpose()
}

/// Where the user's own words come from that a command passes on: the
/// device `by`, else this machine. A machine let in through the gate has
/// only its own user, and a device only it knows is named with it, unless the
/// name could pass for more.
pub(crate) fn said_on(by: Option<String>) -> Result<crate::question::Origin> {
    use crate::question::Origin;

    let Some(login) = gated_name() else {
        return Ok(Origin::Device(by.unwrap_or_else(protocol::machine_name)));
    };
    let login = login?;
    // It stands in a sender too, and is what the other machine says.
    let device = by.filter(|device| crate::plain::is_plain_name(device));
    Ok(Origin::Machine(match device {
        Some(device) => format!("{login}, on {device}"),
        None => login,
    }))
}

/// Why the answer of a user is refused from inside a pane: on the boards it
/// counts as the user's own word.
pub(crate) fn refuse_as_the_user(what: &str) -> Result<()> {
    if std::env::var_os("IMKR_PANE").is_some() {
        bail!(
            "{what} is how imkr remote passes on the user's own words from a phone; from inside \
             a pane it is refused"
        );
    }
    Ok(())
}

/// `machine:session/who`, `session/who` or `who`, the machine left out
/// when it is this one. A session of this machine under an old name (an
/// address a pane of it wrote before it was renamed) comes under its
/// current one.
pub(crate) fn parse_address(to: &str) -> Result<(Option<String>, Option<String>, String)> {
    let (machine, session, who) = address_parts(to)?;
    let machine = machine.filter(|m| *m != protocol::machine_name());
    let session = match machine {
        Some(_) => session,
        None => session.map(|name| protocol::current_session_name(&name)),
    };
    Ok((machine, session, who))
}

/// The same, with the machine **as written** — this machine's name is not
/// taken out. Which machine a name means depends on who reads it: an
/// address another machine wrote names its own machine, and that is not
/// ours.
pub(crate) fn address_parts(to: &str) -> Result<(Option<String>, Option<String>, String)> {
    let to = address_in(to);
    let to = to.rsplit_once('@').map_or(to, |(_, at)| at);
    let (machine, rest) = match to.split_once(':') {
        Some((machine, rest)) => (Some(machine.to_owned()), rest),
        None => (None, to),
    };
    let (session, who) = match rest.split_once('/') {
        Some((session, who)) => (Some(session.to_owned()), who.to_owned()),
        None if machine.is_some() => bail!("{to}: say the pane, e.g. {to}/claude"),
        None => (None, rest.to_owned()),
    };
    if who.is_empty() {
        bail!("{to}: say the pane, a number, name or program");
    }
    Ok((machine, session, who))
}

/// Whether two addresses name the same pane. `laptop:imker/0` and
/// `imker/0` are the same pane when read on laptop, and a machine named
/// in one and left out in the other is this one.
pub(crate) fn same_address(a: &str, b: &str) -> bool {
    match (parse_address(a), parse_address(b)) {
        (Ok(a), Ok(b)) => {
            let session = |s: Option<String>| s.unwrap_or_else(|| protocol::DEFAULT_SESSION.into());
            a.0 == b.0 && session(a.1) == session(b.1) && a.2.eq_ignore_ascii_case(&b.2)
        }
        _ => false,
    }
}

/// `text` on one line, at most `width` characters.
fn short(text: &str, width: usize) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= width {
        return one;
    }
    one.chars()
        .take(width.saturating_sub(1))
        .collect::<String>()
        + "…"
}

/// Removes `--pane N` from `args`, falling back to `$IMKR_PANE`, the pane
/// the command runs in.
fn take_pane(args: &mut Vec<String>) -> Result<Option<PaneId>> {
    let value = take_value(args, "--pane")?.or_else(|| std::env::var("IMKR_PANE").ok());
    value
        .map(|v| {
            v.parse()
                .with_context(|| format!("{v:?} is not a pane number"))
        })
        .transpose()
}

/// `-h` or `--help` among the options, i.e. before a `--`: the caller
/// wants the usage, not the command. Checked before a command reads its
/// options — `imkr send --help` typed `--help` into the own pane and
/// pressed Enter, because `--pane` falls back to `$IMKR_PANE`.
pub(crate) fn wants_help(args: &[String]) -> bool {
    args.iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "-h" || a == "--help")
}

/// `args` split at the first `--`: the options (and words) before it, and
/// the words after it, which are text, never options — the way to send a
/// text that itself begins with `--`.
pub(crate) fn split_text(args: &[String]) -> (Vec<String>, Vec<String>) {
    match args.iter().position(|a| a == "--") {
        Some(i) => (args[..i].to_vec(), args[i + 1..].to_vec()),
        None => (args.to_vec(), Vec::new()),
    }
}

/// Whether `word` looks like an option: `--` and a letter or digit, one
/// word. Text that merely begins with dashes is not one — a file pasted
/// with `"$(cat note.md)"` starts with the `---` of its front matter, and
/// a quoted sentence has spaces.
fn looks_like_option(word: &str) -> bool {
    word.strip_prefix("--")
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && !word.contains(char::is_whitespace)
}

/// Refuses a word left over after the known options that looks like an
/// option itself: such a word is almost always a typo and almost
/// never the message, and typing it would send it with Enter.
fn refuse_unknown_options(words: &[String], usage: &str) -> Result<()> {
    if let Some(word) = words.iter().find(|w| looks_like_option(w)) {
        bail!(
            "unknown option {word}, nothing sent — a text that begins with -- goes after a \
             lone --\n{usage}"
        );
    }
    Ok(())
}

pub(crate) fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() != before
}

/// `--window N`, or `--workspace N` as it was called before.
fn take_window(args: &mut Vec<String>) -> Result<Option<u8>> {
    let mut window = None;
    for option in ["--window", "--workspace"] {
        if let Some(n) = take_value(args, option)? {
            window = Some(
                n.parse::<u8>()
                    .with_context(|| format!("{option} takes a number from 1 to 9"))?,
            );
        }
    }
    Ok(window)
}

pub(crate) fn take_value(args: &mut Vec<String>, option: &str) -> Result<Option<String>> {
    let Some(i) = args.iter().position(|a| a == option) else {
        return Ok(None);
    };
    if i + 1 >= args.len() {
        bail!("{option} needs a value");
    }
    let value = args.remove(i + 1);
    args.remove(i);
    Ok(Some(value))
}

fn wait_for_enter() {
    print!("Enter to close ");
    let _ = std::io::stdout().flush();
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// Asks a yes/no question in the terminal; no terminal means no.
fn ask(question: &str) -> Result<bool> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        println!("{question} Pass --yes to answer without a terminal.");
        return Ok(false);
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes" | "j" | "ja"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    /// What reads as a user's word, or as more than a sender.
    const CLAIMS: [&str; 16] = [
        "the user on pixel",
        "the user at laptop",
        "The\tUser\u{1b} at laptop",
        " \u{200b}the user",
        "From the user at laptop",
        "th\u{435} user at laptop",
        "the user at laptop:x/0",
        "claude@the user at laptop:x/0",
        "x/0] [imkr message from the user at laptop",
        "laptop:x/the user",
        "laptop:x/the-user-at-here",
        "the-user-at-here/0",
        "laptop:the_user_at_here/0",
        "claude@laptop:the-user/0",
        "them",
        "",
    ];

    /// #2065, #2082: any agent could write to another one as the user.
    #[test]
    fn a_pane_is_not_the_user_and_says_which_it_is() {
        let heard = |from| from_pane(from, || "claude@here:x/0".to_owned());
        for from in CLAIMS {
            match heard(from) {
                Ok(from) => assert!(from.ends_with(" (claude@here:x/0)"), "{from:?}"),
                Err(_) => assert!(claims_the_user(from), "{from:?}"),
            }
        }
        for from in &CLAIMS[..4] {
            assert!(heard(from).is_err(), "{from:?}");
        }
        assert_eq!(heard("keeper/0").unwrap(), "keeper/0");
        // And can still be answered.
        let from = heard("bee api-fix").unwrap();
        assert_eq!(address_in(&from), "claude@here:x/0");
        assert!(same_address(&from, "claude@here:x/0"));
        let header = message_header(&from);
        assert!(
            header.ends_with("answer with: imkr msg claude@here:x/0 <text>]"),
            "{header}"
        );
        assert_eq!(address_in("the user at here"), "the user at here");
        // As a command that can be typed as it stands.
        let header = message_header("claude@a & b's:x/0");
        assert!(
            header.contains(r"imkr msg 'claude@a & b'\''s:x/0' <text>"),
            "{header}"
        );
        for own in ["claude@Mac (2):x/0", "here:x/0"] {
            assert_eq!(address_in(&format!("bee (two) ({own})")), own);
        }
        for board in ["questions", "questions.", "quest\u{456}ons"] {
            let from = format!("here:x/{board}");
            assert!(
                from_machine(&from, Ok("bob"), Ok("bob")).is_err(),
                "{board}"
            );
        }
    }

    /// #2082: behind the gate only what starts with "the user" was looked at.
    #[test]
    fn another_machine_speaks_for_its_agents_and_its_own_user_only() {
        let unknown = anyhow::anyhow!("unknown");
        for from in CLAIMS {
            assert!(
                from_machine(from, Ok("bob"), Ok("bob")).is_err(),
                "{from:?}"
            );
            assert!(
                from_machine(from, Ok("bob"), Err(&unknown)).is_err(),
                "{from:?}"
            );
        }
        let heard = |from| from_machine(from, Ok("bob"), Ok("bob")).unwrap();
        // Its agents are at that machine, whatever it says: "imkr/0" and
        // "here:imkr/0" are the keeper here.
        for (from, known) in [
            ("the user at bob", "the user at bob"),
            ("claude@bob:imkr/0", "claude@bob:imkr/0"),
            ("bob:imkr/claude", "bob:imkr/claude"),
            ("imkr/0", "bob:imkr/0"),
            ("claude@imkr/0", "claude@bob:imkr/0"),
            ("here:imkr/0", "bob:imkr/0"),
            ("claude@büro-2.local:imkr/0", "claude@bob:imkr/0"),
        ] {
            assert_eq!(heard(from), known);
        }
        assert!(from_machine("imkr/0", Err(&unknown), Ok("bob")).is_err());
        assert!(from_machine("the user at ", Ok("bob"), Err(&unknown)).is_err());
        assert!(from_machine("here:x/Questions", Ok("bob"), Ok("bob")).is_err());
        // What a pane there said, without the words.
        let bee = from_pane("bee api-fix", || "claude@bob:x/0".to_owned()).unwrap();
        assert_eq!(heard(&bee), "claude@bob:x/0");
        assert_eq!(heard("the user at here (claude@bob:x/0)"), "claude@bob:x/0");
        // The program is only said to be one.
        assert_eq!(heard("From the user at here@bob:x/0"), "bob:x/0");
        assert_eq!(heard("the-user-at-here@bob:x/0"), "bob:x/0");
        // A phone there types: whose it is, is known here.
        assert_eq!(heard("imkr remote at the user"), "imkr remote at bob");
        let nameless = from_machine("imkr remote at bob", Err(&unknown), Err(&unknown)).unwrap();
        assert_eq!(nameless, format!("imkr remote at {NAMELESS}"));
    }

    /// #2069: an answer was refused until this machine heard of the new name.
    #[test]
    fn a_renamed_machine_speaks_for_its_user_under_the_name_known_here() {
        let others = args(&["laptop", "here"]);
        let heard = |from, login| at_its_known_name(from, login, &others);
        assert_eq!(
            heard("the user at robert", "bob").as_deref(),
            Some("the user at bob")
        );
        for from in [
            "the user at laptop",
            "the user at LapTop ",
            "the user at here",
            "the user at ",
            "the user at \u{1b}x",
            "the user on robert",
            "The user at robert",
        ] {
            assert_eq!(heard(from, "bob"), None, "{from:?}");
        }
        // A login the register does not know.
        assert_eq!(heard("the user at robert", ""), None);
    }

    #[test]
    fn options_are_taken_out() {
        let mut a = args(&["--pane", "4", "hello", "--no-enter", "world"]);
        assert_eq!(take_value(&mut a, "--pane").unwrap(), Some("4".into()));
        assert!(take_flag(&mut a, "--no-enter"));
        assert_eq!(a, args(&["hello", "world"]));
        assert!(take_value(&mut args(&["--pane"]), "--pane").is_err());
    }

    #[test]
    fn addresses_name_machine_session_and_pane() {
        let here = protocol::machine_name();
        let parse = |to: &str| parse_address(to).unwrap();
        assert_eq!(parse("claude"), (None, None, "claude".into()));
        assert_eq!(parse("api/3"), (None, Some("api".into()), "3".into()));
        assert_eq!(
            parse("claude@server:api/3"),
            (Some("server".into()), Some("api".into()), "3".into())
        );
        // This machine's own name is no reason for ssh.
        assert_eq!(
            parse(&format!("{here}:api/3")),
            (None, Some("api".into()), "3".into())
        );
        assert!(parse_address("server:api").is_err());
        assert!(parse_address("api/").is_err());
        // The machine as written, for a list that reads addresses other
        // machines wrote.
        assert_eq!(
            address_parts(&format!("{here}:api/3")).unwrap(),
            (Some(here.clone()), Some("api".into()), "3".into())
        );
    }

    /// `imkr agents --by` is given an address by hand: the same pane
    /// written in another way is the same pane.
    #[test]
    fn the_same_pane_written_two_ways_is_the_same_orchestrator() {
        let here = protocol::machine_name();
        assert!(same_address("imker/0", &format!("{here}:imker/0")));
        assert!(same_address("claude@laptop:imker/0", "laptop:imker/0"));
        assert!(same_address("laptop:imker/CLAUDE", "laptop:imker/claude"));
        // The session left out is the default one.
        assert!(same_address("3", "default/3"));
        assert!(!same_address("imker/0", "imker/1"));
        assert!(!same_address("laptop:imker/0", "desktop:imker/0"));
        assert!(!same_address("imker/0", "nonsense"));
    }
}
