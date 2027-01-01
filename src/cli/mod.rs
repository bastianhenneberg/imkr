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
                    "a machine without a name of its own here".to_owned()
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
    let (login, from) = match std::env::var(crate::pairing::GATED_ENV) {
        Ok(id) => {
            let name = crate::machines::user_name(&id).map_err(|why| format!("{why:#}"));
            let others = crate::machines::names_of_others(&id);
            let known = name.as_deref().unwrap_or_default();
            let from = at_its_known_name(&from, known, &others).unwrap_or(from);
            (Some(name), from)
        }
        Err(_) => (None, from),
    };
    let login = login
        .as_ref()
        .map(|name| name.as_deref().map_err(String::as_str));
    let inside_a_pane = std::env::var_os("IMKR_PANE").is_some();
    match not_the_user(&from, inside_a_pane, login) {
        Some(why) => bail!(why),
        None => Ok(Some(from)),
    }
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
        .any(|o| o.trim().eq_ignore_ascii_case(name.trim()));
    (plain && !taken && !login.is_empty()).then(|| format!("the user at {login}"))
}

/// Refuses to pass on the word of a user for a machine let in through the
/// gate. The next machine sees only this one's login, so there another
/// machine's user would count as the user here (`at_its_known_name`).
pub(crate) fn refuse_to_pass_on(from: &str) -> Result<()> {
    if std::env::var_os(crate::pairing::GATED_ENV).is_some() && claims_the_user(from) {
        bail!(
            "{from:?} is not passed on to another machine: send it there from the machine the \
             user sits at"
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

/// Why a message cannot be from the user as `from` says: a program in a
/// pane is no user, and a machine let in through `imkr gate` (`login`, its
/// name, or why it has none) speaks for the user sitting at it, nobody else's.
fn not_the_user(
    from: &str,
    inside_a_pane: bool,
    login: Option<Result<&str, &str>>,
) -> Option<String> {
    if !claims_the_user(from) {
        return None;
    }
    match login {
        _ if inside_a_pane => Some(format!(
            "--from {from:?}: this is a pane, not the user. Leave --from out, then the message \
             says which pane it is from"
        )),
        Some(Err(why)) => Some(format!(
            "--from {from:?}: the machine it comes from speaks for no user here: {why}"
        )),
        Some(Ok(name)) if from == format!("the user at {name}") => None,
        Some(Ok(name)) => Some(format!(
            "--from {from:?}: the machine {name:?} speaks only for \"the user at {name}\""
        )),
        None => None,
    }
}

/// The name of the machine let in through `imkr gate` that this runs for;
/// `None` without the gate, an error if it has no name of its own here.
pub(crate) fn gated_name() -> Option<Result<String>> {
    let id = std::env::var(crate::pairing::GATED_ENV).ok()?;
    Some(crate::machines::user_name(&id).context("this machine takes nothing for your word"))
}

/// Where the user's own words come from that a command passes on: the
/// device `by`, else this machine. A machine let in through the gate has
/// only its own user, and a device only it knows is named with it.
pub(crate) fn said_on(by: Option<String>) -> Result<String> {
    let Some(login) = gated_name() else {
        return Ok(by.unwrap_or_else(protocol::machine_name));
    };
    let login = login?;
    Ok(match by {
        Some(device) => format!("{device}, through {login}"),
        None => login,
    })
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

    /// #2065: any agent could write to another one as the user.
    #[test]
    fn a_pane_and_another_machine_are_not_the_user() {
        let refused = |from, pane, login| not_the_user(from, pane, login).is_some();
        for from in [
            "the user on pixel",
            "the user at laptop",
            "The\tUser\u{1b} at laptop",
            " \u{200b}the user",
        ] {
            assert!(refused(from, true, None), "{from:?} from a pane");
            assert!(refused(from, false, Some(Ok("bob"))), "{from:?} from bob");
            assert!(
                refused(from, false, Some(Err("unknown"))),
                "{from:?} from nobody known"
            );
            assert!(!refused(from, false, None), "{from:?} from a terminal");
        }
        assert!(!refused("the user at bob", false, Some(Ok("bob"))));
        assert!(refused("the user at ", false, Some(Err("unknown"))));
        // A pane of a session that machine started here.
        assert!(refused("the user at bob", true, Some(Ok("bob"))));
        for from in ["claude@laptop:imkr/0", "imkr remote at laptop", "them"] {
            assert!(!refused(from, true, None) && !refused(from, false, Some(Ok("bob"))));
        }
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
