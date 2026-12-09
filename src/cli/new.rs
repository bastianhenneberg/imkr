//! `imkr new`, `hosted` and `attach-pane`: starting sessions.

use crate::locks::Recover;

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::client;
use crate::layout::PaneId;
use crate::protocol::{self, RenameTarget, Request};

use super::{parse_address, take_flag, take_value, take_window};

/// `imkr new [--float] [--window N] [--dir D] [-- command args...]`; window 0
/// is a new one.
pub fn new(args: &[String]) -> Result<()> {
    let (options, command) = match args.iter().position(|a| a == "--") {
        Some(i) => (args[..i].to_vec(), args[i + 1..].to_vec()),
        None => (args.to_vec(), Vec::new()),
    };
    let mut options = options;
    let float = take_flag(&mut options, "--float");
    let workspace = take_window(&mut options)?;
    let dir =
        take_value(&mut options, "--dir")?.map(|dir| crate::template::home_dir(Path::new(&dir)));
    // `--focus` shows the new pane right away, `--name` names a new window:
    // for plugins that open a program to work in, like a conversation.
    let focus = take_flag(&mut options, "--focus");
    let name = take_value(&mut options, "--name")?;
    // `--by ADDRESS`: who this session works for.
    let by = take_value(&mut options, "--by")?;
    if let Some(by) = &by {
        // It is an address others answer to: say so now, not when a list
        // tries to find the pane it names.
        parse_address(by).with_context(|| format!("--by {by}"))?;
    }
    // `--start`: the session is started first if it does not run.
    // `--new` / `--resume` say what happens when a session that does not
    // run has the name: never silently the old one.
    let start = take_flag(&mut options, "--start");
    let reuse = match (
        take_flag(&mut options, "--new"),
        take_flag(&mut options, "--resume"),
    ) {
        (true, true) => bail!("--new or --resume, not both"),
        (true, false) => Some(Reuse::New),
        (false, true) => Some(Reuse::Resume),
        (false, false) => None,
    };
    if reuse.is_some() && !start {
        bail!("--new and --resume go with --start");
    }
    let mut socket = protocol::socket_path()?;
    let fresh = start && start_session(&mut socket, reuse, dir.as_deref())?;
    if let Some(unknown) = options.first() {
        bail!("unknown option {unknown:?}, put the command after --");
    }
    // Without `--by`, a session started by this very command belongs to
    // the pane the command was typed in: that is what an orchestrating
    // agent means by `imkr -s worker new --start -- claude …`. A pane in
    // a session that already runs marks nothing — the user's own session
    // would then be its own agent's errand.
    let by = match by {
        Some(by) => Some(by),
        None if fresh => protocol::caller(),
        None => None,
    };
    let value = client::request_at(
        &socket,
        Request::New {
            command,
            float,
            workspace,
            cwd: dir.or_else(|| std::env::current_dir().ok()),
            fresh,
            by,
            ratio: None,
            above: false,
            below: false,
        },
    )?;
    if let (Some(name), Some(window)) = (
        name,
        value["workspace"]
            .as_u64()
            .and_then(|w| u8::try_from(w).ok()),
    ) {
        client::request_at(
            &socket,
            Request::Rename {
                target: RenameTarget::Workspace(window),
                name: Some(name),
            },
        )?;
    }
    if focus
        && let Some(pane) = value["pane"]
            .as_u64()
            .and_then(|p| PaneId::try_from(p).ok())
    {
        client::request_at(&socket, Request::Reveal { pane })?;
    }
    println!("{}", value["pane"]);
    Ok(())
}

/// `imkr new --start`: starts the session of `socket` unless it runs, with
/// `--new` or `--resume` deciding about a stopped one of that name.
/// `socket` changes when `--new` gives the session another name. Whether
/// the session was started for this command.
fn start_session(socket: &mut PathBuf, reuse: Option<Reuse>, dir: Option<&Path>) -> Result<bool> {
    let mut name = protocol::session_name();
    let runs = std::os::unix::net::UnixStream::connect(&*socket).is_ok();
    // A session of that name runs: `--new` asks for another, which
    // gets a number (a test world's own socket has no name to number).
    if runs && reuse == Some(Reuse::New) && std::env::var_os("IMKR_SOCKET").is_none() {
        let free = crate::keeper::free_name(&name, |n| {
            protocol::sessions().iter().any(|s| s == n)
                || crate::persist::dormant_sessions(&[])
                    .iter()
                    .any(|d| d.name == n)
        });
        eprintln!("{name} runs already: the new session is {free}");
        *socket = protocol::session_socket(&free)?;
        name = free;
    }
    if std::os::unix::net::UnixStream::connect(&*socket).is_err() {
        let dormant = crate::persist::dormant_sessions(&[])
            .into_iter()
            .find(|d| d.name == name);
        if let Some(dormant) = &dormant {
            let reuse = match reuse {
                Some(reuse) => reuse,
                None => ask_reuse(dormant)?,
            };
            match reuse {
                Reuse::New => {
                    crate::persist::set_aside(&name)?;
                    eprintln!(
                        "the old {name} is in the archive (`imkr archive`), this one starts empty"
                    );
                }
                Reuse::Resume => {
                    // A closed one comes back from `last`, a stopped one
                    // by itself when its server starts.
                    if dormant.closed {
                        crate::persist::revive(&name)?;
                    }
                    eprintln!("{name} comes back with its windows; this runs beside them");
                }
            }
        } else if reuse == Some(Reuse::Resume) {
            bail!("no stopped or closed session {name} to resume, leave out --resume");
        }
        client::start_server_in(socket, Some(&name), dir)?;
        // Started for this command: it goes where the empty first
        // shell is instead of into a window beside it.
        return Ok(true);
    }
    Ok(false)
}

