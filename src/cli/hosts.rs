//! `imkr hosts` and `imkr settings`.

use anyhow::{Context, Result, bail};

use crate::client;
use crate::plain::print_row;
use crate::protocol::{self, Request};

use super::ask;

/// `imkr hosts [add NAME [ADDRESS] [--user USER] | rm NAME]`: the other
/// machines this one shows, from the settings and remembered, with the
/// address imkr reaches each by where ssh does not know the name.
pub fn hosts(args: &[String]) -> Result<()> {
    match args {
        [] => {
            list_hosts();
            Ok(())
        }
        [cmd, name, rest @ ..] if cmd == "add" => {
            if !crate::protocol::valid_host_name(name) {
                bail!("{name:?} is no host name");
            }
            if *name == crate::protocol::machine_name() {
                return Ok(());
            }
            let mut route = crate::machines::Route::default();
            let mut words = rest.iter();
            while let Some(word) = words.next() {
                match word.as_str() {
                    "--user" => route.user = words.next().cloned().unwrap_or_default(),
                    address if route.address.is_empty() && !address.starts_with('-') => {
                        address.clone_into(&mut route.address);
                    }
                    _ => bail!("usage: imkr hosts add NAME [ADDRESS] [--user USER]"),
                }
            }
            // By the register's rule, which drops such an entry unsaid.
            let entry = crate::machines::Entry {
                name: name.clone(),
                address: route.address.clone(),
                user: route.user.clone(),
                ..Default::default()
            };
            if !crate::pairing::is_sound(&entry) {
                bail!(
                    "no machine can be reached as {:?} at {:?}",
                    route.user,
                    route.address
                );
            }
            let gated = std::env::var(crate::pairing::GATED_ENV).ok();
            if gated.is_some() && !route.address.is_empty() && crate::machines::is_known_name(name)
            {
                bail!(
                    "{name} is known here: where it is, a paired machine does not change. Run \
                     this on the machine itself"
                );
            }
            // This machine would log in there.
            if gated.is_some()
                && !route.address.is_empty()
                && !crate::machines::is_from(&route.address)
            {
                bail!(
                    "{} is not where this login comes from: a paired machine makes no other \
                     address known here",
                    route.address
                );
            }
            // This machine would ask that one again and again, with its own
            // login.
            if let Some(id) = gated {
                crate::machines::may_add_itself(name, &id)?;
                // Nor by the name alone, which may lead to another machine
                // that is called so. A host known here stays as it is.
                if !client::known_hosts().contains(name) {
                    route = crate::machines::login_route(&id, route.user)?;
                }
            }
            let typed = std::env::var_os(crate::pairing::GATED_ENV).is_none();
            let open = typed && !route.address.is_empty();
            let out = crate::machines::taken_out(name);
            crate::machines::register_add(name, &route)?;
            if route.address.is_empty() {
                match out {
                    Some(when) if crate::machines::taken_out(name).is_none() => {
                        crate::machines::say_back(name, &when);
                    }
                    _ => crate::machines::say_where(name),
                }
            }
            if !route.address.is_empty() {
                crate::machines::remember_route(name, route);
            }
            client::remember_host(name);
            if open {
                crate::machines::open_name(name);
            }
            Ok(())
        }
        [cmd, name] if cmd == "rm" => remove_host(name),
        [cmd] if cmd == "key" => crate::pairing::key_command(),
        [cmd, rest @ ..] if cmd == "pair" => crate::pairing::pair(rest),
        [cmd, rest @ ..] if cmd == "join" => crate::pairing::join(rest),
        [cmd] if cmd == "sync" => hosts_sync(false),
        [cmd, flag] if cmd == "sync" && flag == "--wabe" => hosts_sync(true),
        [cmd] if cmd == "vpn" || cmd == "tailnet" => crate::machines::print_vpn(),
        _ => bail!(
            "usage: imkr hosts [add NAME [ADDRESS] [--user USER] | rm NAME | pair [--listen ADDR] \
             | join ADDRESS | key | sync [--wabe] | vpn]"
        ),
    }
}

