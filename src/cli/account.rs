//! `imkr account`: the agents' accounts.

use std::fmt::Write as _;
use std::io::Read;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::account::{Account, Store, TOOLS};
use crate::client;
use crate::protocol::{self, Request};

use super::{take_flag, take_pane, take_value};

/// Said when `account` takes a name that `other` had before.
fn old_name_taken(account: &crate::account::Account, other: &crate::account::Account) -> String {
    format!(
        "warning: {} was an old name of account {}: agents of it started under that name use \
         the login of {} from now on; restart them with `imkr account switch {}:{} --pane N`",
        account.name, other.name, account.name, other.tool, other.name
    )
}

/// `imkr account …`: several accounts of Claude Code and Codex here, see
/// `account`. A name may say its agent, `claude:privat`, where both have it.
pub fn account(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr account [ls [--json]] | add claude|codex NAME [--url URL] [--model M] \
                         [--token-stdin | --token KEY] | login NAME | rm NAME | sync | env NAME \
                         | run NAME -- COMMAND… | use NAME | switch NAME [--pane N] [--json] [--brief FILE] [--dir DIR] [--source-session UUID] \
                         | default [NAME] | rename NAME NEW | usage [--json]";
    // How much each account used of its plan; `--wait` keeps it on screen
    // in the popup of Ctrl+B s u.
    if args.first().is_some_and(|a| a == "usage") {
        return usage(&args[1..]);
    }
    let store = Store::here()?;
    let mut rest: Vec<String> = args.to_vec();
    let switch = SwitchOptions::take(&mut rest)?;
    let token_stdin = take_flag(&mut rest, "--token-stdin");
    let url = take_value(&mut rest, "--url")?;
    let model = take_value(&mut rest, "--model")?;
    let token = take_value(&mut rest, "--token")?;
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    match rest.as_slice() {
        // For programs (the AI Brain harness reads back where its MCP
        // entry landed): every account with its directory and, for
        // Claude, the `.claude.json` that `sync` fills.
        ["ls", "--json"] => list_json(&store),
        [] | ["ls"] => {
            list(&store);
            Ok(())
        }
        // Again for an account there is: logged in anew, in that place and
        // no other; logins are never moved between places.
        ["add", tool, name] if url.is_none() && token.is_none() && !token_stdin => {
            add_subscription(&store, tool, name)
        }
        ["add", tool, name] => {
            let token = match (token, token_stdin) {
                (Some(token), _) => Some(token),
                (None, true) => {
                    let mut text = String::new();
                    std::io::stdin().read_to_string(&mut text)?;
                    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
                }
                (None, false) => None,
            };
            add_with_key(
                &store,
                Account {
                    name: (*name).to_owned(),
                    tool: (*tool).to_owned(),
                    url,
                    token,
                    model,
                },
            )
        }
        ["default"] => {
            show_defaults(&store);
            Ok(())
        }
        // New shells start in it, in every session here; running agents
        // keep theirs (`switch` moves one).
        ["default", given] => set_default(&store, &pick(&store, given)?),
        ["login", given] => login(&store, &pick(&store, given)?),
        ["rename", given, new] => rename(&store, &pick(&store, given)?, new),
        // In the session this runs in: for new shells, or the agent of a
        // pane right away.
        ["use" | "switch", given] => {
            use_or_switch(&pick(&store, given)?, rest[0] == "switch", switch)
        }
        ["rm" | "remove", given] => {
            let account = pick(&store, given)?;
            if account.is_standard() {
                bail!("`standard` is the agent's own directory, it stays");
            }
            store.remove(&account.tool, &account.name)?;
            println!("{} account {} removed", account.tool, account.name);
            Ok(())
        }
        ["sync"] => {
            for account in store.load() {
                let linked = store.link_shared(&account)?;
                if !linked.is_empty() {
                    println!(
                        "{}:{}: linked {}",
                        account.tool,
                        account.name,
                        linked.join(", ")
                    );
                }
            }
            println!("accounts share what is new, and Claude's MCP servers again");
            Ok(())
        }
        ["env", given] => {
            for (name, value) in store.env(&pick(&store, given)?) {
                println!("export {name}={}", client::sh_quote(&value));
            }
            Ok(())
        }
        ["run", given, "--", command @ ..] | ["run", given, command @ ..]
            if !command.is_empty() =>
        {
            run_in(&store, &pick(&store, given)?, command)
        }
        _ => bail!(USAGE),
    }
}