/// What `imkr new --start` does with a session that does not run but has
/// the name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reuse {
    /// `--new`: it goes into the archive, the session starts empty.
    New,
    /// `--resume`: it comes back with its windows.
    Resume,
}

/// Asks at the terminal what to do with `dormant`, whose name a new session
/// was asked for; without a terminal, as in a script, it says how to choose
/// instead of guessing.
fn ask_reuse(dormant: &crate::persist::Dormant) -> Result<Reuse> {
    use std::io::{BufRead, IsTerminal, Write};
    let name = &dormant.name;
    let how = if dormant.closed { "closed" } else { "stopped" };
    let when = protocol::chrono_like(dormant.since).unwrap_or_default();
    let windows = dormant.layout.workspaces.len();
    let was = format!("{name} was {how} {when} with {windows} windows").replace("  ", " ");
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        bail!(
            "{was}: --new starts an empty one (the old one goes into the archive), \
             --resume brings it back"
        );
    }
    eprint!(
        "{was}. [n]ew and empty (the old one goes into the archive), [r]esume it, else cancel: "
    );
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    match answer.trim() {
        "" | "n" | "N" | "new" => Ok(Reuse::New),
        "r" | "R" | "resume" => Ok(Reuse::Resume),
        _ => bail!("cancelled, nothing started"),
    }
}

/// `imkr --host H [-s S] new [--window N] [--dir D] [--focus] [-- command…]`: a
/// window whose program runs on H, in a new window of session S there
/// (the default one without), shown here in a new window of `here` (or
/// window N). The program keeps running there when this machine goes.
pub fn new_hosted(here: &std::path::Path, remote: &client::Remote, args: &[String]) -> Result<()> {
    let (options, command) = match args.iter().position(|a| a == "--") {
        Some(i) => (args[..i].to_vec(), args[i + 1..].to_vec()),
        None => (args.to_vec(), Vec::new()),
    };
    let mut options = options;
    let workspace = take_window(&mut options)?;
    let dir = take_value(&mut options, "--dir")?;
    let focus = take_flag(&mut options, "--focus");
    if let Some(unknown) = options.first() {
        bail!("unknown option {unknown:?}, put the command after --");
    }
    let host = remote.host.as_str();
    let mut there: Vec<String> = Vec::new();
    if let Some(session) = &remote.session {
        there.extend(["-s".into(), session.clone()]);
    }
    let mut new = there.clone();
    new.extend([
        "new".into(),
        "--start".into(),
        "--window".into(),
        "0".into(),
    ]);
    if let Some(dir) = &dir {
        new.extend(["--dir".into(), dir.clone()]);
    }
    if !command.is_empty() {
        new.push("--".into());
        new.extend(command.iter().cloned());
    }
    let words: Vec<&str> = new.iter().map(String::as_str).collect();
    let pane = client::remote_output(host, &words, "")?;
    // Its sessions and agents show up here from now on.
    client::remember_host(host);
    let pane = pane.trim();
    if pane.parse::<PaneId>().is_err() {
        bail!("{host} answered {pane:?} instead of a pane");
    }
    let exe = crate::protocol::own_exe().context("cannot find imkr")?;
    let mut hosted = vec![
        exe.to_string_lossy().into_owned(),
        "hosted".into(),
        host.to_owned(),
        pane.to_owned(),
    ];
    hosted.extend(remote.session.iter().cloned());
    let value = client::request_at(
        here,
        Request::New {
            command: hosted,
            float: false,
            workspace: Some(workspace.unwrap_or(0)),
            cwd: None,
            fresh: false,
            by: None,
            ratio: None,
            above: false,
            below: false,
        },
    )?;
    let window = u8::try_from(value["workspace"].as_u64().unwrap_or_default()).unwrap_or_default();
    if focus
        && let Some(shown) = value["pane"]
            .as_u64()
            .and_then(|p| PaneId::try_from(p).ok())
    {
        let _ = client::request_at(here, Request::Reveal { pane: shown });
    }
    // A window of its own is named after where it runs.
    if workspace.is_none() {
        let _ = client::request_at(
            here,
            Request::Rename {
                target: RenameTarget::Workspace(window),
                name: Some(host.to_owned()),
            },
        );
    }
    println!("window {window}: pane {pane} on {host}");
    Ok(())
}