/// `imkr hosts`: every machine known here, and how it is reached.
fn list_hosts() {
    let config = crate::config::Config::load().0.hosts;
    let routes = crate::machines::routes();
    let register = crate::machines::register();
    let ids = crate::machines::host_ids();
    let access = crate::pairing::access();
    // Whether imkr lets the machine in here.
    let lets_in = |host: &str| {
        let id = ids.get(host).map_or("", |h| h.id.as_str());
        let key = register
            .iter()
            .find(|e| (!id.is_empty() && e.id == id) || (id.is_empty() && e.name == host))
            .map_or("", |e| e.key.as_str());
        match access(id, key) {
            crate::pairing::Access::Paired => " · paired",
            crate::pairing::Access::ByHand => " · key by hand",
            crate::pairing::Access::None => "",
        }
    };
    let via = |host: &str| {
        let at = match routes.get(host) {
            Some(r) if r.user.is_empty() => format!(" · at {}", r.address),
            Some(r) => format!(" · at {} as {}", r.address, r.user),
            None => String::new(),
        };
        // A second name given on purpose, or a wrong address taken in
        // up to 0.21.229 (#2095): only the user can tell.
        let same = crate::machines::same_machine(&ids, host)
            .map_or_default(|other| format!(" · the same machine as {other}"));
        let claimed =
            crate::machines::claimed(&ids, host).map_or_default(|what| format!(" · {what}"));
        format!("{at}{}{same}{claimed}", lets_in(host))
    };
    for host in &config {
        print_row!("{host:<24} settings{}", via(host));
    }
    let remembered = client::remembered_hosts();
    for host in &remembered {
        if !config.contains(host) {
            print_row!("{host:<24} remembered{}", via(host));
        }
    }
    // The rest of the register: not reached from here yet, or
    // taken out.
    let here = crate::protocol::machine_id();
    // Shown above under the name it was added by.
    let shown = |id: &str| {
        !id.is_empty()
            && ids
                .iter()
                .any(|(name, h)| h.id == id && (config.contains(name) || remembered.contains(name)))
    };
    for entry in &register {
        if entry.id == here
            || shown(&entry.id)
            || config.contains(&entry.name)
            || remembered.contains(&entry.name)
        {
            continue;
        }
        let at = if entry.address.is_empty() {
            String::new()
        } else {
            format!(" · at {}", entry.address)
        };
        let what = if entry.removed {
            "taken out".to_owned()
        } else if let Err(why) = crate::machines::host_name(&entry.name) {
            format!("in the register, not asked: {why:#}")
        } else if crate::machines::is_of_ssh(entry) {
            "in the register, not asked: your ssh config has a host of that name. If it is that \
             one, `imkr hosts add` it"
                .to_owned()
        } else {
            "in the register, not reached yet".to_owned()
        };
        let paired = if entry.removed {
            ""
        } else {
            match access(&entry.id, &entry.key) {
                crate::pairing::Access::Paired => " · paired",
                crate::pairing::Access::ByHand => " · key by hand",
                crate::pairing::Access::None => "",
            }
        };
        print_row!("{:<24} {what}{at}{paired}", entry.name);
    }
    for shared in crate::machines::shared_names() {
        print_row!("{shared}. Until then neither speaks for its user here.");
    }
}

