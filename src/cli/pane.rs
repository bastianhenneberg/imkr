//! Commands on one pane or session: `ls`, `list`, `dirs`, `read`, `wait`,
//! `rename`, `note`, `notepad`, `later`, `split`, `close`, `notify`,
//! `popup`, `move-window` and `layout`.

use std::fmt::Write as _;
use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::agent::AgentState;
use crate::client;
use crate::layout::PaneId;
use crate::plain::print_row;
use crate::protocol::{self, RenameTarget, Request, SplitHow};

use super::run::wait_command;
use super::{parse_address, take_flag, take_pane, take_value, take_window, wants_help};

/// `imkr ls`: the running sessions with their panes and agents, then
/// those that stopped or were closed and can come back.
/// `imkr dirs [DIR]`: the directories in `DIR` as typed (`~` is the home
/// here), or in the one on stdin, as a JSON list, for another machine
/// completing a session's directory. Nothing when it cannot be read.
pub fn dirs(parent: Option<&str>) -> Result<()> {
    let parent = if let Some(parent) = parent {
        parent.to_owned()
    } else {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        text.trim_end_matches('\n').to_owned()
    };
    let names = crate::template::subdirs(&parent).unwrap_or_default();
    println!("{}", serde_json::to_string(&names)?);
    Ok(())
}

pub fn ls(args: &[String]) -> Result<()> {
    let mut sessions = client::local_sessions();
    if args.iter().any(|a| a == "--json") {
        crate::machines::tell_hosts(&mut sessions);
        crate::live::tell_events(&mut sessions);
        crate::builds::tell(&mut sessions);
        println!("{}", serde_json::to_string(&sessions)?);
        return Ok(());
    }
    if sessions.is_empty() {
        println!("no sessions running");
        return Ok(());
    }
    let current = protocol::session_name();
    // Keepers on top of what runs.
    sessions.sort_by_key(|info| (info.dormant.is_some(), !info.keeper));
    for info in sessions {
        let name = if info.keeper {
            format!("{} {}", crate::keeper::MARK, info.name)
        } else {
            info.name.clone()
        };
        let name = if info.later.is_some() {
            format!("{} {name}", protocol::LATER_MARK)
        } else {
            name
        };
        if let Some(label) = info.dormant_label() {
            let by = if info.by.is_empty() {
                String::new()
            } else {
                format!(" · by {}", info.by)
            };
            let saved = if info.saved.is_empty() {
                String::new()
            } else {
                format!(" · {}", info.saved)
            };
            print_row!(
                "◌ {name:<16} {label}, {} panes in {} windows{saved}{by} · `imkr revive {}` brings it back",
                info.panes,
                info.windows,
                info.name
            );
            continue;
        }
        let marker = if info.name == current { "*" } else { " " };
        let mut agents = String::new();
        for state in [
            AgentState::Blocked,
            AgentState::Failed,
            AgentState::Done,
            AgentState::Working,
            AgentState::Background,
            AgentState::Idle,
        ] {
            if let Some(count) = info.agents.get(state.name()).filter(|&&n| n > 0) {
                let _ = write!(agents, "  {} {count} {}", state.symbol(), state.name());
            }
        }
        if let Some(quiet) = info.quiet_for().filter(|&q| q >= 60) {
            let ago = crate::sidebar::age(std::time::Duration::from_secs(quiet));
            let _ = write!(agents, " · {ago} ago");
        }
        // Who it was started for (`imkr new --by`).
        if !info.by.is_empty() {
            let _ = write!(agents, " · by {}", info.by);
        }
        print_row!(
            "{marker} {name:<16} {} panes in {} windows{agents}",
            info.panes,
            info.windows
        );
    }
    Ok(())
}

/// `imkr list [--json]`
pub fn list(args: &[String]) -> Result<()> {
    let value = client::request(Request::List)?;
    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    print_row!(
        "{:<5} {:<3} {:<8} {:<26} {:<8} DIRECTORY",
        "PANE",
        "WIN",
        "",
        "NAME",
        "STATE"
    );
    for pane in value.as_array().into_iter().flatten() {
        let text = |key: &str| pane[key].as_str().unwrap_or("-").to_owned();
        let mut flags = Vec::new();
        if pane["focused"].as_bool() == Some(true) {
            flags.push("focused");
        }
        if pane["floating"].as_bool() == Some(true) {
            flags.push("float");
        }
        print_row!(
            "{:<5} {:<3} {:<8} {:<26} {:<8} {}",
            pane["pane"].to_string(),
            pane["workspace"].to_string(),
            flags.join(","),
            match pane["name"].as_str() {
                Some(name) => format!("{name} ({})", text("program")),
                None => text("program"),
            },
            text("state"),
            text("cwd"),
        );
    }
    Ok(())
}

