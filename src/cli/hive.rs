//! Saved sessions: `rename-session`, `save`, `restore`, `archive`, `hive`,
//! `revive`, `forget` and `template`.

use anyhow::{Context, Result, bail};

use crate::client;
use crate::plain::print_row;
use crate::protocol::{self, Request};

use super::{ask, take_value};

/// `imkr rename-session NAME`: renames the session this command is
/// for, `-s` picks another.
pub fn rename_session(args: &[String]) -> Result<()> {
    let [name] = args else {
        bail!("usage: imkr rename-session NAME");
    };
    client::request(Request::RenameSession { name: name.clone() })?;
    print_row!("renamed to {name}");
    Ok(())
}

/// `imkr set-parent ADDRESS|--none`: the session this command is for (`-s`
/// picks another) was started for the pane at ADDRESS, or for nobody. Its
/// server holds who that is: rewriting its state file does not reach it.
pub fn set_parent(args: &[String]) -> Result<()> {
    let by = match args {
        [none] if none == "--none" => String::new(),
        [address] if !address.starts_with('-') => {
            match super::address_parts(address)? {
                (Some(machine), Some(session), _)
                    if !machine.is_empty() && protocol::valid_session_name(&session) => {}
                _ => bail!("{address}: say machine:session/pane, e.g. laptop:imker/0"),
            }
            super::started_for(address)?
        }
        _ => bail!("usage: imkr set-parent MACHINE:SESSION/PANE | --none"),
    };
    let reply = client::request(Request::SetParent { by })?;
    match reply["by"].as_str() {
        Some(by) => print_row!("started for {by}"),
        None => println!("started for nobody"),
    }
    Ok(())
}

/// `imkr save [NAME]`: every running session's layout in one save
/// file, `last` without a name.
pub fn save(args: &[String]) -> Result<()> {
    let name = match args {
        [] => crate::persist::LAST,
        [name] => name.as_str(),
        _ => bail!("usage: imkr save [NAME]"),
    };
    let previous = crate::persist::load_hive(name).ok().flatten();
    let hive = client::snapshot_everywhere(None, previous.as_ref())?;
    if hive.sessions.is_empty() && hive.machines.is_empty() {
        bail!("no session is running");
    }
    let path = crate::persist::write_hive(name, &hive)?;
    print_row!("hive {name}: saved to {}", path.display());
    print_hive(&hive);
    if name != crate::persist::LAST {
        let to = client::push_hive(name, &hive);
        if !to.is_empty() {
            print_row!("  given to {}", to.join(", "));
        }
        // What is saved under a name is the hive worked in from now on.
        crate::persist::set_active_hive(Some(name))?;
    }
    Ok(())
}

/// What a hive holds, machine by machine.
fn print_hive(hive: &crate::persist::Hive) {
    let names = |sessions: &std::collections::BTreeMap<String, crate::persist::HiveSession>| {
        sessions.keys().cloned().collect::<Vec<_>>().join(", ")
    };
    let here = if hive.machine.is_empty() {
        "here"
    } else {
        &hive.machine
    };
    print_row!("  ⌂ {here}: {}", names(&hive.sessions));
    for machine in &hive.machines {
        print_row!("  ⇄ {}: {}", machine.name, names(&machine.sessions));
    }
}

