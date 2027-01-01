//! `imkr new`, `hosted` and `attach-pane`: starting sessions.

use crate::locks::Recover;

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Serialize;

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
    let by = match take_value(&mut options, "--by")? {
        Some(by) => {
            // It is an address others answer to: say so now, not when a list
            // tries to find the pane it names.
            parse_address(&by).with_context(|| format!("--by {by}"))?;
            Some(super::started_for(&by).with_context(|| format!("--by {by}"))?)
        }
        None => None,
    };
    // `--start`: the session is started first if it does not run.
    // `--new` / `--resume` say what happens when a session that does not
    // run has the name: never silently the old one.
    let start = take_flag(&mut options, "--start");
    let mut reuse = match (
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
    // A session that is there stays whose it is (#2106).
    if by.is_some() && std::env::var_os(crate::pairing::GATED_ENV).is_some() {
        let name = protocol::session_name();
        let dormant = crate::persist::dormant_session(&name);
        let is_there =
            dormant.is_some() || std::os::unix::net::UnixStream::connect(&socket).is_ok();
        // `--new` puts the one of that very name aside, not of another spelling.
        let in_the_way = dormant.is_some_and(|d| d.name != name);
        let resumes = reuse == Some(Reuse::Resume) || (is_there && reuse.is_none());
        if !start || resumes || in_the_way {
            bail!("--by: a paired machine says that only of a session it starts anew");
        }
        // Also if one of that name comes up meanwhile.
        reuse = Some(Reuse::New);
    }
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

/// What `imkr start` and the phone's "new session" ask for.
pub struct Start {
    /// The session's name; without one, the folder's, made free.
    pub name: Option<String>,
    /// Where it starts: a full path, or one under `~`.
    pub dir: String,
    /// A shell instead of the default agent.
    pub shell: bool,
    /// Typed into the agent once it shows it is ready, never into a
    /// question it asks first.
    pub message: Option<String>,
    /// Who types the message, for the pane's record.
    pub from: String,
}

/// A session `start` started: its first pane, and whether its agent asks
/// something first (then the message was not typed).
#[derive(Debug, Serialize)]
pub struct Started {
    pub session: String,
    pub pane: PaneId,
    pub asking: bool,
    pub sent: bool,
}

/// `imkr start [NAME] --dir DIR [--shell] [--message -] [--json]`: session
/// NAME in DIR with the default agent, as `imkr spawn` starts one, or with
/// a shell; with `--message -` the text on stdin is typed into the agent
/// once it is ready. Prints its address, or with `--json` what `Started`
/// holds.
pub fn start(args: &[String]) -> Result<()> {
    const USAGE: &str =
        "usage: imkr start [NAME] --dir DIR [--shell] [--message -] [--json]   (message on stdin)";
    if super::wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let dir = take_value(&mut rest, "--dir")?.context(USAGE)?;
    let shell = take_flag(&mut rest, "--shell");
    let json = take_flag(&mut rest, "--json");
    let message = match take_value(&mut rest, "--message")?.as_deref() {
        None => None,
        Some("-") => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            Some(text)
        }
        Some(_) => bail!("--message - reads the message from stdin\n{USAGE}"),
    };
    let name = match rest.as_slice() {
        [] => None,
        [name] if !name.starts_with('-') => Some(name.clone()),
        _ => bail!("{USAGE}"),
    };
    let started = start_here(&Start {
        name,
        dir,
        shell,
        message,
        from: format!("imkr start at {}", protocol::machine_name()),
    })?;
    if json {
        println!("{}", serde_json::to_string(&started)?);
    } else {
        if started.asking {
            eprintln!(
                "its agent asks something first: nothing was typed, see `imkr -s {} read --pane {}`",
                started.session, started.pane
            );
        }
        println!(
            "{}:{}/{}",
            protocol::machine_name(),
            started.session,
            started.pane
        );
    }
    Ok(())
}