/// `imkr notify [--title T] [--pane N] <text>...`
///
/// Shows `text` as a notification, the way the settings say, and in the
/// control bar. Without a title it is titled after the pane it runs in.
pub fn notify(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let title = take_value(&mut rest, "--title")?;
    let pane = take_pane(&mut rest)?;
    if rest.is_empty() {
        bail!("usage: imkr notify [--title T] [--pane N] <text>...");
    }
    client::request(Request::Notify {
        text: rest.join(" "),
        title,
        pane,
    })?;
    Ok(())
}

/// `imkr read [--pane N] [--lines N] [--fit COLSxROWS|off --holder NAME]
/// [--styled] [--as-shown]`: what is on a pane's screen, or its last N
/// lines with the history. With `--fit` the pane takes that size for `NAME`
/// first, for a while (`Request::Fit`); `--styled` prints `{"text",
/// "styles"}` as JSON, with how each line looks (`crate::styled`) and
/// `"links"` where a line has any, and
/// `--as-shown` the rows as the terminal shows them, `"cursor"` and the
/// line the screen begins at (`"screen"`) with it:
/// how `imkr remote` reads a pane of another machine for a phone.
pub fn read(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr read [--pane N | ADDRESS] [--lines N] \
                         [--fit COLSxROWS|off --holder NAME] [--styled] [--as-shown]";
    // Without this, `--help` read the own pane.
    if wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let styled = take_flag(&mut rest, "--styled");
    let as_shown = take_flag(&mut rest, "--as-shown");
    let lines = take_value(&mut rest, "--lines")?
        .map(|n| n.parse::<usize>().context("--lines takes a number"))
        .transpose()?;
    let print = |value: &serde_json::Value| {
        if styled {
            let mut shown = serde_json::json!({ "text": value["text"], "styles": value["styles"] });
            if let Some(links) = value.get("links") {
                shown["links"] = links.clone();
            }
            if as_shown {
                shown["cursor"] = value["cursor"].clone();
                // Left out by an older session, as its read says nothing of it.
                if let Some(screen) = value.get("screen") {
                    shown["screen"] = screen.clone();
                }
            }
            println!("{shown}");
        } else {
            let text = value["text"].as_str().unwrap_or_default();
            println!("{}", crate::plain::lines(text));
        }
    };
    let fit = take_value(&mut rest, "--fit")?
        .map(|fit| parse_fit(&fit))
        .transpose()?;
    let holder = take_value(&mut rest, "--holder")?;
    let fit = match (fit, holder) {
        (Some(size), Some(holder)) => Some((holder, size)),
        (None, None) => None,
        _ => bail!("--fit and --holder go together\n{USAGE}"),
    };
    // Never in the way of reading: a session started by an older imkr
    // does not know `Fit`, and its pane is read at its own size.
    let fitted = |socket: &std::path::Path, pane: PaneId| {
        if let Some((holder, size)) = &fit {
            let holder = holder.clone();
            if let Err(e) = client::request_at(
                socket,
                Request::Fit {
                    pane,
                    holder,
                    size: *size,
                },
            ) {
                eprintln!("pane {pane} keeps its size: {e:#}");
            }
        }
    };
    // An address as for `msg`: another session here, or another machine.
    if let [address] = rest.as_slice()
        && !address.starts_with('-')
    {
        let (machine, session, who) = parse_address(address)?;
        if let Some(machine) = machine {
            let session = session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned());
            let lines = lines.map(|n| n.to_string());
            let mut args = vec!["-s", session.as_str(), "read", who.as_str()];
            if let Some(lines) = &lines {
                args.extend(["--lines", lines]);
            }
            let fit_value = fit.as_ref().map(|(_, size)| {
                size.map_or_else(|| "off".to_owned(), |(rows, cols)| format!("{cols}x{rows}"))
            });
            if let (Some(value), Some((holder, _))) = (&fit_value, &fit) {
                args.extend(["--fit", value, "--holder", holder]);
            }
            if styled {
                args.push("--styled");
            }
            if as_shown {
                args.push("--as-shown");
            }
            crate::machines::say_where(&machine);
            let out = client::remote_output(&machine, &args, "")?;
            print!("{}", crate::plain::output(&out));
            return Ok(());
        }
        let (socket, pane) = pane_here(address, session.as_deref(), &who)?;
        fitted(&socket, pane);
        let value = client::request_at(
            &socket,
            Request::Read {
                pane,
                lines,
                styled,
                as_shown,
            },
        )?;
        print(&value);
        return Ok(());
    }
    let pane =
        take_pane(&mut rest)?.context("which pane? `--pane N` or an address like api/claude")?;
    fitted(&protocol::socket_path()?, pane);
    let value = client::request(Request::Read {
        pane,
        lines,
        styled,
        as_shown,
    })?;
    print(&value);
    Ok(())
}