/// `imkr restore [NAME]`: starts the sessions of a save file that do
/// not run, `last` without a name. `--list` shows the save files.
pub fn restore(args: &[String]) -> Result<()> {
    match args {
        [flag] if flag == "--list" => {
            for name in crate::persist::saves() {
                let Ok(Some(hive)) = crate::persist::load_hive(&name) else {
                    continue;
                };
                let age = |saved_at: u64| {
                    let age = crate::persist::now().saturating_sub(saved_at);
                    crate::sidebar::age(std::time::Duration::from_secs(age))
                };
                let mut sessions: Vec<String> = hive
                    .sessions
                    .iter()
                    .map(|(session, saved)| format!("{session} ({} ago)", age(saved.saved_at)))
                    .collect();
                for machine in &hive.machines {
                    for (session, saved) in &machine.sessions {
                        sessions.push(format!(
                            "⇄ {}:{session} ({} ago)",
                            machine.name,
                            age(saved.saved_at)
                        ));
                    }
                }
                let marked = if crate::persist::active_hive().as_deref() == Some(name.as_str()) {
                    format!("{name} ●")
                } else {
                    name.clone()
                };
                print_row!("{marked:<12} {}", sessions.join(", "));
            }
            let archived = crate::persist::archived();
            if !archived.is_empty() {
                let names: Vec<String> = archived
                    .iter()
                    .map(|a| match &a.hive {
                        Some(hive) => format!("{} ({hive})", a.name),
                        None => a.name.clone(),
                    })
                    .collect();
                print_row!(
                    "{:<12} {} · `imkr revive NAME`",
                    "archive",
                    names.join(", ")
                );
            }
            Ok(())
        }
        _ if !args.iter().any(|a| a == "--list") => {
            let mut rest = args.to_vec();
            let from = take_value(&mut rest, "--from")?;
            let take = take_value(&mut rest, "--take")?;
            let name = match rest.as_slice() {
                [] => crate::persist::LAST,
                [name] => name.as_str(),
                _ => bail!("usage: imkr restore [NAME] [--from HOST] [--take MACHINE]"),
            };
            if let Some(from) = from {
                client::fetch_hives(&from)?;
            }
            let agreed = agree_to_unknown(name, take.as_deref())?;
            for line in client::restore_hive(name, take.as_deref(), &agreed)? {
                print_row!("{line}");
            }
            println!("switch with Ctrl+B S, or attach with `imkr -s NAME`");
            Ok(())
        }
        _ => bail!("usage: imkr restore [NAME | --list] [--from HOST] [--take MACHINE]"),
    }
}

/// Asks for each machine of hive `name` that is not known here whether to
/// connect to it, and returns those agreed to: none without a terminal.
fn agree_to_unknown(name: &str, take: Option<&str>) -> Result<Vec<String>> {
    use std::io::IsTerminal;
    let mut agreed = Vec::new();
    if !std::io::stdin().is_terminal() {
        return Ok(agreed);
    }
    for machine in client::unknown_in_hive(name, take)? {
        let shown = crate::plain::visible(&machine);
        // One that is not what the question would show is not asked for.
        if shown == machine
            && super::ask(&format!(
                "Hive {name} has a machine not known here: {shown}. Connect to it and start its \
                 sessions there?"
            ))?
        {
            agreed.push(machine);
        }
    }
    Ok(agreed)
}

/// `imkr archive [export]`: the sessions ended before the ten in `last`,
/// by hive, here and as last fetched from the other machines; `export`
/// gives this machine's own as JSON, for the others to fetch.
pub fn archive(args: &[String]) -> Result<()> {
    match args {
        [cmd] if cmd == "export" => {
            println!("{}", serde_json::to_string(&crate::persist::archived())?);
            Ok(())
        }
        // Another machine started this entry while this one was off.
        [cmd, name, saved_at] if cmd == "drop" => {
            let saved_at: u64 = saved_at.parse().context("SAVED_AT is seconds since 1970")?;
            if crate::persist::drop_archived(name, saved_at)? {
                print_row!("{name} left the archive");
            }
            Ok(())
        }
        [] | [_] if args.first().is_none_or(|a| a == "ls") => {
            // The id picks one entry, `imkr revive ID` / `imkr forget ID`:
            // there can be several of one name.
            let line = |machine: &str, entry: &crate::persist::Archived| {
                let when = crate::protocol::chrono_like(entry.saved_at).unwrap_or_default();
                let hive = entry.hive.as_deref().unwrap_or("no hive");
                print_row!(
                    "{:<14} {:<20} {hive:<14} {when:<12} {}",
                    machine,
                    entry.name,
                    entry.summary()
                );
            };
            let here = crate::protocol::machine_name();
            for entry in crate::persist::archived() {
                line(&here, &entry);
            }
            for replica in crate::persist::replicas() {
                for entry in &replica.sessions {
                    line(&replica.host, entry);
                }
            }
            Ok(())
        }
        _ => bail!("usage: imkr archive [ls | export | drop NAME SAVED_AT]"),
    }
}