/// `imkr hosts rm NAME`, or the id of a machine that shares its name.
fn remove_host(name: &str) -> Result<()> {
    if name == crate::protocol::machine_name() || name == crate::protocol::machine_id() {
        bail!(
            "{name} is this machine: take it out on another one. One that only goes by its name \
             goes by its id, `imkr hosts rm ID`"
        );
    }
    let meanings = crate::machines::meanings(name);
    if !meanings.is_empty() {
        let listed: Vec<String> = meanings
            .iter()
            .map(|e| format!("{} ({:?})", e.id, e.name))
            .collect();
        bail!(
            "which machine {name} means is not clear, as one has or had that name here: {}. Take \
             out the one you mean with `imkr hosts rm ID`, each of them if it is one machine \
             installed anew",
            listed.join(", ")
        );
    }
    // Who each name stands for is forgotten with the machine.
    let names: Vec<(String, Vec<String>)> = crate::machines::register()
        .into_iter()
        .filter(|e| !e.id.is_empty())
        .map(|e| (e.id.clone(), crate::machines::names_of(&e.id)))
        .collect();
    // Out of the register too, on every machine: finding it over
    // another one must not bring it back.
    let (registered, changes) = crate::machines::register_remove(name);
    for (other, id) in &registered {
        print_row!("Taken out: {}", format!("{other} {id}").trim_end());
    }
    let forgotten = client::forget_host(name);
    if registered.is_empty() {
        if !forgotten {
            bail!("{name} is not remembered; hosts from the settings go there");
        }
        print_row!(
            "{name} is no host here any more. No machine of that name is in the register: \
             `imkr hosts` shows who still gets in."
        );
    }
    // The next machine of that name would get what waits for this one.
    let gone = |id: &String| registered.iter().any(|(_, its)| its == id);
    let meant = |to: &str| {
        let to = crate::machines::folded(to);
        to == crate::machines::folded(name)
            || names.iter().any(|(id, its)| gone(id) && its.contains(&to))
    };
    match client::take_outbox(meant).len() {
        0 => {}
        1 => println!("1 message that waited for it is dropped."),
        n => println!("{n} messages that waited for it are dropped."),
    }
    if changes.failed {
        bail!(
            "{name} is out of the register, but its key may still be let in here: mend that and \
             run `imkr hosts rm {}` again",
            crate::plain::word(name)
        );
    }
    if !changes.removed.is_empty() {
        print_row!(
            "{name} is no longer let in here; the other machines take its key out \
             once the register reaches them."
        );
    }
    let access = crate::pairing::access();
    let went = |e: &crate::machines::Entry| registered.contains(&(e.name.clone(), e.id.clone()));
    if crate::machines::register()
        .iter()
        .any(|e| went(e) && access(&e.id, &e.key) == crate::pairing::Access::ByHand)
    {
        println!(
            "Its key is also in ~/.ssh/authorized_keys by a line someone wrote: \
             imkr leaves that line alone."
        );
    }
    // Last, as the above asks by it.
    crate::machines::forget_id(name);
    Ok(())
}

/// How long another machine may take to fetch a release and move its
/// sessions over to it.
const UPGRADES_WITHIN: std::time::Duration = std::time::Duration::from_mins(15);

/// `imkr hosts sync`: every known machine gets the latest release, all at
/// once: installed where imkr is missing, upgraded with its sessions
/// elsewhere. With `wabe` each then installs or upgrades its Wabe.
fn hosts_sync(wabe: bool) -> Result<()> {
    let hosts = known_hosts()?;
    let threads: Vec<_> = hosts
        .into_iter()
        .map(|host| {
            std::thread::spawn(move || {
                let result = latest_on(&host).map(|(imkr, stands)| {
                    let stands = if wabe { install_wabe_on(&host) } else { stands };
                    joined(&[&imkr, &stands])
                });
                (host, result)
            })
        })
        .collect();
    let mut failed = false;
    let mut current = Vec::new();
    for thread in threads {
        let Ok((host, result)) = thread.join() else {
            continue;
        };
        match result {
            Ok(done) => {
                print_row!("{host:<20} {done}");
                current.push(host);
            }
            Err(e) => {
                failed = true;
                print_row!("{host:<20} {e:#}");
            }
        }
    }
    // Then the settings, one machine after the other: two at once would
    // write the same files here.
    for host in current {
        match sync_settings_with(&host, false) {
            Ok(done) => print_row!("{host:<20} {done}"),
            Err(e) => {
                failed = true;
                print_row!("{host:<20} settings: {e:#}");
            }
        }
    }
    if failed {
        bail!("not every machine is up to date");
    }
    Ok(())
}

/// Puts the latest release on `host`: what was done, and the `wabe:` line
/// it gave.
fn latest_on(host: &str) -> Result<(String, String)> {
    if !client::installed_on(host)? {
        let wabe = client::install_on(host, false)?;
        return Ok(("installed the latest release".to_owned(), wabe));
    }
    let out = client::remote_output_within(host, &["upgrade"], "", UPGRADES_WITHIN)?;
    let done = out
        .lines()
        .filter(|line| !line.starts_with("wabe:"))
        .filter(|line| {
            line.contains("->") || line.contains("already") || line.contains("updated to")
        })
        .collect::<Vec<_>>()
        .join("; ");
    Ok((done, client::wabe_lines(&out)))
}