/// The socket and the pane of `address` on this machine, taken apart by
/// `parse_address`.
pub(super) fn pane_here(
    address: &str,
    session: Option<&str>,
    who: &str,
) -> Result<(PathBuf, PaneId)> {
    let socket = match session {
        Some(name) if protocol::sessions().iter().any(|s| s == name) => {
            protocol::session_socket(name)?
        }
        Some(name) => bail!("no session {name} here"),
        None => protocol::socket_path()?,
    };
    let panes = client::request_at(&socket, Request::List)?;
    let pane = find_pane(&panes, who).with_context(|| format!("no pane {address}"))?;
    Ok((socket, pane))
}

/// `--fit`'s value: `COLSxROWS` as rows and columns, or `off` for `None`.
fn parse_fit(fit: &str) -> Result<Option<(u16, u16)>> {
    if fit == "off" {
        return Ok(None);
    }
    let (cols, rows) = fit
        .split_once('x')
        .and_then(|(cols, rows)| Some((cols.parse::<u16>().ok()?, rows.parse::<u16>().ok()?)))
        .with_context(|| format!("--fit takes COLSxROWS or off, not {fit:?}"))?;
    Ok(Some((rows, cols)))
}

/// The pane `who` means in a session's pane list (`Request::List`): its
/// number, name or program.
pub(super) fn find_pane(panes: &serde_json::Value, who: &str) -> Option<PaneId> {
    let wanted = who.to_lowercase();
    panes
        .as_array()?
        .iter()
        .find(|p| {
            p["pane"].as_u64().map(|n| n.to_string()).as_deref() == Some(who)
                || p["name"].as_str().map(str::to_lowercase).as_deref() == Some(wanted.as_str())
                || p["program"].as_str().map(str::to_lowercase).as_deref() == Some(wanted.as_str())
        })
        .and_then(|p| p["pane"].as_u64())
        .and_then(|n| PaneId::try_from(n).ok())
}

/// `imkr scroll [--pane N] LINES`: turns the wheel LINES notches over a
/// pane for its program, negative down, if the program takes the mouse
/// (`Request::Scroll`); prints whether it did. How `imkr remote` scrolls a
/// full screen agent on another machine for a phone.
pub fn scroll(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr scroll [--pane N] LINES   (positive up, negative down)";
    if wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let pane = take_pane(&mut rest)?.context("no pane: give --pane N")?;
    let [lines] = rest.as_slice() else {
        bail!("{USAGE}");
    };
    let lines = lines
        .parse::<i32>()
        .with_context(|| format!("{lines:?} is not a number of lines\n{USAGE}"))?;
    let reply = client::request(Request::Scroll { pane, lines })?;
    println!("{}", serde_json::json!({ "scrolled": reply["scrolled"] }));
    Ok(())
}

/// `imkr split [--pane N] [--below | --window]`: a shell in a new pane in
/// the directory of pane N, beside or below it, or in a window of its
/// own. Prints `{"pane": …, "workspace": …}`.
pub fn split(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr split [--pane N] [--below | --window]";
    if wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let pane = take_pane(&mut rest)?.context("no pane: give --pane N")?;
    let how = match (
        take_flag(&mut rest, "--below"),
        take_flag(&mut rest, "--window"),
    ) {
        (false, false) => SplitHow::Beside,
        (true, false) => SplitHow::Below,
        (false, true) => SplitHow::Window,
        (true, true) => bail!("--below or --window, not both"),
    };
    if !rest.is_empty() {
        bail!("{USAGE}");
    }
    let reply = split_at(&protocol::socket_path()?, pane, how)?;
    println!(
        "{}",
        serde_json::json!({ "pane": reply["pane"], "workspace": reply["workspace"] })
    );
    Ok(())
}