/// `imkr hive <ls | save | restore | rm | rename>`: hives, saved groups
/// of sessions. `save` and `restore` also work without `hive`.
pub fn hive(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr hive <ls | save [NAME] | restore [NAME] | switch NAME [--yes] \
                         | rm NAME | rename OLD NEW>";
    match args {
        [cmd] if cmd == "ls" => restore(&["--list".to_owned()]),
        [cmd, rest @ ..] if cmd == "save" => save(rest),
        // Hives between machines: all shared ones out as JSON, and in from
        // stdin, each only if newer.
        [cmd] if cmd == "export" => {
            println!(
                "{}",
                serde_json::to_string(&crate::persist::shared_hives())?
            );
            Ok(())
        }
        [cmd] if cmd == "import" => {
            let hives = serde_json::from_reader(std::io::stdin())?;
            let gated = std::env::var(crate::pairing::GATED_ENV).ok();
            let may = |by: &str| gated.as_ref().is_none_or(|id| super::is_pane_at(id, by));
            let taken = crate::persist::import_hives(hives, may)?;
            if !taken.is_empty() {
                eprintln!("took {}", taken.join(", "));
            }
            Ok(())
        }
        // Another machine bringing a hive back: start these sessions here
        // (JSON on stdin), print those started.
        [cmd] if cmd == "start" => {
            let sessions = serde_json::from_reader(std::io::stdin())?;
            println!(
                "{}",
                serde_json::to_string(&client::restore_sessions(sessions)?)?
            );
            Ok(())
        }
        // For a hive saved elsewhere: this machine's sessions as JSON.
        [cmd] if cmd == "snapshot" => {
            println!("{}", serde_json::to_string(&client::snapshot_all()?)?);
            Ok(())
        }
        [cmd, rest @ ..] if cmd == "restore" => restore(rest),
        [cmd, name] if cmd == "rm" => {
            crate::persist::delete_hive(name)?;
            print_row!("hive {name} deleted");
            Ok(())
        }
        [cmd, old, name] if cmd == "rename" => {
            crate::persist::rename_hive(old, name)?;
            print_row!("hive {old} is now {name}");
            Ok(())
        }
        // Only this hive's sessions: it comes back, the others end.
        [cmd, name, flags @ ..] if cmd == "switch" && flags.iter().all(|f| f == "--yes") => {
            if crate::protocol::test_socket().is_some() {
                bail!("switching hives needs the sessions' names, unset IMKR_SOCKET");
            }
            let agreed = agree_to_unknown(name, None)?;
            let outsiders = client::hive_outsiders(name, &agreed)?;
            if outsiders.is_empty() {
                print_row!("nothing runs outside hive {name}");
            } else {
                print_row!("Switching to hive {name} ends these sessions (they go into `last`):");
                for (host, session) in &outsiders {
                    match host {
                        Some(host) => print_row!("  {host}: {session}"),
                        None => print_row!("  {session}"),
                    }
                }
                if flags.is_empty() && !ask("End them and switch?")? {
                    bail!("not switched");
                }
            }
            for line in client::switch_hive(name, &outsiders, None, None, &agreed)? {
                print_row!("{line}");
            }
            Ok(())
        }
        _ => bail!(USAGE),
    }
}