/// `imkr account usage [--json] [--wait]`: how much each account used of
/// its plan.
fn usage(args: &[String]) -> Result<()> {
    let mut rest = args.to_vec();
    let json = take_flag(&mut rest, "--json");
    let wait = take_flag(&mut rest, "--wait");
    if wait {
        println!("asking the accounts …");
    }
    let report = match crate::usage::report() {
        Ok(report) => report,
        // In the popup the error has to stay readable: without the
        // wait it was gone before anyone saw it.
        Err(e) if wait => {
            print!("\x1b[1A\x1b[2K");
            println!("imkr account usage: {e:#}");
            print!("\nEnter closes. ");
            std::io::Write::flush(&mut std::io::stdout())?;
            let _ = std::io::stdin().read_line(&mut String::new());
            std::process::exit(1);
        }
        Err(e) => return Err(e),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        if wait {
            print!("\x1b[1A\x1b[2K");
        }
        let colour = std::io::IsTerminal::is_terminal(&std::io::stdout());
        print!("{}", crate::usage::print(&report, colour));
    }
    if wait {
        print!("\nEnter closes. ");
        std::io::Write::flush(&mut std::io::stdout())?;
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    Ok(())
}

/// `NAME` or `tool:NAME`, the only one of that name if no tool is said.
fn pick(store: &Store, given: &str) -> Result<Account> {
    let (tool, name) = match given.split_once(':') {
        Some((tool, name)) => (Some(tool), name),
        None => (None, given),
    };
    let found: Vec<Account> = TOOLS
        .iter()
        .filter(|t| tool.is_none_or(|tool| tool == **t))
        .filter_map(|t| store.named(t, name))
        .collect();
    match found.as_slice() {
        [one] => Ok(one.clone()),
        // By name only: the login in it is no name of it (`info` used to
        // find the account `acme`, and changed with every login).
        // Not "no account" if it only cannot be told.
        [] => match store
            .check()
            .map(|()| TOOLS)?
            .iter()
            .filter(|t| tool.is_none_or(|tool| tool == **t))
            .find_map(|t| store.logged_in_as(t, name))
        {
            Some(there) => bail!(
                "no account {given}; {name} is logged in to account {}: say {}:{}",
                store.label(&there),
                there.tool,
                there.name
            ),
            None => bail!("no account {given}, see `imkr account`"),
        },
        _ => bail!("both agents have an account {name}: say claude:{name} or codex:{name}"),
    }
}

/// Says that the list of accounts cannot be read, where it is shown: it
/// looks as if there were none.
fn say_unread(store: &Store) {
    if let Err(e) = store.check() {
        eprintln!("imkr: {e:#}; only the agents' own accounts are known until it is repaired");
    }
}

/// The options only `imkr account switch` takes.
struct SwitchOptions {
    json: bool,
    pane: Option<crate::layout::PaneId>,
    brief: Option<std::path::PathBuf>,
    dir: Option<std::path::PathBuf>,
    source_session: Option<String>,
}

impl SwitchOptions {
    /// Takes them out of `rest`, refusing those that belong to `switch`
    /// alone when another subcommand is given.
    fn take(rest: &mut Vec<String>) -> Result<Self> {
        let json = rest.first().is_some_and(|arg| arg == "switch") && take_flag(rest, "--json");
        let pane = take_pane(rest)?;
        let absolute = |path: String| -> std::io::Result<std::path::PathBuf> {
            let path = std::path::PathBuf::from(path);
            if path.is_absolute() {
                Ok(path)
            } else {
                std::env::current_dir().map(|cwd| cwd.join(path))
            }
        };
        let brief = take_value(rest, "--brief")?.map(absolute).transpose()?;
        let dir = take_value(rest, "--dir")?.map(absolute).transpose()?;
        let source_session = take_value(rest, "--source-session")?;
        if (brief.is_some() || dir.is_some() || source_session.is_some())
            && rest.first().is_none_or(|arg| arg != "switch")
        {
            bail!("--brief, --dir and --source-session are only for account switch");
        }
        Ok(Self {
            json,
            pane,
            brief,
            dir,
            source_session,
        })
    }
}

/// `imkr account ls --json`.
fn list_json(store: &Store) -> Result<()> {
    say_unread(store);
    let mut out = Vec::new();
    for tool in TOOLS {
        let default = store.default_of(tool);
        let marked = store.default_set(tool);
        for account in store.listed(tool) {
            let dir = store
                .dir_of(&account)
                .unwrap_or_else(|| store.usual_dir(tool));
            let claude_json = (*tool == "claude").then(|| match store.dir_of(&account) {
                Some(dir) => dir.join(".claude.json"),
                None => store.home.join(".claude.json"),
            });
            out.push(serde_json::json!({
                "tool": tool,
                "name": account.name,
                "standard": account.name == default,
                "marked_standard": marked.as_deref() == Some(account.name.as_str()),
                "was": store.last_identity(&account).map(|who| who.shown),
                "dir": dir,
                "claude_json": claude_json,
                "logged_in": store.logged_in(&account),
                "login": store.identity(&account).map(|who| who.shown),
                "provider": account.url.as_ref().map(|_| account.kind()),
            }));
        }
    }
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

/// `imkr account` and `imkr account ls`: every account, one line each.
fn list(store: &Store) {
    say_unread(store);
    // What was last measured, if recently; nothing is shown
    // without numbers, and nothing is asked of Anthropic here —
    // `imkr account usage` is what measures.
    let numbers = crate::usage::cached(600).unwrap_or_default();
    for tool in TOOLS {
        println!("{tool}");
        let default = store.default_of(tool);
        let marked = store.default_set(tool);
        for account in store.listed(tool) {
            // By its own name — who is logged in there stands
            // beside it; `(standard)` for the one marked as such.
            let mut name = store.label(&account);
            let is_marked = match &marked {
                Some(marked) => *marked == account.name,
                None => account.name == default,
            };
            if is_marked {
                name.push_str(" (standard)");
            }
            let note = account_note(store, &account, &default, is_marked, &numbers);
            println!("  {name:<24}{note}");
        }
    }
    // What really happens, for the setting this machine has:
    // the old line described the fallback as a fact and was read
    // on a machine where it was switched off.
    let config = crate::config::Config::load().0;
    println!("{}", config.account_fallback.explained());
    println!(
        "{}",
        crate::config::switch_at_explained(config.account_switch_at, config.account_fallback)
    );
}

/// What `imkr account ls` says beside an account's name: its provider and
/// login, what is wrong with the login, and how much of its plan is used.
fn account_note(
    store: &Store,
    account: &Account,
    default: &str,
    is_marked: bool,
    numbers: &[crate::usage::AccountUsage],
) -> String {
    let tool = account.tool.as_str();
    let mut note = String::new();
    if account.url.is_some() {
        let _ = write!(note, "  {}", account.kind());
    }
    if let Some(who) = store.identity(account) {
        let _ = write!(note, "  {}", who.shown);
    }
    let was = store
        .last_identity(account)
        .map_or_default(|who| format!(" (was {})", who.shown));
    if store.login_dead(account) {
        let _ = write!(
            note,
            "  logged out{was}: `imkr account login {}:{}`",
            account.tool, account.name
        );
    } else if !store.logged_in(account) {
        let _ = write!(
            note,
            "  not logged in{was}: `imkr account login {}:{}`",
            account.tool, account.name
        );
    }
    if is_marked && account.name != default {
        let _ = write!(
            note,
            "; new agents start in {} meanwhile",
            store
                .find(tool, default)
                .map(|a| store.label(&a))
                .unwrap_or(default.to_owned())
        );
    }
    if let Some(ends) = crate::login::login_ends_soon(store, account) {
        let _ = write!(
            note,
            "  login ends {}: `imkr account login {}:{}`",
            crate::usage::reset_label(ends, crate::persist::now()),
            account.tool,
            account.name
        );
    }
    if let Some(window) = crate::usage::numbers_for(numbers, account.tool.as_str(), &account.name)
        .and_then(crate::usage::deciding)
    {
        let _ = write!(note, "  {}", crate::usage::window_label(window));
    }
    if let Some(until) = store.used_up_until(account) {
        let _ = write!(note, "  used up until {until}");
    }
    if let Some(other) = store.same_login(account) {
        let _ = write!(
            note,
            "  SAME LOGIN as {}: logging in one of them can log the other out",
            store.label(&other)
        );
    }
    note
}

/// `imkr account add TOOL NAME` for a subscription: added and logged in,
/// or logged in again if it is there.
fn add_subscription(store: &Store, tool: &str, name: &str) -> Result<()> {
    // By this very name: an old one of another account is free.
    if let Some(there) = store.find(tool, name).filter(|a| a.name == name) {
        println!("{tool} account {name} is there already: logging it in again");
        return login(store, &there);
    }
    let had_it = store.find(tool, name);
    let account = store.add(Account {
        name: name.to_owned(),
        tool: tool.to_owned(),
        url: None,
        token: None,
        model: None,
    })?;
    println!("{} account {} added", account.tool, account.name);
    if let Some(other) = had_it {
        println!("{}", old_name_taken(&account, &other));
    }
    login(store, &account)
}

/// `imkr account add TOOL NAME` with `--url`, `--token` or `--model`:
/// a provider needs no login, a subscription does.
fn add_with_key(store: &Store, new: Account) -> Result<()> {
    let provider = new.url.is_some();
    let had_it = store.find(&new.tool, &new.name);
    let account = store.add(new)?;
    println!("{} account {} added", account.tool, account.name);
    if let Some(other) = had_it {
        println!("{}", old_name_taken(&account, &other));
    }
    if !provider {
        login(store, &account)?;
    }
    Ok(())
}

/// `imkr account default`: the standard account of each agent.
fn show_defaults(store: &Store) {
    say_unread(store);
    for tool in TOOLS {
        let now = store.default_of(tool);
        let label = |name: &str| {
            store
                .find(tool, name)
                .map_or_else(|| name.to_owned(), |a| store.label(&a))
        };
        match store.default_set(tool) {
            Some(marked) if marked != now => println!(
                "{tool}: {} (not logged in: new agents start in {} meanwhile)",
                label(&marked),
                label(&now)
            ),
            _ => println!("{tool}: {}", label(&now)),
        }
    }
}

/// `imkr account default NAME`.
fn set_default(store: &Store, account: &Account) -> Result<()> {
    store.set_default(account)?;
    println!(
        "{} account {} is the standard: new shells start in it; running agents keep \
         theirs, `imkr account switch {}:{} --pane N` moves one",
        account.tool,
        store.label(account),
        account.tool,
        account.name
    );
    if !store.logged_in(account) {
        println!(
            "it is not logged in yet: `imkr account login {}:{}` — until then new \
             agents start in {}",
            account.tool,
            account.name,
            store.default_of(&account.tool)
        );
    }
    Ok(())
}

/// `imkr account rename NAME NEW`.
fn rename(store: &Store, account: &Account, new: &str) -> Result<()> {
    if account.is_standard() {
        bail!(
            "`~/.{}` is the agents' own directory: it has no name to change",
            account.tool
        );
    }
    // Whose old name this is, if another account had it.
    let had_it = store
        .find(&account.tool, new)
        .filter(|other| other.name != account.name);
    let renamed = store.rename(&account.tool, &account.name, new)?;
    println!(
        "{} account {} is now {}; running agents go on (the old directory links to the \
         new one)",
        renamed.tool, account.name, renamed.name
    );
    if let Some(other) = had_it {
        println!("{}", old_name_taken(&renamed, &other));
    }
    Ok(())
}

/// A server that hangs up on the switch does not know it: it runs an imkr
/// from before durable handoffs. Any other error, a refusal above all
/// ("a message is typed in pane 3 …"), is passed on as the server said it.
fn older_server(e: anyhow::Error) -> anyhow::Error {
    if client::hung_up(&e) {
        e.context(
            "account switch requires an updated server supporting durable handoffs; \
             no legacy fallback",
        )
    } else {
        e
    }
}

/// `imkr account use NAME` (new shells of this session) or `switch NAME`
/// (the agent of a pane, right away).
fn use_or_switch(account: &Account, now: bool, switch: SwitchOptions) -> Result<()> {
    if now && switch.pane.is_none() {
        bail!("which pane? `--pane N`, or run it in the pane");
    }
    let request = if now {
        Request::SwitchAccount {
            tool: account.tool.clone(),
            name: account.name.clone(),
            pane: switch.pane.expect("switch requires a pane"),
            brief: switch.brief,
            dir: switch.dir,
            source_session: switch.source_session,
        }
    } else {
        Request::UseAccount {
            tool: account.tool.clone(),
            name: account.name.clone(),
            pane: None,
        }
    };
    let reply = if now {
        client::request(request).map_err(older_server)?
    } else {
        client::request(request)?
    };
    if now && switch.json {
        println!("{}", serde_json::to_string(&reply)?);
    } else if now && reply["handoff"].is_string() {
        println!("Handoff saved, starting {} …", account.tool);
    } else if now {
        // It restarts the agent — the environment of a running
        // process cannot be changed. Saying “goes on” read as
        // harmless and cost a session.
        println!(
            "pane {}: starts {} in account {} ({} conversation)",
            reply["pane"],
            account.tool,
            account.name,
            reply["conversation"].as_str().unwrap_or("same")
        );
    } else {
        println!(
            "new shells of this session use {} account {}; running agents keep theirs \
             (`imkr account switch {}:{} --pane N`)",
            account.tool, account.name, account.tool, account.name
        );
    }
    Ok(())
}

/// `imkr account run NAME -- COMMAND…`: runs a command in an account,
/// replacing this process.
fn run_in(store: &Store, account: &Account, command: &[&str]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    store.link_shared(account)?;
    // A conversation of another own account resumed here would
    // stop at Claude Code's account question; a failure
    // costs the question, not the start.
    let _ = store.approve_moves(account);
    let mut run = Command::new(command[0]);
    run.args(&command[1..]);
    // Nothing of the account the shell started with stays.
    for name in crate::account::variables(&account.tool) {
        run.env_remove(name);
    }
    let error = run.envs(store.env(account)).exec();
    Err(error).with_context(|| format!("could not run {}", command[0]))
}

/// Logs a subscription in: its agent in this terminal, with its directory.
fn login(store: &crate::account::Store, account: &crate::account::Account) -> Result<()> {
    if account.url.is_some() || (account.is_standard() && account.tool != "claude") {
        println!("{} needs no login", account.name);
        return Ok(());
    }
    use std::io::IsTerminal;
    let command = crate::account::login_command(account);
    if !std::io::stdin().is_terminal() {
        println!(
            "log it in from a terminal: `imkr account login {}:{}`",
            account.tool, account.name
        );
        return Ok(());
    }
    let before = store.last_identity(account);
    let place = store
        .dir_of(account)
        .unwrap_or_else(|| store.usual_dir(&account.tool));
    if account.tool == "claude" {
        println!(
            "Claude Code starts in account {} ({}): log in, then leave it with /exit.",
            store.label(account),
            place.display()
        );
        // The browser decides who logs in, not imkr: claude.ai signs in
        // whoever it is signed in as there.
        match &before {
            Some(was) => println!(
                "It was {}: claude.ai in the browser must be signed in as {} too, \
                 or this account becomes whoever it is signed in as.",
                was.shown, was.shown
            ),
            None => println!(
                "claude.ai in the browser decides who: check who it is signed in as first."
            ),
        }
    }
    let mut run = Command::new(&command[0]);
    run.args(&command[1..]);
    // Into this account's directory, not the one the shell started with.
    for name in crate::account::variables(&account.tool) {
        run.env_remove(name);
    }
    let status = run
        .envs(store.env(account))
        .status()
        .with_context(|| format!("could not run {}", command[0]))?;
    if store.logged_in(account) {
        let now = store.identity(account);
        println!(
            "{} account {} is logged in{}",
            account.tool,
            store.label(account),
            now.as_ref()
                .map_or_default(|who| format!(" as {}", who.shown))
        );
        for line in login_warnings(store, account, before.as_ref(), now.as_ref()) {
            println!("{line}");
        }
    } else if !status.success() {
        println!(
            "not logged in; again with `imkr account login {}:{}`",
            account.tool, account.name
        );
    }
    Ok(())
}

/// What to say after a login: another person than before in this place,
/// or a login another place has too — logging in one of the two can log
/// the other out, and both renew the same login.
fn login_warnings(
    store: &crate::account::Store,
    account: &crate::account::Account,
    before: Option<&crate::account::Identity>,
    now: Option<&crate::account::Identity>,
) -> Vec<String> {
    let mut said = Vec::new();
    if let (Some(was), Some(now)) = (before, now)
        && was.key != now.key
    {
        said.push(format!(
            "careful: account {} was {} and is {} now — the browser was signed in as {}. \
             Every agent running in {} uses {} from now on. Wrong? Sign the browser in as {} \
             and `imkr account login {}:{}` again.",
            store.label(account),
            was.shown,
            now.shown,
            now.shown,
            store.label(account),
            now.shown,
            was.shown,
            account.tool,
            account.name
        ));
        if account_in_use(&account.tool, &account.name) {
            said.push(format!(
                "agents running in {} right now will show Claude Code's \"This session belongs \
                 to another account\": their conversations started as {}.",
                store.label(account),
                was.shown
            ));
        }
    }
    if let Some(other) = store.same_login(account) {
        said.push(format!(
            "careful: {} is logged in to account {} as well. Two places with one login can log \
             each other out; log one of them in as someone else, or `imkr account rm {}:{}`.",
            now.map_or("the same login", |who| who.shown.as_str()),
            store.label(&other),
            account.tool,
            account.name
        ));
    }
    said
}

/// Whether an agent in a session here runs in account `tool:name`.
fn account_in_use(tool: &str, name: &str) -> bool {
    protocol::sessions().into_iter().any(|session| {
        protocol::session_socket(&session)
            .and_then(|socket| client::request_at(&socket, Request::List))
            .ok()
            .and_then(|panes| panes.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .any(|p| p["program"].as_str() == Some(tool) && p["account"].as_str() == Some(name))
    })
}

#[cfg(test)]
mod tests {
    use crate::protocol::{ClientMsg, Request, ServerMsg};

    /// What a switch fails with against a server that `answer`s the
    /// request: with its reply, or `None` to hang up as an older server
    /// does on a request it cannot read.
    fn switch_against(name: &str, answer: Option<&str>) -> String {
        let dir = crate::testdir::root().join(format!("imkr-switch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let answer = answer.map(str::to_owned);
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = ClientMsg::read_from(&mut stream).unwrap();
            if let Some(answer) = answer {
                ServerMsg::Reply(Err(answer)).write_to(&mut stream).unwrap();
            }
        });
        let request = Request::SwitchAccount {
            tool: "claude".into(),
            name: "work".into(),
            pane: 3,
            brief: None,
            dir: None,
            source_session: None,
        };
        let e = crate::client::request_at(&socket, request).unwrap_err();
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        format!("{:#}", super::older_server(e))
    }

    /// The server's refusal comes through as it said it; only a server
    /// that hangs up is told to be updated.
    #[test]
    fn a_refused_switch_says_why_and_only_an_older_server_is_told_to_update() {
        let refusal = "a message is typed in pane 3 and not taken yet: a switch restarts \
                       claude and would throw it away. Wait until the agent takes it, or \
                       switch after.";
        assert_eq!(switch_against("refused", Some(refusal)), refusal);
        let older = switch_against("older", None);
        assert!(
            older.starts_with("account switch requires an updated server"),
            "{older}"
        );
        assert!(
            older.ends_with("the server closed the connection"),
            "{older}"
        );
    }
}
