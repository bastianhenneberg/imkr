//! `imkr update` and `imkr push`.

use anyhow::{Result, bail};

use crate::client;
use crate::protocol::{self, Request};

/// `imkr update`: the running servers become this binary, keeping every
/// pane and the attached clients, see `upgrade`. Every session on this
/// machine, or only `only` (`-s NAME`).
pub fn update(only: Option<String>) -> Result<()> {
    update_to(std::env::current_exe()?, only)
}

/// `imkr upgrade` has to name the path itself: once the binary has been
/// replaced, `current_exe()` reads back as `… (deleted)`, because the running
/// process still holds the old, now unlinked inode.
pub fn update_to(exe: std::path::PathBuf, only: Option<String>) -> Result<()> {
    // A socket of its own outside the runtime directory (tests) is the only
    // one meant; a pane's own `IMKR_SOCKET` lies inside it.
    let own = protocol::test_socket();
    let sockets: Vec<(String, std::path::PathBuf)> = match (only, own) {
        (None, Some(path)) => vec![(path.display().to_string(), path)],
        (Some(name), _) => vec![(name.clone(), protocol::session_socket(&name)?)],
        (None, None) => protocol::sessions()
            .into_iter()
            .filter_map(|name| Some((name.clone(), protocol::session_socket(&name).ok()?)))
            .collect(),
    };
    if sockets.is_empty() {
        anyhow::bail!("no imkr server running");
    }
    let mut failed = Vec::new();
    for (name, socket) in sockets {
        let result = update_at(&socket, &exe);
        match result {
            Ok(panes) => println!("{name}: updated to {} ({panes} panes kept)", exe.display()),
            Err(e) => {
                println!("{name}: {e:#}");
                failed.push(name);
            }
        }
    }
    if !failed.is_empty() {
        anyhow::bail!("not updated: {}", failed.join(", "));
    }
    Ok(())
}

/// Hands the server at `socket` over to `exe` and waits until it answers
/// again. The number of panes it kept.
fn update_at(socket: &std::path::Path, exe: &std::path::Path) -> Result<u64> {
    let reply = client::request_at(
        socket,
        Request::Upgrade {
            exe: exe.to_path_buf(),
        },
    )?;
    let panes = reply["panes"].as_u64().unwrap_or(0);
    // The new server takes the socket over; wait until it answers.
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if client::request_at(socket, Request::List).is_ok() {
            return Ok(panes);
        }
    }
    anyhow::bail!("the server did not come back, see its log next to the socket")
}

/// `imkr push test`: sends a test push the way `[push]` in the config says,
/// and waits to say whether it arrived.
pub fn push(args: &[String]) -> Result<()> {
    if args.first().map(String::as_str) != Some("test") || args.len() > 1 {
        bail!("usage: imkr push test");
    }
    let (config, problem) = crate::config::Config::load();
    if let Some(problem) = problem {
        eprintln!("config: {problem}");
    }
    let push = &config.push;
    let devices = crate::remote::push_targets("test");
    let live = crate::remote::any_device();
    if !push.enabled() && devices.is_empty() && !live {
        bail!(
            "nothing to push to: set ntfy or webhook under [push] in the config, \
             or turn notifications on in the imkr app of a paired phone"
        );
    }
    let mut event = crate::push::Event {
        kind: "test".into(),
        machine: protocol::machine_name(),
        session: protocol::session_name(),
        agent: "imkr".into(),
        text: "can reach you".into(),
        task: "A test from imkr push test".into(),
        link: push.link.clone().unwrap_or_default(),
        ..crate::push::Event::default()
    };
    let mut failed = false;
    if live {
        // `imkr remote` hands it to the phones listening live.
        match crate::persist::state_dir().and_then(|dir| crate::live::spool(&dir, &event)) {
            Ok(id) => {
                event.id = Some(id);
                println!("live: handed to the paired devices that listen");
            }
            Err(e) => {
                failed = true;
                println!("live: {e:#}");
            }
        }
    }
    if let Some(address) = &push.ntfy {
        let Some((server, topic)) = crate::push::ntfy_parts(address) else {
            bail!("not an ntfy topic address: {address} (e.g. https://ntfy.sh/a-topic)");
        };
        match crate::push::post(&server, &crate::push::ntfy_body(&topic, &event)) {
            Ok(()) => println!("ntfy: sent to {topic} on {server}"),
            Err(e) => {
                failed = true;
                println!("ntfy: {e:#}");
            }
        }
    }
    if let Some(address) = &push.webhook {
        match crate::push::post(address, &serde_json::to_value(&event)?) {
            Ok(()) => println!("webhook: sent to {address}"),
            Err(e) => {
                failed = true;
                println!("webhook: {e:#}");
            }
        }
    }
    for device in &devices {
        // The endpoint is the device's secret: its host only.
        let host = crate::push::host_of(&device.endpoint);
        match crate::push::post_to_device(device, &event) {
            Ok(()) => println!("device: sent by {host}"),
            Err(e) => {
                failed = true;
                println!("device by {host}: {e:#}");
            }
        }
    }
    if failed {
        bail!("not every push went out");
    }
    Ok(())
}