/// `imkr revive NAME|ID`: starts a session that stopped with the machine or
/// was closed, from its saved layout, without attaching to it. An id from
/// `imkr archive` picks one archived entry, also one of several of a name;
/// it comes back with a number when its name is taken.
pub fn revive(name: &str) -> Result<()> {
    if let Some(entry) = crate::persist::archived_by_id(name) {
        let taken = |n: &str| {
            protocol::sessions().iter().any(|s| s == n)
                || crate::persist::dormant_sessions(&[])
                    .iter()
                    .any(|d| d.name == n)
        };
        let as_name = crate::keeper::free_name(&entry.name, taken);
        crate::persist::revive_archived(name, &as_name)?;
        client::start_server(&protocol::session_socket(&as_name)?, Some(&as_name))?;
        print_row!("{as_name} is back, attach with `imkr -s {as_name}` or Ctrl+B S");
        return Ok(());
    }
    let socket = protocol::session_socket(name)?;
    if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
        print_row!("{name} runs already");
        return Ok(());
    }
    if crate::persist::kept_name(name) {
        let free = crate::persist::rename_refused(name)?;
        client::start_server(&protocol::session_socket(&free)?, Some(&free))?;
        print_row!("{name} is back as {free}, attach with `imkr -s {free}` or Ctrl+B S");
        return Ok(());
    }
    crate::persist::revive(name)?;
    client::start_server(&socket, Some(name))?;
    print_row!("{name} is back, attach with `imkr -s {name}` or Ctrl+B S");
    Ok(())
}

/// `imkr forget NAME`: deletes the saved layout of a session that does
/// not run, so it is no longer offered to come back.
pub fn forget(name: &str) -> Result<()> {
    let socket = protocol::session_socket(name)?;
    if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
        bail!("{name} runs, end it with Ctrl+B s x or `imkr -s {name} kill-server`");
    }
    if crate::persist::forget(name)? {
        print_row!("{name} forgotten");
        Ok(())
    } else if crate::persist::forget_archived(name)? {
        print_row!("{name} forgotten, from the archive");
        Ok(())
    } else {
        bail!("no stopped or closed session {name}, see `imkr ls`")
    }
}

/// `imkr template <ls | save NAME | start NAME [SESSION]>`: session
/// templates, the windows a new session starts with.
pub fn template(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr template <ls | save NAME | start NAME [SESSION]>";
    match args {
        [ls] if ls == "ls" => {
            let (templates, broken) = crate::template::load();
            if let Some(dir) = crate::template::dir() {
                print_row!("templates in {}", dir.display());
            }
            if templates.is_empty() && broken.is_empty() {
                println!("none yet, `imkr template save NAME` makes one of this session");
            }
            for template in &templates {
                print_row!("  {:<16} {}", template.name, template.summary());
            }
            for file in &broken {
                print_row!("  {:<16} broken: {}", file.name, file.problem);
            }
            Ok(())
        }
        [save, name] if save == "save" => {
            if !crate::protocol::valid_session_name(name) {
                bail!("template names use letters, digits, - and _");
            }
            let session = crate::protocol::session_name();
            let reply = client::request(Request::Snapshot)?;
            let saved: crate::persist::Saved = serde_json::from_value(reply)?;
            let template = crate::template::Template::from_saved(name, &session, &saved);
            let path = crate::template::write(&template)?;
            print_row!("{}: {}", path.display(), template.summary());
            Ok(())
        }
        [start, name, rest @ ..] if start == "start" && rest.len() <= 1 => {
            let session = rest.first().unwrap_or(name);
            if !crate::protocol::valid_session_name(session) {
                bail!("session names use letters, digits, - and _");
            }
            let template = crate::template::load()
                .0
                .into_iter()
                .find(|t| t.name == *name)
                .with_context(|| format!("no template {name}, see `imkr template ls`"))?;
            let cwd = std::env::current_dir().ok();
            let saved = template.to_saved(session, cwd.as_deref());
            let started = client::start_from(session, saved)?;
            if started {
                print_row!("started {session} from {name}, attach with `imkr -s {session}`");
            } else {
                print_row!("{session} runs already, attach with `imkr -s {session}`");
            }
            Ok(())
        }
        _ => bail!(USAGE),
    }
}