/// `Request::Split` to the session at `socket`, see `split`.
pub fn split_at(
    socket: &std::path::Path,
    pane: PaneId,
    how: SplitHow,
) -> Result<serde_json::Value> {
    client::request_at(socket, Request::Split { pane, how }).map_err(older_session)
}

/// `imkr close --pane N | --window N`: closes a pane or a window with its
/// panes, ending their programs; never the session's last one (that is
/// `imkr kill-server`). Named explicitly: no fallback to the own pane.
pub fn close(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr close --pane N | --window N";
    if wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let pane = take_value(&mut rest, "--pane")?;
    let window = take_window(&mut rest)?;
    let what = match (pane, window) {
        (Some(pane), None) => Closing::Pane(
            pane.parse()
                .with_context(|| format!("{pane:?} is not a pane number"))?,
        ),
        (None, Some(window)) => Closing::Window(window),
        _ => bail!("{USAGE}"),
    };
    if !rest.is_empty() {
        bail!("{USAGE}");
    }
    let reply = close_at(&protocol::socket_path()?, what)?;
    println!("{reply}");
    Ok(())
}

/// What `close` closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    Pane(PaneId),
    Window(u8),
}

/// Closes a pane or a window of the session at `socket`, see `close`.
pub fn close_at(socket: &std::path::Path, what: Closing) -> Result<serde_json::Value> {
    let request = match what {
        Closing::Pane(pane) => Request::Kill { pane },
        Closing::Window(workspace) => Request::CloseWindow { workspace },
    };
    client::request_at(socket, request).map_err(older_session)
}

/// A server that hangs up on a request instead of answering it does not
/// know it: it runs an imkr from before, which `imkr update` replaces.
fn older_session(e: anyhow::Error) -> anyhow::Error {
    if client::hung_up(&e) {
        anyhow::anyhow!(
            "the session runs an imkr from before this: `imkr update` moves it to this one"
        )
    } else {
        e
    }
}