/// Starts the session `asked` describes on this machine, see `start`.
pub fn start_here(asked: &Start) -> Result<Started> {
    let message = asked.message.as_deref().filter(|m| !m.trim().is_empty());
    if asked.shell && message.is_some() {
        bail!("a message goes to an agent: a shell gets none");
    }
    let dir = crate::template::home_dir(Path::new(&asked.dir));
    if !dir.is_absolute() {
        bail!("{} is no full path: start it with / or ~/", asked.dir);
    }
    if !dir.is_dir() {
        bail!(
            "there is no folder {} on {}, nothing was started",
            dir.display(),
            protocol::machine_name()
        );
    }
    let taken = |n: &str| {
        crate::keeper::session_taken(n)
            || crate::persist::dormant_sessions(&[])
                .iter()
                .any(|d| d.name == n)
    };
    let name = match &asked.name {
        Some(name) => {
            if !protocol::valid_session_name(name) {
                bail!("{name:?} is no session name: letters, digits, - and _");
            }
            if crate::keeper::session_taken(name) {
                bail!("there is a session {name} already");
            }
            // One closed on purpose goes into the archive: this one
            // starts empty, as `imkr new --start --new` does.
            crate::persist::set_aside(name)?;
            name.clone()
        }
        None => crate::keeper::free_name(&folder_name(&dir), taken),
    };
    if asked.shell {
        let socket = protocol::session_socket(&name)?;
        client::start_server_in(&socket, Some(&name), Some(&dir))?;
        let panes = client::request_at(&socket, Request::List)?;
        let pane = panes
            .as_array()
            .and_then(|all| all.first())
            .and_then(|p| p["pane"].as_u64())
            .and_then(|p| PaneId::try_from(p).ok())
            .with_context(|| format!("session {name} started without a pane"))?;
        return Ok(Started {
            session: name,
            pane,
            asking: false,
            sent: false,
        });
    }
    let (config, _) = crate::config::Config::load();
    let (_, agent, _) = crate::keeper::agent_for(None, &config)?;
    let (socket, pane, _, ready) = crate::keeper::start(&name, &dir, false, None, &agent)?;
    let asking = ready == crate::keeper::Ready::Asking;
    let sent = match message {
        Some(text) if !asking => {
            client::request_at(
                &socket,
                Request::Send {
                    pane,
                    text: text.to_owned(),
                    enter: true,
                    guard: false,
                    clear: false,
                    // Typed by the user, as on the phone's input line.
                    no_rights: false,
                    no_dialog: false,
                    from: Some(asked.from.clone()),
                },
            )?;
            true
        }
        _ => false,
    };
    Ok(Started {
        session: name,
        pane,
        asking,
        sent,
    })
}

/// A session name from the last name of `dir`: what is no letter, digit,
/// `-` or `_` becomes `-`, at most 28 long (room for `free_name`'s `-N`
/// within 32); `session` for `/`.
fn folder_name(dir: &Path) -> String {
    let base = dir
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    let name: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(28)
        .collect();
    let name = name.trim_matches('-');
    if name.is_empty() {
        "session".to_owned()
    } else {
        name.to_owned()
    }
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
        if std::env::var_os("IMKR_SOCKET").is_none() {
            crate::persist::check_name(&name)?;
        }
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
    let pane = client::remote_output_within(host, &words, "", client::STARTS_WITHIN)?;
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
            .arg("-t")
            .args(crate::machines::patience(host))
            .args(crate::machines::ssh_to(host)?)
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// A session started without a name is named after its folder, as a
    /// session name may be.
    #[test]
    fn a_folder_names_a_session() {
        let named = |dir: &str| super::folder_name(Path::new(dir));
        assert_eq!(named("/home/me/Development/imkr"), "imkr");
        assert_eq!(named("/srv/my code.d"), "my-code-d");
        assert_eq!(named("/srv/über"), "ber");
        assert_eq!(named("/"), "session");
        assert_eq!(named("/srv/..."), "session");
        let long = named(&format!("/srv/{}", "a".repeat(40)));
        assert_eq!(long.len(), 28);
        for dir in [
            "/home/me/Development/imkr",
            "/srv/my code.d",
            "/",
            "/srv/über",
        ] {
            assert!(crate::protocol::valid_session_name(&named(dir)), "{dir}");
        }
    }
}