/// Runs `imkr wabe install` on `host`: its `wabe:` line, also of a run that
/// failed, or why there is none (a machine that lets this one in only
/// through `imkr gate` refuses it). Not an error of the sync, which is
/// about imkr.
fn install_wabe_on(host: &str) -> String {
    let said = match client::remote_ended(host, &["wabe", "install"], "", Some(UPGRADES_WITHIN)) {
        Ok(Some(out)) => match client::wabe_lines(&String::from_utf8_lossy(&out.stdout)) {
            // The first line only: an imkr from before the command puts its
            // whole help behind the error.
            line if line.is_empty() => String::from_utf8_lossy(&out.stderr)
                .trim()
                .lines()
                .next()
                .unwrap_or("it did not say why")
                .to_owned(),
            line => return line,
        },
        Ok(None) => format!("no answer within {} min", UPGRADES_WITHIN.as_secs() / 60),
        Err(e) => format!("{e:#}"),
    };
    format!("wabe: not installed: {said}")
}

/// The parts that say something, joined by `; `.
fn joined(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("; ")
}

/// The other machines: from the config, then the remembered ones.
fn known_hosts() -> Result<Vec<String>> {
    let mut hosts = crate::config::Config::load().0.hosts;
    for host in client::remembered_hosts() {
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    if hosts.is_empty() {
        bail!("no other machines known: `imkr hosts add NAME` or `imkr --host NAME`");
    }
    Ok(hosts)
}

/// `imkr settings check`: every setting of the config that does not count
/// as written, each time, with its line and what applies instead.
fn settings_check() -> Result<()> {
    let path = crate::config::path()?;
    // The list of accounts is a settings file too, and travels with them.
    crate::account::Store::here()?.check()?;
    let Some(text) = crate::config::read(&path).context(crate::config::tolerant::ALL_DEFAULTS)?
    else {
        print_row!("{}: no file, every setting has its default", path.display());
        return Ok(());
    };
    let (config, problems) = crate::config::tolerant::parse(&text);
    let file = path.display().to_string();
    for problem in &problems {
        print_row!("{}", problem.describe(&file));
    }
    if config.unread.is_some() {
        bail!("{}", crate::config::tolerant::ALL_DEFAULTS);
    }
    match problems.len() {
        0 => {
            print_row!("{file}: every setting applies as written");
            Ok(())
        }
        1 => bail!("1 line needs a look, every other setting applies"),
        n => bail!("{n} lines need a look, every other setting applies"),
    }
}

/// `imkr settings <sync [--yes] [HOST…] | export | import | check>`: the settings
/// shared with the other machines, see `settings`. `export` (`--links`: also
/// files that are links) and `import` are what `sync` runs there; `check` is `settings_check`.
pub fn settings(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr settings sync [--yes] [HOST…] | imkr settings check";
    match args {
        [cmd] if cmd == "check" => settings_check(),
        [cmd] if cmd == "export" => {
            println!(
                "{}",
                serde_json::to_string(&crate::settings::collect(false)?)?
            );
            Ok(())
        }
        [cmd, links] if cmd == "export" && links == "--links" => {
            println!(
                "{}",
                serde_json::to_string(&crate::settings::collect(true)?)?
            );
            Ok(())
        }
        [cmd] if cmd == "import" => {
            let mut items: Vec<crate::settings::Item> = serde_json::from_reader(std::io::stdin())?;
            let gated = std::env::var_os(crate::pairing::GATED_ENV).is_some();
            let (accounts, commands) = if gated {
                (
                    crate::settings::leave_providers(&mut items)?,
                    crate::settings::leave_commands(&mut items)?,
                )
            } else {
                (Vec::new(), Vec::new())
            };
            let written = crate::settings::apply(&items)?;
            reload_settings();
            print_row!("{}", written.join(", "));
            // From the second line on the other side shows it to its user.
            if !accounts.is_empty() {
                print_row!(
                    "left out {}: an account with its own server comes only with a sync started there",
                    accounts.join(", ")
                );
            }
            if !commands.is_empty() {
                print_row!(
                    "left out {}: besides how imkr looks and its keys, settings come only with a \
                     sync started there",
                    commands.join(", ")
                );
            }
            Ok(())
        }
        [cmd, rest @ ..] if cmd == "sync" => {
            let yes = rest.iter().any(|a| a == "--yes" || a == "-y");
            let named: Vec<String> = rest
                .iter()
                .filter(|a| !a.starts_with('-'))
                .cloned()
                .collect();
            let hosts = if named.is_empty() {
                known_hosts()?
            } else {
                named
            };
            let mut failed = false;
            for host in hosts {
                match sync_settings_with(&host, yes) {
                    Ok(done) => print_row!("{host:<20} {done}"),
                    Err(e) => {
                        failed = true;
                        print_row!("{host:<20} {e:#}");
                    }
                }
            }
            if failed {
                bail!("not every machine was synced");
            }
            Ok(())
        }
        _ => bail!(USAGE),
    }
}

/// The settings with `host`: what goes which way, listed, then copied,
/// after asking unless `yes`. Says in one line what happened.
fn sync_settings_with(host: &str, yes: bool) -> Result<String> {
    use crate::settings::{Way, picked, plan};
    let whole = client::remote_output(host, &["settings", "export", "--links"], "");
    // An imkr up to 0.21.228 does not know that, nor says which files it
    // leaves out.
    let older = whole.as_ref().is_err_and(|e| {
        e.downcast_ref::<client::RemoteRejected>()
            .is_some_and(|said| said.0.contains("usage: imkr settings"))
    });
    let out = if older {
        client::remote_output(host, &["settings", "export"], "")
    } else {
        whole
    }
    .context("could not read its settings (is imkr there up to date? `imkr hosts sync`)")?;
    let remote: Vec<crate::settings::Item> =
        serde_json::from_str(&out).context("its settings did not come as expected")?;
    // An older imkr there sends its files unchecked.
    crate::settings::check(&remote).with_context(|| format!("on {host}"))?;
    let mut local = crate::settings::collect(true)?;
    let unsaid = if older {
        crate::settings::leave_unsaid(&mut local, &remote)
    } else {
        Vec::new()
    };
    for path in &unsaid {
        print_row!(
            "{host:<20} {path}: left alone. imkr there is older and did not send one: it may be \
             a link or unreadable. Update it first: imkr hosts sync"
        );
    }
    let base = crate::settings::base(host);
    let (steps, mut undecided) = plan(&local, &remote, base.as_deref());
    for path in &undecided {
        print_row!("{host:<20} {path}: unresolved, left alone");
    }
    undecided.extend(unsaid);
    if steps.is_empty() {
        if undecided.is_empty() {
            crate::settings::remember_base(host, &crate::settings::collect(true)?)?;
            return Ok("settings: the same".into());
        }
        return Ok(
            "settings: unresolved differences kept; align them manually and sync again".into(),
        );
    }
    print_row!("{host:<20} settings:");
    for step in &steps {
        let arrow = match step.way {
            Way::Pull => "← here ",
            Way::Push => "→ there",
        };
        print_row!("  {arrow}  {} ({})", step.path, step.why);
    }
    if !yes && !ask(&format!("Copy these between here and {host}?"))? {
        return Ok("settings: left as they were".into());
    }
    let pulls = picked(&remote, &steps, Way::Pull);
    let pushes = picked(&local, &steps, Way::Push);
    if !pulls.is_empty() {
        crate::settings::apply(&pulls)?;
        reload_settings();
    }
    let (mut left_out, mut went) = (false, 0);
    if !pushes.is_empty() {
        let said = client::remote_output(
            host,
            &["settings", "import"],
            &serde_json::to_string(&pushes)?,
        )?;
        // What it wrote is on the first line.
        let written = said.lines().next().unwrap_or_default();
        went = pushes.iter().filter(|i| written.contains(&i.path)).count();
        for line in said.lines().skip(1) {
            left_out = true;
            print_row!("{host:<20} {line}");
        }
    }
    // Never record one side of an unresolved config as a shared baseline:
    // the next run would mistake that difference for a remote edit.
    // Keep first-sync rules until the conflicting values are aligned.
    if undecided.is_empty() {
        let mut both = crate::settings::collect(true)?;
        if left_out {
            let there = client::remote_output(host, &["settings", "export", "--links"], "")?;
            both = crate::settings::agreed(
                both,
                &serde_json::from_str::<Vec<crate::settings::Item>>(&there)?,
                &base.unwrap_or_default(),
            );
        }
        crate::settings::remember_base(host, &both)?;
    }
    Ok(format!(
        "settings: {} came here, {} went there (replaced ones in .sync-backup next to each config)",
        pulls.len(),
        went
    ))
}

/// Tells every session here to read its config and plugins again.
fn reload_settings() {
    for name in protocol::sessions() {
        if let Ok(path) = protocol::session_socket(&name) {
            let _ = client::request_at(&path, Request::ReloadConfig);
        }
    }
}