/// `imkr wait [--pane N] --until <working|blocked|idle|done|ready> [--timeout S]`
///
/// Waits until the agent in a pane reaches a state, for scripts and agents
/// that hand work to another agent. `ready` means idle or done. Exits with
/// an error on timeout, or when the pane is gone.
pub fn wait(args: &[String]) -> Result<()> {
    if !args.iter().any(|a| a == "--until") {
        return wait_command(args);
    }
    let mut rest = args.to_vec();
    let pane = take_pane(&mut rest)?.context("which pane? use --pane N")?;
    let until = take_value(&mut rest, "--until")?.context(
        "usage: imkr wait [--pane N] --until <working|background|blocked|idle|done|failed|ready> [--timeout S]",
    )?;
    let wanted: &[&str] = match until.as_str() {
        "ready" => &["idle", "done", "failed"],
        "working" => &["working"],
        "background" => &["background"],
        "blocked" => &["blocked"],
        "idle" => &["idle"],
        "done" => &["done"],
        "failed" => &["failed"],
        other => {
            bail!(
                "unknown state {other:?}, use working, background, blocked, idle, done, failed or ready"
            )
        }
    };
    let timeout = take_value(&mut rest, "--timeout")?
        .map(|s| s.parse::<f64>().context("--timeout takes seconds"))
        .transpose()?
        .map(std::time::Duration::from_secs_f64);

    let start = std::time::Instant::now();
    loop {
        let panes = client::request(Request::List)?;
        let Some(entry) = panes
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["pane"].as_u64() == Some(pane as u64))
        else {
            bail!("pane {pane} is gone");
        };
        if let Some(state) = entry["state"].as_str()
            && wanted.contains(&state)
        {
            print_row!("{state}");
            return Ok(());
        }
        if timeout.is_some_and(|t| start.elapsed() >= t) {
            bail!("pane {pane} did not become {until} in time");
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// `imkr rename [--pane N | --window N] [--clear | <name>...]`
///
/// Without a target it names the pane it runs in, so an agent can label its
/// own pane.
pub fn rename(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let clear = take_flag(&mut rest, "--clear");
    let workspace = take_window(&mut rest)?;
    let target = match workspace {
        Some(n) => RenameTarget::Workspace(n),
        None => RenameTarget::Pane(take_pane(&mut rest)?.context("which pane? use --pane N")?),
    };
    let name = if clear {
        None
    } else if rest.is_empty() {
        bail!("usage: imkr rename [--pane N | --window N] [--clear | <name>...]");
    } else {
        Some(rest.join(" "))
    };
    client::request(Request::Rename { target, name })?;
    Ok(())
}

/// `imkr note [--pane N] [TEXT…]`: puts a thought on a pane's notepad
/// (`Ctrl+B t`) without telling its agent; without text it lists the pad.
pub fn note(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let pane = take_pane(&mut rest)?;
    let list = rest.first().is_some_and(|w| w == "ls") && rest.len() == 1;
    let text = (!rest.is_empty() && !list).then(|| rest.join(" "));
    let adding = text.is_some();
    let reply = client::request(Request::Note { pane, text })?;
    let notes = reply["notes"].as_array().cloned().unwrap_or_default();
    if adding {
        let open = notes
            .iter()
            .filter(|n| !n["sent"].as_bool().unwrap_or(false))
            .count();
        print_row!("on the notepad of pane {}, {open} open", reply["pane"]);
        return Ok(());
    }
    for note in &notes {
        let sent = note["sent"].as_bool().unwrap_or(false);
        println!(
            "{} {}",
            if sent { "✓" } else { "•" },
            crate::plain::lines(note["text"].as_str().unwrap_or(""))
        );
    }
    if notes.is_empty() {
        print_row!("the notepad of pane {} is empty (Ctrl+B t)", reply["pane"]);
    }
    Ok(())
}

/// `imkr notepad [--pane N] [--json] [add | send I | rm I]`: a pane's
/// notepad, numbered from 0, after an edit. The text of a note to add comes
/// on stdin, never on the command line. `send` hands note `I` to the agent
/// the way `Ctrl+B t` does: typed in once it is idle, never into a question.
/// `send` and `rm` name the note by its number and its text, the text on
/// stdin; from a terminal it is the text the note has now.
///
/// A command of its own and not more words for `imkr note`: an older imkr
/// on another machine would put `send 2` on the pad as a note.
pub fn notepad(args: &[String]) -> Result<()> {
    use protocol::NoteEdit;
    use std::io::IsTerminal as _;
    const USAGE: &str =
        "usage: imkr notepad [--pane N] [--json] [add | send I | rm I] (text on stdin)";
    let mut rest = args.to_vec();
    let pane = take_pane(&mut rest)?;
    let json = take_flag(&mut rest, "--json");
    let stdin = || -> Result<String> {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        Ok(text.trim().to_owned())
    };
    // The text a note to send or remove has: on stdin, or from a terminal
    // the one it has now.
    let named = |index: &str| -> Result<(usize, String)> {
        let index: usize = index
            .parse()
            .with_context(|| format!("{index:?} is no note number"))?;
        let text = if std::io::stdin().is_terminal() {
            let reply = client::request(Request::Notepad { pane, edit: None })?;
            reply["notes"][index]["text"]
                .as_str()
                .with_context(|| format!("there is no note {index}"))?
                .to_owned()
        } else {
            stdin()?
        };
        Ok((index, text))
    };
    let edit = match rest.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["ls"] => None,
        ["add"] => Some(NoteEdit::Add { text: stdin()? }),
        ["send", index] => {
            let (index, text) = named(index)?;
            Some(NoteEdit::Send { index, text })
        }
        ["rm", index] => {
            let (index, text) = named(index)?;
            Some(NoteEdit::Remove { index, text })
        }
        _ => bail!(USAGE),
    };
    let reply = client::request(Request::Notepad { pane, edit })?;
    if json {
        println!("{reply}");
        return Ok(());
    }
    let notes = reply["notes"].as_array().cloned().unwrap_or_default();
    for (i, note) in notes.iter().enumerate() {
        let sent = note["sent"].as_bool().unwrap_or(false);
        let text = note["text"].as_str().unwrap_or("");
        let text = crate::plain::lines(text);
        println!("{i} {} {text}", if sent { "✓" } else { "•" });
    }
    if notes.is_empty() {
        print_row!("the notepad of pane {} is empty", reply["pane"]);
    }
    Ok(())
}

/// `imkr later [--clear] [--by NAME]`: marks the session "later at the
/// computer" — ◷ in every list, on every machine, until taken off — or
/// with `--clear` takes the mark off. `--by` says where it was set from
/// (a paired phone's name); this machine's name without it.
pub fn later(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let clear = take_flag(&mut rest, "--clear");
    let by = take_value(&mut rest, "--by")?;
    if !rest.is_empty() {
        bail!("usage: imkr later [--clear] [--by NAME]");
    }
    let reply = client::request(Request::Later { set: !clear, by })?;
    let session = protocol::session_name();
    if reply["later"].is_null() {
        print_row!("{session} is not marked for later");
    } else {
        print_row!(
            "{} {session} is marked: later at the computer",
            protocol::LATER_MARK
        );
    }
    Ok(())
}

/// `imkr popup [--name N] [--title T] [-- command args...]`: shows the
/// popup `N`, or hides it if it is shown; the first time it starts the
/// command (the shell without one) in this directory.
pub fn popup(args: &[String]) -> Result<()> {
    let (options, command) = match args.iter().position(|a| a == "--") {
        Some(i) => (args[..i].to_vec(), args[i + 1..].to_vec()),
        None => (args.to_vec(), Vec::new()),
    };
    let mut options = options;
    let title = take_value(&mut options, "--title")?;
    let name = take_value(&mut options, "--name")?
        .or_else(|| command.first().cloned())
        .unwrap_or_else(|| "shell".into());
    if let Some(unknown) = options.first() {
        bail!("unknown option {unknown:?}, put the command after --");
    }
    client::request(Request::Popup {
        name,
        title,
        command,
        cwd: std::env::current_dir().ok(),
    })?;
    Ok(())
}

/// `imkr move-window [--window N] [--to] SESSION`: moves a window with its
/// running panes to another session, started if needed.
pub fn move_window(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let workspace = take_window(&mut rest)?;
    let to = match (take_value(&mut rest, "--to")?, rest.as_slice()) {
        (Some(to), []) => to,
        (None, [to]) => to.clone(),
        _ => bail!("usage: imkr move-window [--window N] <session>"),
    };
    let reply = client::request(Request::MoveWindow { workspace, to })?;
    print_row!(
        "window {} is now window {} of session {}",
        reply["window"],
        reply["as"],
        reply["to"].as_str().unwrap_or_default()
    );
    Ok(())
}

/// `imkr layout [ls | save NAME | NAME] [--window N]`: the layouts, or
/// saving or giving one to the active window.
pub fn layout(args: &[String]) -> Result<()> {
    match args {
        [ls] if ls == "ls" => {
            for (name, what) in crate::shapes::PRESETS {
                print_row!("{name:<20} {what}");
            }
            for (name, shape) in crate::shapes::saved() {
                print_row!("{name:<20} saved, {} panes", shape.panes());
            }
            Ok(())
        }
        [save, name] if save == "save" => {
            client::request(Request::Layout {
                name: name.clone(),
                save: true,
            })?;
            print_row!("saved the active window's layout as {name}");
            Ok(())
        }
        [name] => {
            let reply = client::request(Request::Layout {
                name: name.clone(),
                save: false,
            })?;
            print_row!("window {} now has layout {name}", reply["window"]);
            Ok(())
        }
        _ => bail!("usage: imkr layout ls | save NAME | NAME"),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_fit;

    /// A session server from before `split` and `close` hangs up on the
    /// request it cannot read: that is said as the session being older,
    /// with what to do, not as a broken connection.
    #[test]
    fn an_older_session_is_named_older() {
        let dir = crate::testdir::root().join(format!("imkr-older-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("old.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let old = std::thread::spawn(move || {
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                // Reads the frame, does not know it, hangs up.
                let mut reader = std::io::BufReader::new(&stream);
                let _ = crate::protocol::ClientMsg::read_from(&mut reader);
                drop(stream);
            }
        });
        let split = super::split_at(&socket, 1, crate::protocol::SplitHow::Below).unwrap_err();
        let close = super::close_at(&socket, super::Closing::Window(2)).unwrap_err();
        old.join().unwrap();
        for e in [split, close] {
            assert_eq!(
                format!("{e:#}"),
                "the session runs an imkr from before this: `imkr update` moves it to this one"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fit_is_columns_by_rows_or_off() {
        assert_eq!(parse_fit("48x40").unwrap(), Some((40, 48)));
        assert_eq!(parse_fit("off").unwrap(), None);
        for wrong in ["48", "x40", "48x", "-1x40", "48*40", ""] {
            assert!(parse_fit(wrong).is_err(), "{wrong:?}");
        }
    }
}