/// `imkr hosted HOST PANE [SESSION]`, the program of a window from
/// `new_hosted`: shows pane PANE of HOST here, connecting again when the
/// connection drops, until the pane ends there.
pub fn hosted(args: &[String]) -> Result<()> {
    let (host, pane, session) = match args {
        [host, pane] => (host, pane, None),
        [host, pane, session] => (host, pane, Some(session)),
        _ => bail!("usage: imkr hosted HOST PANE [SESSION]"),
    };
    let mut words: Vec<&str> = Vec::new();
    if let Some(session) = session {
        words.extend(["-s", session]);
    }
    words.extend(["attach-pane", pane]);
    loop {
        let status = std::process::Command::new("ssh")
            .args([
                "-t",
                "-o",
                "ServerAliveInterval=10",
                "-o",
                "ServerAliveCountMax=3",
            ])
            .args(crate::machines::ssh_to(host))
            .arg(client::remote_command(&words))
            .status()
            .context("could not run ssh")?;
        // 255: ssh lost or found no connection, LOST: imkr there lost its
        // server; anything else is the pane's or imkr's answer there.
        let again = matches!(status.code(), Some(255 | LOST) | None);
        if !again {
            if !status.success() {
                eprintln!("\r\n[imkr] pane {pane} on {host} is gone. Enter closes this.");
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
            }
            return Ok(());
        }
        eprint!("\r\n[imkr] no connection to {host}, trying again in 3 s\r\n");
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
}

/// `attach-pane`'s exit code when the connection to its server broke.
const LOST: i32 = 75;

/// `imkr attach-pane PANE`: shows that pane of this machine's session in
/// this terminal, see `Request::Tap`, the other end of `hosted`.
pub fn attach_pane(args: &[String]) -> Result<()> {
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    let [pane] = args else {
        bail!("usage: imkr attach-pane PANE");
    };
    let pane: PaneId = pane.parse().context("PANE is a number")?;
    let mut stream = std::os::unix::net::UnixStream::connect(protocol::socket_path()?)
        .context("no imkr server running")?;
    protocol::ClientMsg::Request(Request::Tap {
        pane,
        watch: false,
        size: None,
    })
    .write_to(&mut stream)?;
    match protocol::ServerMsg::read_from(&mut stream)? {
        Some(protocol::ServerMsg::Reply(Ok(_))) => {}
        Some(protocol::ServerMsg::Reply(Err(message))) => bail!(message),
        _ => bail!("the server does not show panes elsewhere, update it"),
    }
    let out = Arc::new(Mutex::new(stream.try_clone()?));
    let send = {
        let out = Arc::clone(&out);
        move |msg: protocol::ClientMsg| msg.write_to(&mut *out.lock_ok())
    };
    crossterm::terminal::enable_raw_mode()?;
    let size = || crossterm::terminal::size().ok();
    let mut last = size();
    if let Some((cols, rows)) = last {
        send(protocol::ClientMsg::Event(crossterm::event::Event::Resize(
            cols, rows,
        )))?;
    }
    {
        let send = send.clone();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin().lock();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdin.read(&mut buf) {
                if n == 0 || send(protocol::ClientMsg::Input(buf[..n].to_vec())).is_err() {
                    break;
                }
            }
        });
    }
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let now = size();
            if now != last
                && let Some((cols, rows)) = now
            {
                last = now;
                let resize = crossterm::event::Event::Resize(cols, rows);
                if send(protocol::ClientMsg::Event(resize)).is_err() {
                    break;
                }
            }
        }
    });
    let mut stdout = std::io::stdout().lock();
    let ended = loop {
        match protocol::ServerMsg::read_from(&mut stream) {
            Ok(Some(protocol::ServerMsg::Output(bytes))) => {
                if stdout
                    .write_all(&bytes)
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    break false;
                }
            }
            Ok(Some(protocol::ServerMsg::Exited)) => break true,
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break false,
        }
    };
    let _ = crossterm::terminal::disable_raw_mode();
    if !ended {
        // `hosted` connects again: the server was updated, or cut this
        // connection off for falling behind.
        eprintln!("lost the connection to the server");
        std::process::exit(LOST);
    }
    // The pane ended there: the window here closes as well.
    std::process::exit(0);
}
