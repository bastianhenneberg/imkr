//! Keepers and their bees: a session whose agent only steers
//! (`imkr keeper`), and the work sessions it starts, one per task, each
//! with a fresh context and a briefing (`imkr spawn`).
//!
//! imkr brings the craft only: what a keeper does with it is the `keeper`
//! skill, which comes from AI Brain.

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::client;
use crate::layout::PaneId;
use crate::plain::print_row;
use crate::protocol::{self, Request};
use crate::spawn_request::Claim;

/// What marks a keeper's session in every list, in the keeper's colour.
pub const MARK: &str = "⚑";

/// The skill a keeper's agent is started with.
pub const SKILL: &str = "keeper";

/// How long an agent may take to start before `keeper` and `spawn` give up.
const READY_WITHIN: Duration = Duration::from_secs(120);

/// How long the session's shell may take to come to its prompt, the
/// agent's command line waiting for it (`shell_waits`), before `spawn`
/// says it asks something. Its rc file runs meanwhile: compinit, a
/// version manager, a plugin manager; seconds, not this long.
const SHELL_WITHIN: Duration = Duration::from_secs(15);

/// A bee as its keeper remembers it, in `bees.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bee {
    /// Its session's name.
    pub name: String,
    /// Where `imkr msg` reaches it: `machine:session/pane`.
    pub address: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub worktree: bool,
    /// The AI Brain task it works on.
    #[serde(default)]
    pub task: Option<u64>,
    /// The briefing, as a path on the bee's machine.
    pub brief: String,
    /// When it was started, seconds since 1970.
    pub at: u64,
}

/// The folder of keeper `name`: `<state>/keeper/<name>/`.
pub fn dir(name: &str) -> Result<PathBuf> {
    Ok(crate::persist::state_dir()?.join("keeper").join(name))
}

/// Creates a keeper's folder with `briefings/`, `befehle/` and
/// `keeper-stand.md`, leaving what is there.
///
/// `befehle/` holds what passes between bee and keeper only: a command a
/// bee may not run itself and its result. They landed loose in the
/// shared folder for people (`codingshare`), 500 of them in a month —
/// no one had said where they go.
pub fn prepare(dir: &Path) -> Result<()> {
    for sub in ["briefings", BEFEHLE] {
        std::fs::create_dir_all(dir.join(sub))
            .with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let notes = dir.join("keeper-stand.md");
    if !notes.exists() {
        std::fs::write(
            &notes,
            "# Keeper\n\nPer bee: address, task, briefing, last message, open approvals.\n",
        )?;
    }
    Ok(())
}

/// Below a keeper's folder: commands bees hand over and their results.
pub const BEFEHLE: &str = "befehle";

/// `base`, or `base-2`, `base-3` … the first that is not `taken`.
pub fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    numbered(base, |name| taken(name) || crate::persist::kept_name(name))
}

/// `base`, or `base-2`, `base-3`, … while `taken`.
pub fn numbered(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    #[expect(
        clippy::maybe_infinite_iter,
        reason = "`taken` holds finitely many names, so a free one comes"
    )]
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .expect("an unbounded range ends only with a free name")
}

/// Whether session `name` runs here or comes back by itself (stopped by a
/// reboot or crash). One ended on purpose frees its name: a keeper started
/// again under it finds its folder and notes where it left them.
pub fn session_taken(name: &str) -> bool {
    protocol::sessions().iter().any(|s| s == name)
        || crate::persist::dormant_sessions(&[])
            .iter()
            .any(|d| d.name == name && !d.closed)
}

/// Where `tool` looks for skills: its own folder, a config folder set in
/// the environment, and those of the accounts imkr keeps. Empty for an
/// agent whose skills imkr does not know.
pub fn skill_dirs(tool: &str, home: &Path, state: &Path, env: &[Option<PathBuf>]) -> Vec<PathBuf> {
    let own: &[&str] = match tool {
        "claude" => &[".claude/skills"],
        "codex" => &[".codex/skills", ".agents/skills"],
        _ => return Vec::new(),
    };
    let mut dirs: Vec<PathBuf> = own.iter().map(|d| home.join(d)).collect();
    dirs.extend(env.iter().flatten().map(|d| d.join("skills")));
    if let Ok(accounts) = std::fs::read_dir(state.join("accounts").join(tool)) {
        let mut found: Vec<PathBuf> = accounts
            .flatten()
            .map(|a| a.path().join("skills"))
            .collect();
        found.sort();
        dirs.extend(found);
    }
    dirs
}

/// Whether one of `dirs` has the skill `name`.
pub fn has_skill(dirs: &[PathBuf], name: &str) -> bool {
    dirs.iter().any(|d| d.join(name).join("SKILL.md").is_file())
}

/// Whether `tool` can be a keeper on this machine: it has the skill, or
/// imkr does not know where its skills are.
pub fn has_skill_here(tool: &str) -> bool {
    check_skill(tool).is_ok()
}

/// Says how to get the keeper skill when `tool` has none here, or nothing
/// when it has (or its skills are unknown to imkr).
fn check_skill(tool: &str) -> Result<()> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let env = match tool {
        "claude" => vec![std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from)],
        "codex" => vec![std::env::var_os("CODEX_HOME").map(PathBuf::from)],
        _ => Vec::new(),
    };
    let dirs = skill_dirs(tool, &home, &crate::persist::state_dir()?, &env);
    if dirs.is_empty() || has_skill(&dirs, SKILL) {
        return Ok(());
    }
    bail!("{}", missing_skill(tool, &dirs))
}

/// The message for a missing keeper skill.
pub fn missing_skill(tool: &str, looked: &[PathBuf]) -> String {
    let looked: Vec<String> = looked.iter().map(|d| d.display().to_string()).collect();
    format!(
        "no `{SKILL}` skill for {tool} on this machine (looked in {}).\n\
         install the one imkr brings:\n  \
         imkr skill keeper --install\n\
         or, with AI Brain, its fuller one:\n  \
         ai-brain-harness select --add skill/{SKILL}\n  \
         ai-brain-harness sync --apply\n\
         then run this again",
        looked.join(", ")
    )
}

/// What a keeper's agent gets typed in first: its skill, and where it
/// keeps its briefings and notes.
pub fn first_input(tool: &str, dir: &Path) -> String {
    let folder = format!(
        "Keeper folder: {} (briefings/ for the briefings, befehle/ for commands and results between bees and you, keeper-stand.md for your notes)",
        dir.display()
    );
    match tool {
        "claude" => format!("/{SKILL} {folder}"),
        "codex" => format!("${SKILL} {folder}"),
        _ => format!("Use the skill {SKILL}. {folder}"),
    }
}

/// The message that hands a bee its briefing.
pub fn brief_message(brief: &str, task: Option<u64>) -> String {
    match task {
        Some(task) => format!("Read your briefing and work through it (task #{task}): {brief}"),
        None => format!("Read your briefing and work through it: {brief}"),
    }
}

fn lock(dir: &Path) -> Result<std::fs::File> {
    let path = dir.join("bees.lock");
    crate::platform::lock_file(&path, true)
        .with_context(|| format!("cannot lock {}", path.display()))?
        .context("a waiting lock is always taken")
}

/// The bees of the keeper in `dir`, oldest first.
pub fn bees(dir: &Path) -> Vec<Bee> {
    std::fs::read_to_string(dir.join("bees.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Adds `bee` to the keeper in `dir`, in place of one of the same name.
pub fn record(dir: &Path, bee: Bee) -> Result<()> {
    let _lock = lock(dir)?;
    let mut all = bees(dir);
    all.retain(|b| b.name != bee.name);
    all.push(bee);
    let path = dir.join("bees.json");
    let new = dir.join("bees.json.new");
    std::fs::write(&new, serde_json::to_string_pretty(&all)?)?;
    std::fs::rename(&new, &path)?;
    Ok(())
}

/// The bee of the keeper in `dir` that `address` (as `imkr msg` takes
/// it, or as a bee signs its messages) is: the session tells.
pub fn bee_at<'a>(bees: &'a [Bee], address: &str) -> Option<&'a Bee> {
    let (_, session, _) = crate::cli::parse_address(address).ok()?;
    let session = session?;
    bees.iter().rev().find(|b| b.name == session)
}

/// Where a briefing given on stdin is kept on the bee's machine, readable
/// by its owner only: it may tell internals.
fn keep_brief(state: &Path, name: &str, text: &str) -> Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = state.join("bees");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{name}.md"));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    file.write_all(text.as_bytes())?;
    Ok(path)
}

/// How a started agent came up.
#[derive(Debug, PartialEq)]
pub(crate) enum Ready {
    Idle,
    /// It asks something first, e.g. whether to trust a new folder: that
    /// is the user's to answer.
    Asking,
}

/// How a bee's start ended, as `finish_spawn` tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Start {
    /// It took its briefing.
    Began,
    /// It asks something first, or never showed it was ready: nothing
    /// was typed in (`waits_for_answer`).
    Asking,
    /// Its briefing was typed in, and it has not taken it within
    /// `BEGIN_WITHIN` (`not_begun`).
    Unsent,
    /// Its briefing was held back that long, and nothing typed in (`held_back`).
    Held,
}

impl Start {
    /// As passed on from another machine (`spawn --json`): `asking`,
    /// `unsent` and `held`. An imkr there that is older says neither when the bee
    /// did not ask, and it is taken at its word.
    fn from_json(value: &serde_json::Value) -> Self {
        if value["asking"].as_bool() == Some(true) {
            Self::Asking
        } else if value["held"].as_bool() == Some(true) {
            Self::Held
        } else if value["unsent"].as_bool() == Some(true) {
            Self::Unsent
        } else {
            Self::Began
        }
    }
}

/// The agent a keeper or bee starts and the placeholder that starts it
/// (`Config::expand_agents`): the default agent, or with `account`
/// (`NAME` or `TOOL:NAME`) that account's agent in it, which must be
/// logged in.
///
/// Without one it takes the freest account of the default agent
/// (`start_in`) and says which in the third value; before, every
/// bee started in the default account, also when that one was nearly
/// used up and another nearly whole.
pub fn agent_for(
    account: Option<&str>,
    config: &crate::config::Config,
) -> Result<(String, String, Option<String>)> {
    let default = config.default_agent.as_str();
    let Some(given) = account else {
        return Ok(start_in(default, config));
    };
    let store = crate::account::Store::here()?;
    // A bare agent (`--account codex`, also what a bee inherits):
    // that agent in its freest account, unless an account is named so.
    // Never another agent: its `standard` account is always there, and
    // one that is not logged in starts at its own login. Any agent imkr
    // knows or the config starts (`[agent_commands] ollama = …`).
    if starts_agent(given, config)
        && crate::account::TOOLS
            .iter()
            .all(|t| store.named(t, given).is_none())
    {
        return Ok(start_in(given, config));
    }
    let (tool, name) = match given.split_once(':') {
        Some((tool, name)) => (Some(tool), name),
        None => (None, given),
    };
    let found = match tool {
        Some(tool) => store.named(tool, name),
        // The default agent's first, as it would start without one.
        None => store.named(default, name).or_else(|| {
            let all: Vec<_> = crate::account::TOOLS
                .iter()
                .filter_map(|t| store.named(t, name))
                .collect();
            (all.len() == 1).then(|| all[0].clone())
        }),
    };
    let account = found.with_context(|| format!("no account {given}, see `imkr account`"))?;
    if !store.logged_in(&account) {
        bail!(
            "account {given} is not logged in: `imkr account login {}:{}`",
            account.tool,
            account.name
        );
    }
    Ok((
        account.tool.clone(),
        format!("<{}@{}>", account.tool, account.name),
        None,
    ))
}

/// What starts `tool` in its default account (`Config::expand_agents`):
/// `<codex>`, `<pi>`, `<ollama>`, never `<agent>`, which is the *default*
/// agent and would start claude for a codex, pi or opencode bee.
fn placeholder(tool: &str) -> String {
    format!("<{tool}>")
}

/// Whether `name` is an agent a placeholder starts: one imkr knows, one of
/// the config's `extra_agents`, or one of its `agent_commands`.
fn starts_agent(name: &str, config: &crate::config::Config) -> bool {
    crate::agent::is_agent(name) || config.agent_commands.contains_key(name)
}

/// The agent that runs for `name`: the program its command starts when
/// imkr knows that one (`ollama = "codex --oss …"` runs codex, whose skill,
/// hooks and screens count), else `name`.
fn runs_as(name: &str, config: &crate::config::Config) -> String {
    let command = config.agent_command(name);
    command
        .split_whitespace()
        .next()
        .map(|first| first.rsplit('/').next().unwrap_or(first))
        .filter(|program| crate::agent::is_agent(program))
        .unwrap_or(name)
        .to_owned()
}

/// The agent among `chain` (the names of the processes from the caller up,
/// nearest first) that runs this command: a keeper's `imkr spawn` runs in
/// a shell of its agent.
fn agent_in(chain: &[String]) -> Option<String> {
    chain
        .iter()
        .find(|name| crate::agent::is_agent(name))
        .cloned()
}

/// The agent this command was called from, by the process names above
/// it, or none when a person typed it in a shell.
fn calling_agent() -> Option<String> {
    let mut chain = Vec::new();
    let mut pid = std::os::unix::process::parent_id();
    while pid > 1 && chain.len() < 64 {
        let Some((parent, name)) = crate::platform::parent_and_name(pid) else {
            break;
        };
        chain.push(name);
        pid = parent;
    }
    agent_in(&chain)
}

/// Up to how full, in percent of any window, the account of whoever starts
/// a bee is inherited along with its agent: the
/// starter's account, unless it is over 90 % full, then the emptiest.
/// Beyond it the bee goes to the freest account (`start_in`).
const INHERIT_UNTIL: f64 = 90.0;

/// `tool:name` of the account the calling agent runs in, for a bee to
/// start in the same one, or `None` to leave the choice to `start_in`:
/// the caller's account is not to be told, not logged in, or measured at
/// `INHERIT_UNTIL` or above in one of its windows.
fn callers_account(tool: &str) -> Option<String> {
    if !crate::account::TOOLS.contains(&tool) {
        return None;
    }
    let store = crate::account::Store::here().ok()?;
    let variable = crate::account::variables(tool).first()?;
    let dir = std::env::var_os(variable).map(std::path::PathBuf::from);
    let account = account_in(&store, tool, dir.as_deref())?;
    if !store.logged_in(&account) {
        return None;
    }
    let numbers = crate::usage::cached(START_MEASURED)
        .or_else(|| crate::usage::limits().ok())
        .unwrap_or_default();
    let usage = crate::usage::numbers_for(&numbers, tool, &account.name);
    inherits(usage).then(|| format!("{tool}:{}", account.name))
}

/// The account of `tool` whose directory is `dir`, `standard` without one.
fn account_in(
    store: &crate::account::Store,
    tool: &str,
    dir: Option<&std::path::Path>,
) -> Option<crate::account::Account> {
    let all = store.of_tool(tool);
    match dir {
        None => all.into_iter().find(super::account::Account::is_standard),
        Some(dir) => all
            .into_iter()
            .find(|a| store.dir_of(a).is_some_and(|own| own == dir)),
    }
}

/// Whether an account measured at `usage` is still inherited: without
/// numbers yes, there is nothing that says it is full.
fn inherits(usage: Option<&crate::usage::AccountUsage>) -> bool {
    usage.is_none_or(|usage| !crate::usage::reaches(usage, INHERIT_UNTIL))
}

/// The account an agent placeholder (see `agent_for`) starts in:
/// `<tool@name>` that one, `<tool>` the default of `tool`.
fn placeholder_account(
    store: &crate::account::Store,
    agent: &str,
) -> Option<crate::account::Account> {
    let inner = agent.strip_prefix('<')?.strip_suffix('>')?;
    match inner.split_once('@') {
        Some((tool, name)) => store.find(tool, name),
        None => store.find(inner, &store.default_of(inner)),
    }
}

/// Carries the trust in the folders a bee starts in from the account of
/// whoever starts it into the bee's own: each Claude account keeps
/// its own trust list, and a bee started in another account than its
/// keeper's stopped at the question whether to trust a folder its keeper
/// trusts. Only what the starter's account trusts already, nothing is
/// answered on anyone's behalf: a bee never answers
/// a trust question. `from_dir` is the starter's `CLAUDE_CONFIG_DIR`.
fn carry_starters_trust(
    store: &crate::account::Store,
    from_dir: Option<&Path>,
    agent: &str,
    dirs: &[PathBuf],
) -> usize {
    let Some(into) = placeholder_account(store, agent).filter(|a| a.tool == "claude") else {
        return 0;
    };
    let Some(from) = account_in(store, "claude", from_dir) else {
        return 0;
    };
    if from.name == into.name {
        return 0;
    }
    dirs.iter()
        .filter(|dir| store.carry_trust(&from, &into, dir).unwrap_or(false))
        .count()
}

/// The folders whose trust a bee starting in `cwd` needs: `cwd`, and for
/// a worktree the main checkout, from which Claude Code lets a worktree
/// inherit its trust.
fn trust_dirs(cwd: &Path, worktree: bool) -> Vec<PathBuf> {
    let mut dirs = vec![cwd.to_path_buf()];
    if worktree
        && let Ok(main) = crate::worktree::main_root(cwd)
        && main != cwd
    {
        dirs.push(main);
    }
    dirs
}

/// How old the measured usage may be to choose the account of a new agent
/// by. Older numbers are measured again first (`usage::limits`, some
/// seconds), and the threshold (`Config::account_switch_at`) corrects a
/// choice that turns out wrong once the agent rests.
const START_MEASURED: u64 = 600;

/// The agent of `tool` (the default agent) in its freest account, with a
/// line that says which and why. Just `<agent>` where there is
/// nothing to choose: another agent than claude and codex, a single
/// account, none logged in, or the accounts not readable.
fn start_in(tool: &str, config: &crate::config::Config) -> (String, String, Option<String>) {
    let plain = (runs_as(tool, config), placeholder(tool), None);
    if !crate::account::TOOLS.contains(&tool) {
        return plain;
    }
    let Ok(store) = crate::account::Store::here() else {
        return plain;
    };
    let logged_in = store
        .of_tool(tool)
        .iter()
        .filter(|a| store.logged_in(a))
        .count();
    if logged_in < 2 {
        return plain;
    }
    let numbers = crate::usage::cached(START_MEASURED)
        .or_else(|| crate::usage::limits().ok())
        .unwrap_or_default();
    let at = config.account_switch_at;
    let threshold = (at > 0).then_some(f64::from(at));
    let Some(((account, _), below)) = store.freest_to_start(tool, &numbers, threshold) else {
        let note = format!("every {tool} account is used up: starting in the default one");
        return (tool.to_owned(), placeholder(tool), Some(note));
    };
    let default = store.default_of(tool);
    let label = |name: &str| {
        let shown = store
            .find(tool, name)
            .map_or_else(|| name.to_owned(), |a| crate::account::shown(&store, &a));
        // The window that matters: the one at the threshold, else the week.
        let window = crate::usage::numbers_for(&numbers, tool, name).and_then(|usage| {
            match threshold.filter(|at| crate::usage::reaches(usage, *at)) {
                Some(_) => crate::usage::fullest(usage),
                None => crate::usage::deciding(usage),
            }
        });
        match window {
            Some(window) => format!("{shown} ({})", crate::usage::window_label(window)),
            None => shown,
        }
    };
    let why = if numbers.is_empty() {
        "no usage measured, so by the list order".to_owned()
    } else if !below {
        format!(
            "every account is at {} or more (account_switch_at), this is the freest of them",
            crate::config::switch_at_word(at)
        )
    } else if account.name == default {
        "the default account, and none is freer".to_owned()
    } else {
        format!("freer than the default {}", label(&default))
    };
    let note = format!("{tool} starts in {}: {why}", label(&account.name));
    (
        tool.to_owned(),
        format!("<{}@{}>", account.tool, account.name),
        Some(note),
    )
}

/// Starts session `name` here with `agent` (a placeholder, see
/// `agent_for`) in `dir`, in a new git worktree `name` of the repository
/// there with `worktree`, and waits until the agent is ready. Returns its
/// pane.
pub(crate) fn start(
    name: &str,
    dir: &Path,
    worktree: bool,
    by: Option<String>,
    agent: &str,
) -> Result<(PathBuf, PaneId, PathBuf, Ready)> {
    existing_dir(dir)?;
    let socket = protocol::session_socket(name)?;
    if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
        bail!("session {name} runs already");
    }
    if worktree {
        // Before the session starts: a slow fetch holds up nothing.
        crate::worktree::fetch_for(dir, name);
    }
    client::start_server_in(&socket, Some(name), Some(dir))?;
    let agent = vec![agent.to_owned()];
    let reply = if worktree {
        client::request_at(
            &socket,
            Request::Worktree {
                name: name.to_owned(),
                command: agent,
                cwd: Some(dir.to_owned()),
                fresh: true,
                by: by.clone(),
                base: None,
            },
        )
        .inspect(crate::worktree::warn_of)
    } else {
        client::request_at(
            &socket,
            Request::New {
                command: agent,
                float: false,
                workspace: Some(0),
                cwd: Some(dir.to_owned()),
                fresh: true,
                by: by.clone(),
                ratio: None,
                above: false,
                below: false,
            },
        )
    }
    .with_context(|| format!("session {name} started, but no agent in it"))?;
    let pane = PaneId::try_from(reply["pane"].as_u64().context("no pane for the agent")?)?;
    let dir = reply["dir"]
        .as_str()
        .map_or_else(|| dir.to_owned(), PathBuf::from);
    let ready = wait_ready(&socket, pane, name)?;
    Ok((socket, pane, dir, ready))
}

/// A folder to start in that is not there is an error, said before
/// anything starts: else the agent comes up somewhere else and works there
/// (`--dir '~/…'` with `--host`).
fn existing_dir(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        bail!(
            "there is no folder {} on {}, nothing was started",
            dir.display(),
            protocol::machine_name()
        );
    }
    Ok(())
}

/// Waits until the agent in `pane` is ready for its briefing (`ready_now`)
/// twice in a row (a program that is still drawing its first screen can
/// look quiet for a moment), or asks something.
///
/// Quiet alone was taken for ready, and was not: an agent that is slow to
/// come up — an update check, a version manager asking something — writes
/// nothing for seconds. Measured with Claude Code 2.1.341 behind a start
/// that is silent for 4 s: the briefing was typed in before Claude Code ran,
/// stood unsent in its input line once it did, and 2 of 2 bees never began.
/// Typed into a version manager's question instead, it answered that.
///
/// What never shows it is ready within `READY_WITHIN` counts as asking
/// something: nothing is typed in blind, and the caller is told what to
/// look at and what to send afterwards (`waits_for_answer`). So does a
/// shell that has not come to its prompt within `SHELL_WITHIN` (bug
/// #1857: oh-my-zsh asking whether to update): the agent's command line
/// still waits for it and goes in once it is answered.
fn wait_ready(socket: &Path, pane: PaneId, name: &str) -> Result<Ready> {
    let start = Instant::now();
    let mut ready = 0;
    loop {
        let panes = client::request_at(socket, Request::List)?;
        let entry = panes
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["pane"].as_u64() == Some(pane as u64))
            .with_context(|| format!("the agent in {name} ended right away"))?;
        let state = entry["state"].as_str().unwrap_or("no agent yet");
        match state {
            "blocked" => return Ok(Ready::Asking),
            "failed" => bail!(
                "the agent in {name} failed while starting, see `imkr -s {name} read --pane {pane}`"
            ),
            _ => {}
        }
        if entry["shell_waits"].as_bool() == Some(true) && start.elapsed() > SHELL_WITHIN {
            return Ok(Ready::Asking);
        }
        let now = ready_now(
            matches!(state, "idle" | "done"),
            entry["input_empty"].as_bool(),
            entry["reported"].as_str() == Some("idle"),
        );
        ready = if now { ready + 1 } else { 0 };
        if ready >= 2 {
            return Ok(Ready::Idle);
        }
        if start.elapsed() > READY_WITHIN {
            return Ok(Ready::Asking);
        }
        std::thread::sleep(Duration::from_millis(700));
    }
}

/// Whether an agent is ready for its briefing right now: quiet (`quiet`),
/// and showing it, by its input line drawn empty (`input_empty`, `None`
/// while imkr sees none) or by saying it is idle through its hook or
/// extension (`said_idle`). Never with something already standing in its
/// input line. An agent that does neither is never typed into blind.
///
/// Either is a sign the agent itself gives once it runs. Measured with
/// Claude Code 2.1.341, 4 starts: `SessionStart` said idle 0.75–0.82 s
/// after the start, the empty input line was drawn 0.63–0.99 s after it.
/// Codex says nothing before its first prompt, so for it it is the
/// composer; pi says idle when it starts.
pub fn ready_now(quiet: bool, input_empty: Option<bool>, said_idle: bool) -> bool {
    quiet && input_empty != Some(false) && (input_empty == Some(true) || said_idle)
}

/// The address of `pane` in session `session` on this machine.
fn address(session: &str, pane: PaneId) -> String {
    format!("{}:{session}/{pane}", protocol::machine_name())
}

/// An agent asking something before it starts (e.g. whether to trust a
/// new folder), or one that never showed it is ready for its briefing, is
/// the user's to look at: said with where it is and what to send
/// afterwards.
fn waits_for_answer(address: &str, then: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "{address} has not shown it is ready for its briefing: it asks something first \
         (e.g. whether to trust the folder, a version manager's question, or its shell \
         asking before its prompt — the agent starts once that is answered) or is \
         still starting. Nothing was typed or answered for you.\n\
         see it:  imkr read {address}\n\
         then:    {then}"
    )
}

/// How long a bee has to take its briefing once it went in, before
/// `imkr spawn` says it has not begun. Longer than the server keeps
/// sending Enter after it (`app::mail::enter_wait`, the last one 30 s
/// after the first), so that the last one has had its chance.
const BEGIN_WITHIN: Duration = Duration::from_secs(40);

/// Waits until the bee in `pane` has taken its briefing, message `seq`
/// (`began`), at most `BEGIN_WITHIN`, and says how that ended.
///
/// The briefing typed in was taken as begun, and was not. Bug #1814:
/// two bees, started right after an `imkr upgrade` with the machine under
/// load, took its text into their input line and lost the Enter after
/// it; spawn said they had started, `imkr agents` showed them idle, and
/// nothing told the keeper until it looked.
fn wait_began(socket: &Path, pane: PaneId, seq: u64) -> Result<Start> {
    let start = Instant::now();
    let mut emptied = 0;
    loop {
        let mail = client::request_at(
            socket,
            Request::Mail {
                who: Some(pane.to_string()),
            },
        )?;
        let panes = client::request_at(socket, Request::List)?;
        let entry = panes
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["pane"].as_u64() == Some(pane as u64))
            .context("the bee's agent ended before it took its briefing")?;
        let notes = mail["notes"].as_array().map_or(&[][..], Vec::as_slice);
        let typed = notes.iter().any(|n| about(n, seq, "typed"));
        let reported = entry["reported"].as_str();
        let prompts = entry["prompts"].as_u64().unwrap_or_default();
        // Seen empty again since it was typed: counted over a second, so
        // that a screen not yet showing what was just typed is no proof.
        emptied = if typed && entry["input_empty"].as_bool() == Some(true) {
            emptied + 1
        } else {
            0
        };
        if began(notes, seq, reported, prompts, emptied >= 4) {
            return Ok(Start::Began);
        }
        if start.elapsed() > BEGIN_WITHIN {
            return Ok(if typed { Start::Unsent } else { Start::Held });
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Whether mail note `note` says `what` about message `seq`.
fn about(note: &serde_json::Value, seq: u64, what: &str) -> bool {
    note["about"].as_u64() == Some(seq) && note["what"].as_str() == Some(what)
}

/// Whether a bee has taken its briefing, message `seq`, by what its
/// session's mail log says of it (`notes`), what its agent said of itself
/// (`reported`, and `prompts`, how many prompts its hook said it took) and
/// whether its input line was seen empty again after the briefing was
/// typed (`emptied`).
///
/// The agent's own word decides: its prompt carried the briefing
/// (`confirmed`), its hook fetched it (`taken`), it took a prompt, or it
/// says it works or asks something — a fresh bee has had no other prompt.
/// Only an agent that says nothing of itself at all (no hooks) is taken by
/// its input line: emptied, the briefing went off. An agent that does
/// report and sits idle with an empty line has not shown it took anything.
fn began(
    notes: &[serde_json::Value],
    seq: u64,
    reported: Option<&str>,
    prompts: u64,
    emptied: bool,
) -> bool {
    notes
        .iter()
        .any(|n| about(n, seq, "confirmed") || about(n, seq, "taken"))
        || prompts > 0
        || matches!(reported, Some("working" | "blocked"))
        || (reported.is_none() && emptied)
}

/// A bee whose briefing was typed in and not taken within
/// `BEGIN_WITHIN`: said with where to look and the Enter to send.
fn not_begun(address: &str, send: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "{address} has not begun: its briefing was typed into its input line and has not \
         gone off within {} s, Enter sent again included. The session runs; nothing else \
         was typed.\n\
         see it:  imkr read {address}\n\
         then:    {send}",
        BEGIN_WITHIN.as_secs()
    )
}

/// A bee whose briefing imkr held back (`App::mail_waits_for`): there is no
/// Enter to send, it would go into whatever stands there.
fn held_back(address: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "{address} has not begun: its briefing waits, nothing was typed in. It goes in by \
         itself once its agent can take it.\n\
         why:     imkr mail {address}\n\
         see it:  imkr read {address}"
    )
}

/// `imkr keeper [NAME] [--host H] [--dir DIR]`: a session whose agent
/// starts with the keeper skill and its folder.
pub fn keeper(args: &[String], host: Option<String>) -> Result<()> {
    use crate::cli::{take_flag, take_value};
    const USAGE: &str = "usage: imkr keeper [NAME] [--host H] [--dir DIR] [--account A] \
                         | --mark [SESSION] | --unmark [SESSION]";
    if crate::cli::wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let mark = take_flag(&mut rest, "--mark");
    let unmark = take_flag(&mut rest, "--unmark");
    if mark || unmark {
        if mark && unmark {
            bail!(USAGE);
        }
        let session = match rest.as_slice() {
            [] => None,
            [name] => Some(name.clone()),
            _ => bail!(USAGE),
        };
        return set_mark(session, mark, host.as_deref());
    }
    let dir = take_value(&mut rest, "--dir")?;
    let account = take_value(&mut rest, "--account")?;
    // Passed on from another machine: answer in JSON, attach to nothing.
    let json = take_flag(&mut rest, "--json");
    let given = match rest.as_slice() {
        [] => None,
        [name] if !name.starts_with('-') => Some(name.clone()),
        _ => bail!(USAGE),
    };
    if let Some(name) = &given
        && !protocol::valid_session_name(name)
    {
        bail!("{name:?} is no session name: letters, digits, - and _");
    }
    if let Some(host) = host {
        let mut there = vec!["keeper".to_owned(), "--json".to_owned()];
        there.extend(given);
        if let Some(dir) = dir {
            there.extend(["--dir".to_owned(), dir]);
        }
        if let Some(account) = account {
            there.extend(["--account".to_owned(), account]);
        }
        let words: Vec<&str> = there.iter().map(String::as_str).collect();
        let out = client::remote_output_within(&host, &words, "", client::STARTS_WITHIN)?;
        let value: serde_json::Value = serde_json::from_str(out.trim())
            .with_context(|| format!("{host} answered {:?}", out.trim()))?;
        let name = value["name"].as_str().unwrap_or_default().to_owned();
        let pane = value["pane"].as_u64().unwrap_or_default();
        client::remember_host(&host);
        if let Some(chosen) = value["account"].as_str() {
            print_row!("{host}: {chosen}");
        }
        print_row!(
            "keeper {host}:{name}/{pane} in {}",
            value["dir"].as_str().unwrap_or_default()
        );
        return show(Some(&host), &name);
    }
    let (config, _) = crate::config::Config::load();
    let (tool, agent, chosen) = agent_for(account.as_deref(), &config)?;
    check_skill(&tool)?;
    let name = match given {
        Some(name) if session_taken(&name) => bail!("there is a session {name} already"),
        Some(name) => name,
        None => free_name("keeper", session_taken),
    };
    let folder = self::dir(&name)?;
    // A keeper whose folder is gone here — a new machine, one after a
    // crash — gets it back from AI Brain first.
    if !folder.exists() {
        match crate::brain::restore_keeper(&name, &folder) {
            Ok(true) if folder.exists() && !json => {
                println!("brought keeper {name}'s folder back from AI Brain");
            }
            Err(e) if !json => {
                eprintln!("imkr: could not bring the folder back from AI Brain: {e:#}");
            }
            _ => {}
        }
    }
    prepare(&folder)?;
    let cwd = match dir {
        Some(dir) => crate::template::home_dir(std::path::Path::new(&dir)),
        None => std::env::current_dir()?,
    };
    if let Some(chosen) = &chosen
        && !json
    {
        println!("{chosen}");
    }
    let (socket, pane, _, ready) = start(&name, &cwd, false, None, &agent)?;
    client::request_at(
        &socket,
        Request::Keeper {
            mark: true,
            spawned: false,
        },
    )?;
    mail_pane(&socket, pane);
    let at = address(&name, pane);
    if ready == Ready::Asking {
        let then = format!(
            "imkr send --pane {pane} -s {name} {}",
            crate::client::sh_quote(&first_input(&tool, &folder))
        );
        return Err(waits_for_answer(&at, &then));
    }
    client::request_at(
        &socket,
        Request::Send {
            pane,
            text: first_input(&tool, &folder),
            enter: true,
            // A fresh agent, just seen idle: nobody can have written in it.
            guard: false,
            clear: false,
            no_rights: true,
            no_dialog: false,
            from: Some(format!("imkr keeper ({})", crate::cli::own_address())),
        },
    )?;
    if json {
        println!(
            "{}",
            serde_json::json!({ "name": name, "pane": pane, "address": at, "dir": folder, "account": chosen })
        );
        return Ok(());
    }
    println!("keeper {at} in {}", folder.display());
    show(None, &name)
}

/// How much of the window the keeper's agent keeps when the message pane
/// is split off it: the messages only have to be readable.
const MAIL_SHARE: f32 = 0.74;

/// Puts a narrow message pane beside the keeper's agent: what
/// comes in for it, what waits and what reached it, live. The keeper
/// writes in its agent undisturbed and reads the mail here. Its questions
/// to the user take no pane: they are `?N` at the session in the sidebar
/// and open in a dialog (`imkr question dialog`). Only said when it fails:
/// a keeper without it still works.
fn mail_pane(socket: &Path, agent: PaneId) {
    let imkr = crate::protocol::own_exe()
        .map_or_else(|_| "imkr".to_owned(), |exe| exe.display().to_string());
    let reply = client::request_at(
        socket,
        Request::New {
            command: vec![
                imkr,
                "mail".to_owned(),
                "--follow".to_owned(),
                agent.to_string(),
            ],
            float: false,
            workspace: None,
            cwd: None,
            fresh: false,
            by: None,
            ratio: Some(MAIL_SHARE),
            above: false,
            below: false,
        },
    );
    let reply = match reply {
        Ok(reply) => reply,
        Err(e) => {
            eprintln!("no message pane: {e:#}");
            return;
        }
    };
    if let Some(pane) = reply["pane"]
        .as_u64()
        .and_then(|p| PaneId::try_from(p).ok())
    {
        let _ = client::request_at(
            socket,
            Request::Rename {
                target: protocol::RenameTarget::Pane(pane),
                name: Some("mail".to_owned()),
            },
        );
    }
    // Back to the agent: the keeper types there, not in the message pane.
    let _ = client::request_at(socket, Request::Reveal { pane: agent });
}

/// `imkr keeper --mark|--unmark [SESSION]`: marks a session as a keeper's
/// afterwards, or takes the mark off; without a name the one this runs in.
fn set_mark(session: Option<String>, mark: bool, host: Option<&str>) -> Result<()> {
    let flag = if mark { "--mark" } else { "--unmark" };
    if let Some(host) = host {
        let mut there = vec!["keeper", flag];
        there.extend(session.as_deref());
        let out = client::remote_output(host, &there, "")?;
        print!("{}", crate::plain::output(&out));
        return Ok(());
    }
    let (socket, name) = match session {
        Some(name) => (protocol::session_socket(&name)?, name),
        None => (protocol::socket_path()?, protocol::session_name()),
    };
    if let Ok(id) = std::env::var(crate::pairing::GATED_ENV) {
        let panes = client::request_at(&socket, Request::List)
            .with_context(|| format!("no session {name} running here"))?;
        let by = panes[0]["by"].as_str().unwrap_or_default();
        if !crate::cli::is_pane_at(&id, by) {
            bail!("{name} was not started for a pane of yours: mark it on this machine itself");
        }
    }
    client::request_at(
        &socket,
        Request::Keeper {
            mark,
            spawned: false,
        },
    )
    .with_context(|| format!("no session {name} running here"))?;
    if mark {
        println!("{name} is marked as a keeper");
    } else {
        println!("{name} is no keeper any more");
    }
    Ok(())
}

/// Goes to the new session when a person typed the command: the client of
/// the pane it ran in switches, a plain terminal attaches.
fn show(host: Option<&str>, name: &str) -> Result<()> {
    if !std::io::stdout().is_terminal() {
        return Ok(());
    }
    let target = match host {
        Some(host) => format!("{host}:{name}"),
        None => name.to_owned(),
    };
    if std::env::var_os("IMKR_PANE").is_some() {
        client::request(Request::Go { target })?;
        return Ok(());
    }
    let remote = host.map(|host| client::Remote {
        host: host.to_owned(),
        session: Some(name.to_owned()),
    });
    if remote.is_none() {
        // SAFETY: no other thread runs; the client reads them next.
        unsafe {
            std::env::set_var("IMKR_SESSION", name);
            std::env::remove_var("IMKR_SOCKET");
        }
    }
    client::run(client::Wanted {
        remote,
        ..client::Wanted::default()
    })
}

/// A review bee's own options: `--role reviewer --commits A..B
/// [--level kurz|voll] [--print]`.
#[derive(Debug)]
struct Review {
    commits: String,
    level: crate::reviewer::Level,
    print: bool,
}

/// `imkr spawn NAME --brief FILE [--role ROLE[+ROLE…]] [--host H]
/// [--dir REPO] [--worktree] [--task N] [--keeper K] [--json]`: a bee, its
/// own session with the default agent, that gets its briefing as the first
/// message, the roles' text in front of it. With `--role reviewer` imkr
/// writes the briefing (`--brief` adds to it).
pub fn spawn(args: &[String], host: Option<String>) -> Result<()> {
    use crate::cli::{take_flag, take_value};
    const USAGE: &str = "usage: imkr spawn NAME --brief FILE|- [--role ROLE[+ROLE…]] [--host H] \
                         [--dir REPO] [--worktree] [--task N] [--keeper K] [--account A] \
                         [--request-id ID] [--json]\n       \
                         imkr spawn NAME --role reviewer[+ROLE…] --commits A..B \
                         [--level kurz|voll] [--dir REPO] [--brief FILE|-] [--print] \
                         [same options]";
    if crate::cli::wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let dir = take_value(&mut rest, "--dir")?;
    let roles = match take_value(&mut rest, "--role")? {
        Some(spec) => {
            let places = crate::roles::Places::here(&roles_dir(dir.as_deref(), host.is_some())?);
            Some(crate::roles::choose(&places, &spec)?)
        }
        None => None,
    };
    let review = take_review(
        &mut rest,
        roles.as_ref().is_some_and(crate::roles::Chosen::review),
    )?;
    let mut brief = match take_value(&mut rest, "--brief")? {
        Some(brief) => Some(brief),
        None if review.is_some() => None,
        None if roles.as_ref().is_some_and(crate::roles::Chosen::review) => bail!(
            "a reviewer needs --commits A..B (or one commit), for imkr to write its briefing, \
             or --brief FILE"
        ),
        None => bail!(USAGE),
    };
    let worktree = take_flag(&mut rest, "--worktree");
    let task = take_value(&mut rest, "--task")?
        .map(|n| n.trim_start_matches('#').parse::<u64>())
        .transpose()
        .context("--task wants a number")?;
    let keeper = take_value(&mut rest, "--keeper")?;
    let account = take_value(&mut rest, "--account")?;
    let json = take_flag(&mut rest, "--json");
    let request = take_value(&mut rest, "--request-id")?;
    // Passed on from the keeper's machine: it keeps the record.
    let given = crate::cli::take_from(&mut rest)?;
    if given.is_none() && std::env::var_os(crate::pairing::GATED_ENV).is_some() {
        bail!(
            "a paired machine says with --from for whom it starts the bee and keeps the record \
             itself: no keeper here has started it"
        );
    }
    // Without --account a bee runs the agent its role suggests, else that
    // of whoever starts it: a codex keeper's bees are codex, a claude
    // keeper's claude. Passed on, the keeper's machine has decided this
    // already.
    let suggested = roles.as_ref().and_then(|r| r.agent.clone());
    let (account, agent_from) = agent_source(account, suggested.clone(), || {
        given.is_none().then(calling_agent).flatten()
    });
    let inherited = (agent_from == "inherited")
        .then(|| account.clone())
        .flatten();
    // And its account, while that has room.
    let account = match agent_from {
        "inherited" => account.map(|agent| callers_account(&agent).unwrap_or(agent)),
        _ => account,
    };
    // The keeper's pane, so lists show the bee under it.
    let by = match take_value(&mut rest, "--by")? {
        Some(by) => Some(crate::cli::started_for(&by).with_context(|| format!("--by {by}"))?),
        None => protocol::caller(),
    };
    let [name] = rest.as_slice() else {
        bail!(USAGE);
    };
    if !protocol::valid_session_name(name) {
        bail!("{name:?} is no session name: letters, digits, - and _");
    }
    let mut text = read_brief(brief.as_deref())?;
    if text.trim().is_empty() && review.is_none() {
        bail!("the briefing is empty");
    }
    // Passed on, the keeper's machine put them in front already.
    let roles = match &roles {
        Some(roles) if given.is_none() => roles.text(),
        _ => String::new(),
    };
    if !roles.is_empty() && review.is_none() {
        text = with_roles(&roles, &text);
        // Kept as a file of its own, the roles in front.
        brief = Some("-".to_owned());
    }
    if review.is_some() && worktree {
        bail!("a reviewer gets a review tree of its own: no --worktree with --role");
    }
    let mine = given.is_none();
    let spawn = Spawn {
        name: name.clone(),
        from: given.unwrap_or_else(crate::cli::own_address),
        text,
        roles,
        brief,
        review,
        dir,
        worktree,
        task,
        account,
        by,
        keeper,
        json,
        mine,
        agent_from,
        inherited,
        suggested,
        request,
    };
    // Only the briefing: nothing started, nothing recorded.
    if let Some(review) = spawn.review.as_ref().filter(|r| r.print) {
        return print_review(&spawn, review, host.as_deref());
    }
    let host = host.as_deref();
    if host.is_some() {
        crate::cli::refuse_to_pass_on(&spawn.from)?;
    }
    match &spawn.request {
        Some(id) => start_once(&spawn, host, id),
        None => finish_spawn(&spawn, start_bee(&spawn, host)?, false),
    }
}

/// Starts the bee, here or on `host`.
fn start_bee(spawn: &Spawn, host: Option<&str>) -> Result<Spawned> {
    match host {
        Some(host) => spawn_there(spawn, host),
        None => spawn_here(spawn),
    }
}

/// Starts the bee unless a call with the same request `id` did.
fn start_once(spawn: &Spawn, host: Option<&str>, id: &str) -> Result<()> {
    let name = &spawn.name;
    let mut state = crate::persist::state_dir()?;
    // The same id from a paired machine is another request: a keeper here
    // would take that one's bee for its own.
    if let Ok(machine) = std::env::var(crate::pairing::GATED_ENV) {
        state = state.join("paired").join(machine);
    }
    let claim = Claim::take(&state, id, name)?;
    if let Some(spawned) = claim.spawned() {
        eprintln!("request {id} started this bee before: nothing started now");
        return finish_spawn(spawn, spawned.clone(), true);
    }
    let taken = host.is_none() && session_taken(name);
    if taken && claim.broke_off() {
        bail!(
            "request {id} broke off while it started {name}: its session is there, nothing \
             started now. `imkr read {name}/0` shows how far it came"
        );
    }
    // A name taken by another is refused below; that is no start of ours.
    if !taken {
        claim.begin()?;
    }
    let spawned = start_bee(spawn, host)?;
    // The bee runs: that has to be told and recorded whatever the disk says.
    if let Err(e) = claim.finish(&spawned) {
        eprintln!("the bee runs, but a call with request {id} again will not bring it back: {e:#}");
    }
    finish_spawn(spawn, spawned, false)
}

/// After a bee started: recorded for the keeper, unless passed on, and
/// told — as JSON, or its address with the agent and account chosen.
/// `again`: an earlier call with the same request id started it.
fn finish_spawn(spawn: &Spawn, spawned: Spawned, again: bool) -> Result<()> {
    let Spawned { bee, start, chosen } = spawned;
    let Spawn {
        mine,
        json,
        task,
        agent_from,
        inherited,
        ..
    } = spawn;
    let (mine, json, task) = (*mine, *json, *task);
    if mine {
        let keeper = spawn.keeper.clone().unwrap_or_else(protocol::session_name);
        record(&self::dir(&keeper)?, bee.clone())?;
        // Run from a pane or for a named keeper: that session starts bees,
        // so it is a keeper's (a bee's stays a bee), also on a machine where
        // the bee runs elsewhere.
        if spawn.keeper.is_some() || protocol::caller().is_some() {
            mark_spawner(&keeper);
        }
        if start != Start::Asking && !again {
            crate::cli::note_sent(&bee.address, &brief_message(&bee.brief, task));
        }
    }
    if json || !mine {
        let mut value = serde_json::to_value(&bee)?;
        value["pane"] = bee
            .address
            .rsplit('/')
            .next()
            .and_then(|p| p.parse::<u64>().ok())
            .into();
        value["asking"] = (start == Start::Asking).into();
        // Also said as unsent, for an older imkr at the other end.
        value["unsent"] = matches!(start, Start::Unsent | Start::Held).into();
        value["held"] = (start == Start::Held).into();
        if mine {
            value["agent_from"] = (*agent_from).into();
        }
        if let Some(chosen) = &chosen {
            value["account"] = chosen.as_str().into();
        }
        println!("{value}");
        // Passed on: the keeper's side says it, with the name it knows.
        if !mine {
            return Ok(());
        }
    }
    if start == Start::Unsent {
        let pane = bee.address.rsplit('/').next().unwrap_or("0");
        let host = bee
            .host
            .as_deref()
            .map_or_default(|h| format!("--host {} ", crate::client::sh_quote(h)));
        let send = format!(
            "imkr {host}-s {} send --pane {pane} --append -- ''",
            bee.name
        );
        return Err(not_begun(&bee.address, &send));
    }
    if start == Start::Held {
        return Err(held_back(&bee.address));
    }
    if start == Start::Asking {
        let then = format!(
            "imkr msg {} {}",
            bee.address,
            crate::client::sh_quote(&brief_message(&bee.brief, task))
        );
        return Err(waits_for_answer(&bee.address, &then));
    }
    if !json {
        // On stderr: the address on stdout is what scripts read.
        if let Some(tool) = &inherited {
            eprintln!(
                "{tool}, as the agent that starts it (--account TOOL[:NAME] chooses another)"
            );
        }
        if let (Some(agent), "role") = (&spawn.suggested, *agent_from) {
            eprintln!("{agent}, as its role suggests (--account TOOL[:NAME] chooses another)");
        }
        if let Some(chosen) = &chosen {
            eprintln!("{}", crate::plain::row(chosen));
        }
        println!("{}", bee.address);
    }
    Ok(())
}

/// Marks session `name` on this machine as a keeper's, as it started a
/// bee: unless the mark was taken off by hand there or it is a bee itself. Not running here, it
/// stays unmarked; the bee runs either way.
fn mark_spawner(name: &str) {
    let Ok(socket) = protocol::session_socket(name) else {
        return;
    };
    let _ = client::request_at(
        &socket,
        Request::Keeper {
            mark: true,
            spawned: true,
        },
    );
}

/// What `imkr spawn` was asked for, once its options are read.
struct Spawn {
    name: String,
    /// Who the briefing comes from: this pane, or the keeper's when passed on.
    from: String,
    /// The briefing as given (empty for a reviewer without `--brief`),
    /// with the roles' text in front unless imkr writes it (a reviewer's).
    text: String,
    /// The roles' text, for the briefing of a review bee.
    roles: String,
    /// `--brief` as given: a file, `-` for stdin, or none.
    brief: Option<String>,
    review: Option<Review>,
    dir: Option<String>,
    worktree: bool,
    task: Option<u64>,
    account: Option<String>,
    by: Option<String>,
    /// `--keeper`: whose list records the bee.
    keeper: Option<String>,
    json: bool,
    /// Started from here, not passed on by another machine's keeper.
    mine: bool,
    /// Whether the agent was given, inherited from the caller, or the default.
    agent_from: &'static str,
    /// The caller's agent the bee inherited, to say so.
    inherited: Option<String>,
    /// The agent its roles suggest, to say so when it is taken.
    suggested: Option<String>,
    /// The caller's name for this call (`--request-id`), which starts one
    /// bee however often it is made.
    request: Option<String>,
}

/// A bee started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spawned {
    pub bee: Bee,
    /// Whether its agent asks something before it takes the briefing.
    pub start: Start,
    /// The account chosen for it, to say.
    pub chosen: Option<String>,
}

/// Takes `--commits`, `--level` and `--print` out of `rest`: a review
/// bee's options, refused unless the roles include `reviewer`. A reviewer
/// without `--commits` is a role like the others, its briefing given.
fn take_review(rest: &mut Vec<String>, reviewer: bool) -> Result<Option<Review>> {
    use crate::cli::{take_flag, take_value};
    let commits = take_value(rest, "--commits")?;
    let level = take_value(rest, "--level")?
        .map(|l| crate::reviewer::Level::parse(&l))
        .transpose()?;
    let print = take_flag(rest, "--print");
    match commits {
        Some(commits) if reviewer => Ok(Some(Review {
            commits,
            level: level.unwrap_or(crate::reviewer::Level::Full),
            print,
        })),
        None if reviewer && (level.is_some() || print) => {
            bail!("--level and --print are for a reviewer's --commits A..B (or one commit)")
        }
        _ if !reviewer && (commits.is_some() || level.is_some() || print) => {
            bail!("--commits, --level and --print are for --role reviewer")
        }
        _ => Ok(None),
    }
}

/// Where a spawn looks for the project's roles: the repository of `--dir`,
/// or of the folder it is called in — also for a bee on another machine
/// (`--host`), whose `--dir` is a path over there.
fn roles_dir(dir: Option<&str>, elsewhere: bool) -> Result<PathBuf> {
    match dir {
        Some(dir) if !elsewhere => Ok(crate::template::home_dir(Path::new(dir))),
        _ => Ok(std::env::current_dir()?),
    }
}

/// The agent (or account) a bee starts with and where that comes from:
/// `--account` first — said for this bee, by name; then what its roles
/// suggest — about this kind of work; then the caller's own agent — only a
/// habit of whoever starts it; else the default.
fn agent_source(
    account: Option<String>,
    suggested: Option<String>,
    caller: impl FnOnce() -> Option<String>,
) -> (Option<String>, &'static str) {
    if account.is_some() {
        return (account, "given");
    }
    if suggested.is_some() {
        return (suggested, "role");
    }
    match caller() {
        Some(agent) => (Some(agent), "inherited"),
        None => (None, "default"),
    }
}

/// The briefing with the roles' text in front of it.
fn with_roles(roles: &str, brief: &str) -> String {
    match (roles.trim().is_empty(), brief.trim().is_empty()) {
        (true, _) => brief.to_owned(),
        (false, true) => format!("{}\n", roles.trim_end()),
        (false, false) => format!("{}\n\n{brief}", roles.trim_end()),
    }
}

/// The text of `--brief`: from stdin for `-`, else from the file.
fn read_brief(brief: Option<&str>) -> Result<String> {
    Ok(match brief {
        Some("-") => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            text
        }
        Some(brief) => {
            std::fs::read_to_string(brief).with_context(|| format!("cannot read {brief}"))?
        }
        None => String::new(),
    })
}

/// `imkr spawn … --role reviewer --print`: the briefing a review bee would
/// get, made where it would run.
fn print_review(spawn: &Spawn, review: &Review, host: Option<&str>) -> Result<()> {
    let name = spawn.name.as_str();
    if let Some(host) = host {
        let mut there = vec!["spawn", name, "--brief", "-", "--from", spawn.from.as_str()];
        let task_text = spawn.task.map(|t| t.to_string());
        review_args(
            &mut there,
            review,
            spawn.dir.as_deref(),
            spawn.account.as_deref(),
            task_text.as_deref(),
        );
        let out = client::remote_output(host, &there, &with_roles(&spawn.roles, &spawn.text))
            .map_err(|e| too_old(host, "--role", e))?;
        print!("{}", crate::plain::output(&out));
        return Ok(());
    }
    let (config, _) = crate::config::Config::load();
    // Without --account no usage is measured for a mere look: the
    // skills are those of the default account then.
    let (tool, agent) = match spawn.account.as_deref() {
        Some(_) => {
            let (tool, agent, _) = agent_for(spawn.account.as_deref(), &config)?;
            (tool, agent)
        }
        None => (config.default_agent.clone(), "<agent>".to_owned()),
    };
    let made = review_brief(
        name,
        &spawn.from,
        spawn.task,
        review,
        spawn.dir.as_deref(),
        &tool,
        &agent,
        &spawn.roles,
        &spawn.text,
        false,
    )?;
    for warning in &made.warnings {
        eprintln!("{warning}");
    }
    print!("{}", made.text);
    Ok(())
}

/// A bee on another machine: `imkr spawn … --json` over there, with the
/// briefing on its stdin.
fn spawn_there(spawn: &Spawn, host: &str) -> Result<Spawned> {
    let name = spawn.name.as_str();
    let mut there = vec![
        "spawn",
        name,
        "--brief",
        "-",
        "--from",
        spawn.from.as_str(),
        "--json",
    ];
    let task_text = spawn.task.map(|t| t.to_string());
    if let Some(by) = &spawn.by {
        there.extend(["--by", by]);
    }
    if let Some(review) = &spawn.review {
        review_args(
            &mut there,
            review,
            spawn.dir.as_deref(),
            spawn.account.as_deref(),
            task_text.as_deref(),
        );
    } else {
        if let Some(dir) = &spawn.dir {
            there.extend(["--dir", dir]);
        }
        if spawn.worktree {
            there.push("--worktree");
        }
        if let Some(task) = &task_text {
            there.extend(["--task", task]);
        }
        if let Some(account) = &spawn.account {
            there.extend(["--account", account]);
        }
    }
    if let Some(id) = &spawn.request {
        there.extend(["--request-id", id]);
    }
    // A review briefing is made over there: the roles go along with the
    // keeper's additions. Any other briefing has them in front already.
    let text = with_roles(&spawn.roles, &spawn.text);
    let out = client::remote_output_within(host, &there, &text, client::STARTS_WITHIN);
    let out = out.map_err(|e| {
        // It prints its usage for an option it does not know.
        let unknown = spawn.request.is_some() && e.to_string().contains("usage: imkr spawn");
        if client::may_have_happened(&e) {
            may_have_started(name, &e)
        } else if unknown {
            too_old(host, "--request-id", e)
        } else if spawn.review.is_some() {
            too_old(host, "--role", e)
        } else {
            e
        }
    })?;
    let value: serde_json::Value = serde_json::from_str(out.trim())
        .with_context(|| format!("{host} answered {:?}", out.trim()))?;
    client::remember_host(host);
    let pane = value["pane"].as_u64().unwrap_or_default();
    let bee = Bee {
        name: name.to_owned(),
        // The name this machine reaches it by.
        address: format!("{host}:{name}/{pane}"),
        host: Some(host.to_owned()),
        dir: value["dir"].as_str().map(str::to_owned),
        worktree: spawn.worktree,
        task: spawn.task,
        brief: value["brief"].as_str().unwrap_or_default().to_owned(),
        at: crate::persist::now(),
    };
    let chosen = value["account"].as_str().map(|a| format!("{host}: {a}"));
    Ok(Spawned {
        bee,
        start: Start::from_json(&value),
        chosen,
    })
}

/// A bee on this machine: its session started with the agent, and the
/// briefing sent unless the agent asks something first.
fn spawn_here(spawn: &Spawn) -> Result<Spawned> {
    let name = spawn.name.as_str();
    if session_taken(name) {
        bail!("there is a session {name} already");
    }
    let (config, _) = crate::config::Config::load();
    let (tool, agent, chosen) = agent_for(spawn.account.as_deref(), &config)?;
    let (brief, cwd) = brief_and_dir(spawn, &tool, &agent)?;
    if let Ok(store) = crate::account::Store::here() {
        let from = crate::account::variables("claude")
            .first()
            .and_then(std::env::var_os)
            .map(PathBuf::from);
        carry_starters_trust(
            &store,
            from.as_deref(),
            &agent,
            &trust_dirs(&cwd, spawn.worktree),
        );
    }
    let (socket, pane, dir, ready) = start(name, &cwd, spawn.worktree, spawn.by.clone(), &agent)?;
    let brief = brief.display().to_string();
    let start = if ready == Ready::Asking {
        Start::Asking
    } else {
        let sent = client::request_at(
            &socket,
            Request::Message {
                to: pane.to_string(),
                text: brief_message(&brief, spawn.task),
                from: spawn.from.clone(),
            },
        )?;
        let seq = sent["seq"]
            .as_u64()
            .context("no message number for the briefing")?;
        wait_began(&socket, pane, seq)?
    };
    let bee = Bee {
        name: name.to_owned(),
        address: address(name, pane),
        host: None,
        dir: Some(dir.display().to_string()),
        worktree: spawn.worktree,
        task: spawn.task,
        brief,
        at: crate::persist::now(),
    };
    Ok(Spawned { bee, start, chosen })
}

/// Where a bee here finds its briefing, and the directory it starts in:
/// for a reviewer the briefing imkr writes and its review tree.
fn brief_and_dir(spawn: &Spawn, tool: &str, agent: &str) -> Result<(PathBuf, PathBuf)> {
    let name = spawn.name.as_str();
    if let Some(review) = &spawn.review {
        let made = review_brief(
            name,
            &spawn.from,
            spawn.task,
            review,
            spawn.dir.as_deref(),
            tool,
            agent,
            &spawn.roles,
            &spawn.text,
            true,
        )?;
        for warning in &made.warnings {
            eprintln!("{warning}");
        }
        if let Some(target) = &made.target {
            // The server, and with it the bee's shell, inherits it.
            // SAFETY: no other thread runs yet.
            unsafe { std::env::set_var("CARGO_TARGET_DIR", target) };
        }
        let path = keep_brief(&crate::persist::state_dir()?, name, &made.text)?;
        return Ok((path, made.tree));
    }
    let brief = spawn.brief.as_deref().unwrap_or("-");
    let path = if brief == "-" {
        keep_brief(&crate::persist::state_dir()?, name, &spawn.text)?
    } else {
        std::fs::canonicalize(brief)?
    };
    let cwd = match &spawn.dir {
        Some(dir) => crate::template::home_dir(std::path::Path::new(dir)),
        None => std::env::current_dir()?,
    };
    Ok((path, cwd))
}

/// The options a review bee is passed on to another machine with.
fn review_args<'a>(
    there: &mut Vec<&'a str>,
    review: &'a Review,
    dir: Option<&'a str>,
    account: Option<&'a str>,
    task: Option<&'a str>,
) {
    there.extend(["--role", "reviewer", "--commits", &review.commits]);
    there.extend(["--level", review.level.word()]);
    if review.print {
        there.push("--print");
    }
    for (option, value) in [("--dir", dir), ("--account", account), ("--task", task)] {
        if let Some(value) = value {
            there.extend([option, value]);
        }
    }
}

/// What to say when `e` leaves open whether the bee `name` runs there. It
/// is not noted as a bee here: its pane is not known.
fn may_have_started(name: &str, e: &anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "{e}, so it is not known whether {name} started there. `imkr agents --all` shows it if \
         it did; it is not among your bees here"
    )
}

/// An error from imkr on `host` that may not know `option` yet.
fn too_old(host: &str, option: &str, error: anyhow::Error) -> anyhow::Error {
    error.context(format!(
        "imkr on {host} may be too old for {option}: `imkr hosts sync` updates it"
    ))
}

/// A review bee's briefing as made.
struct Made {
    text: String,
    warnings: Vec<String>,
    /// Where it works (planned only, with nothing made).
    tree: PathBuf,
    /// Its Rust build folder.
    target: Option<PathBuf>,
}

/// Fixes the range, makes the review tree and the build folder (with
/// `make`; else only says where they would be) and writes the briefing.
#[allow(clippy::too_many_arguments)]
fn review_brief(
    name: &str,
    keeper: &str,
    task: Option<u64>,
    review: &Review,
    dir: Option<&str>,
    tool: &str,
    agent: &str,
    roles: &str,
    extra: &str,
    make: bool,
) -> Result<Made> {
    use crate::reviewer;
    let from = match dir {
        Some(dir) => crate::template::home_dir(Path::new(dir)),
        None => std::env::current_dir()?,
    };
    let main = crate::worktree::main_root(&from)?;
    let range = reviewer::resolve(&main, &review.commits)?;
    let mut build = Vec::new();
    let (config, _) = crate::config::Config::load();
    let tree = if make {
        let (tree, notes) = reviewer::make_tree(&main, name, &range.to, &config.worktree)?;
        build.extend(notes);
        tree
    } else {
        let setup = reviewer::setup_at(&main, &range.to, &config.worktree)?;
        reviewer::tree_dir(&main, name, &setup)?
    };
    // The project as of the reviewed commit, not the shared checkout.
    let files = if make {
        reviewer::Files::Tree(tree.clone())
    } else {
        reviewer::Files::Commit {
            repo: main.clone(),
            rev: range.to.clone(),
            shown: tree.clone(),
        }
    };
    let rust = files.exists("Cargo.toml");
    let target = reviewer::build_dir(&main, &tree, rust, make).map(|(dir, lines)| {
        build.splice(0..0, lines);
        dir
    });
    let places = reviewer::skill_places(tool, agent);
    let (text, warnings) = reviewer::build(&reviewer::Input {
        name,
        keeper,
        task,
        level: review.level,
        repo: &main,
        tree: &tree,
        files: &files,
        range: &range,
        places: &places,
        build,
        extra: Some(extra),
    })?;
    Ok(Made {
        text: with_roles(roles, &text),
        warnings,
        tree,
        target,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--account` is said for this bee; a role's agent is about the kind
    /// of work; the caller's agent only a habit of whoever starts it.
    #[test]
    fn a_bees_agent_is_given_then_its_roles_then_its_callers() {
        let caller = || Some("claude".to_owned());
        let given = Some("claude:work".to_owned());
        let role = Some("codex".to_owned());
        assert_eq!(
            agent_source(given.clone(), role.clone(), caller),
            (given, "given")
        );
        assert_eq!(agent_source(None, role.clone(), caller), (role, "role"));
        assert_eq!(
            agent_source(None, None, caller),
            (Some("claude".to_owned()), "inherited")
        );
        assert_eq!(agent_source(None, None, || None), (None, "default"));
    }

    #[test]
    fn the_roles_go_in_front_of_the_briefing() {
        assert_eq!(
            with_roles("# Role: builder\n", "# Task\n"),
            "# Role: builder\n\n# Task\n"
        );
        assert_eq!(with_roles("", "# Task\n"), "# Task\n");
        assert_eq!(with_roles("# Role\n\n", ""), "# Role\n");
    }

    #[test]
    fn review_options_want_the_reviewer_role() {
        let mut rest: Vec<String> = ["--commits", "a..b", "--level", "kurz"]
            .map(String::from)
            .to_vec();
        let error = take_review(&mut rest.clone(), false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("are for --role reviewer"), "{error}");
        let review = take_review(&mut rest, true).unwrap().unwrap();
        assert_eq!(
            (review.commits.as_str(), review.level.word()),
            ("a..b", "kurz")
        );
        // Without --commits a reviewer is a role like the others.
        assert!(take_review(&mut Vec::new(), true).unwrap().is_none());
        let error = take_review(&mut vec!["--print".into()], true)
            .unwrap_err()
            .to_string();
        assert!(error.contains("are for a reviewer's --commits"), "{error}");
        assert!(take_review(&mut Vec::new(), false).unwrap().is_none());
    }

    fn temp(name: &str) -> PathBuf {
        let dir = crate::testdir::root().join(format!("imkr-keeper-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Quiet was taken for ready: a Claude Code that had not drawn its
    /// input line yet got its briefing typed in, and never sent it.
    /// Quiet was taken for ready: a Claude Code that had not drawn its
    /// input line yet got its briefing typed in, and never sent it.
    #[test]
    fn an_agent_is_ready_once_it_shows_it() {
        // Quiet and nothing else: still starting, or something else is in
        // front. Never typed into blind.
        assert!(!ready_now(true, None, false));
        // Its input line drawn empty (Claude Code, Codex, a framed one).
        assert!(ready_now(true, Some(true), false));
        // Said idle by its hook (Claude Code's SessionStart) or extension
        // (pi), where imkr sees no input line.
        assert!(ready_now(true, None, true));
        assert!(ready_now(true, Some(true), true));
        // Something stands in its input line already: not for the briefing,
        // whatever its hook said.
        assert!(!ready_now(true, Some(false), true));
        assert!(!ready_now(true, Some(false), false));
        // Still writing: not yet.
        assert!(!ready_now(false, Some(true), true));
        assert!(!ready_now(false, None, true));
    }

    /// Bug #1814: a briefing typed in was taken for begun, and stood unsent
    /// in the bee's input line. Begun is what the agent says.
    #[test]
    fn a_bee_has_begun_when_its_agent_says_so() {
        let note = |what: &str, about: u64| serde_json::json!({ "what": what, "about": about });
        let typed = [note("typed", 7)];
        // Typed in, the agent idle as it started: not begun, line empty or not.
        assert!(!began(&typed, 7, Some("idle"), 0, false));
        assert!(!began(&typed, 7, Some("idle"), 0, true));
        // Its prompt carried the briefing, or its hook fetched it.
        assert!(began(
            &[note("typed", 7), note("confirmed", 7)],
            7,
            Some("idle"),
            0,
            false
        ));
        assert!(began(&[note("taken", 7)], 7, Some("idle"), 0, false));
        // About another message: proves nothing about this one.
        assert!(!began(
            &[note("typed", 7), note("confirmed", 6)],
            7,
            Some("idle"),
            0,
            false
        ));
        // It took a prompt (its turn may be over already), says it
        // works, or asks something on the way.
        assert!(began(&typed, 7, Some("idle"), 1, false));
        assert!(began(&typed, 7, Some("working"), 0, false));
        assert!(began(&typed, 7, Some("blocked"), 0, false));
        // An agent that says nothing of itself: its line emptied is all
        // there is, and only that.
        assert!(began(&typed, 7, None, 0, true));
        assert!(!began(&typed, 7, None, 0, false));
    }

    /// What another machine's `spawn --json` says of its bee; an older imkr
    /// there says nothing of `unsent`.
    #[test]
    fn a_bee_elsewhere_is_told_as_it_started() {
        let start = |v: serde_json::Value| Start::from_json(&v);
        assert_eq!(start(serde_json::json!({ "asking": true })), Start::Asking);
        assert_eq!(
            start(serde_json::json!({ "asking": false, "unsent": true })),
            Start::Unsent
        );
        assert_eq!(
            start(serde_json::json!({ "asking": false, "unsent": false })),
            Start::Began
        );
        assert_eq!(start(serde_json::json!({ "asking": false })), Start::Began);
        assert_eq!(
            start(serde_json::json!({ "asking": false, "unsent": true, "held": true })),
            Start::Held
        );
    }

    #[test]
    fn a_taken_name_gets_the_next_number() {
        assert_eq!(free_name("keeper", |_| false), "keeper");
        let taken = ["keeper", "keeper-2"];
        assert_eq!(free_name("keeper", |n| taken.contains(&n)), "keeper-3");
        // No session can have the name of a file of imkr's, a contact can.
        assert_eq!(free_name("session", |_| false), "session-2");
        assert_eq!(numbered("session", |_| false), "session");
        // A gap is used.
        let taken = ["keeper", "keeper-3"];
        assert_eq!(free_name("keeper", |n| taken.contains(&n)), "keeper-2");
    }

    #[test]
    fn bees_are_recorded_and_replaced_by_name() {
        let dir = temp("bees");
        let bee = |name: &str, task| Bee {
            name: name.into(),
            address: format!("laptop:{name}/1"),
            host: None,
            dir: None,
            worktree: false,
            task,
            brief: format!("/b/{name}.md"),
            at: 1,
        };
        record(&dir, bee("api-fix", Some(1))).unwrap();
        record(&dir, bee("docs", None)).unwrap();
        record(&dir, bee("api-fix", Some(2))).unwrap();
        let all = bees(&dir);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].name, "api-fix");
        assert_eq!(all[1].task, Some(2));
        // Found by how a bee signs its messages, too.
        assert_eq!(
            bee_at(&all, "claude@laptop:docs/1").map(|b| &b.name[..]),
            Some("docs")
        );
        assert_eq!(bee_at(&all, "server:other/1"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_skill_says_how_to_get_it() {
        let home = temp("skill");
        let state = home.join("state");
        let dirs = skill_dirs("claude", &home, &state, &[None]);
        assert!(!has_skill(&dirs, SKILL));
        let message = missing_skill("claude", &dirs);
        assert!(message.contains("imkr skill keeper --install"));
        assert!(message.contains("ai-brain-harness select --add skill/keeper"));
        assert!(message.contains("sync --apply"));
        // In an account's folder counts as much as in ~/.claude.
        let account = state.join("accounts/claude/work/skills/keeper");
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(account.join("SKILL.md"), "---\nname: keeper\n---\n").unwrap();
        let dirs = skill_dirs("claude", &home, &state, &[None]);
        assert!(has_skill(&dirs, SKILL));
        // Agents whose skills imkr does not know are not held up.
        let got = skill_dirs("pi", &home, &state, &[None]);
        assert!(got.is_empty(), "{got:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_bee_runs_the_agent_that_starts_it() {
        let chain = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        // imkr ← zsh ← codex ← zsh ← imkr server: the keeper is codex.
        assert_eq!(
            agent_in(&chain(&["zsh", "codex", "zsh", "imkr"])),
            Some("codex".to_owned())
        );
        assert_eq!(
            agent_in(&chain(&["bash", "claude", "zsh"])).as_deref(),
            Some("claude")
        );
        // Any agent imkr knows, not only those with accounts.
        assert_eq!(
            agent_in(&chain(&["zsh", "pi", "zsh"])).as_deref(),
            Some("pi")
        );
        // The nearest counts: a claude started from inside codex is claude.
        assert_eq!(
            agent_in(&chain(&["zsh", "claude", "codex"])).as_deref(),
            Some("claude")
        );
        // Typed in a shell: nothing to inherit, the default agent starts.
        assert_eq!(agent_in(&chain(&["zsh", "imkr", "systemd"])), None);
        assert_eq!(agent_in(&chain(&["claude-helper", "codexx"])), None);
    }

    #[test]
    fn a_codex_bee_is_started_as_codex_not_as_the_default_agent() {
        assert_eq!(placeholder("codex"), "<codex>");
        assert_eq!(placeholder("claude"), "<claude>");
        let config = crate::config::Config::parse("default_agent = \"claude\"\n").unwrap();
        let started = config.expand_agents(&placeholder("codex"), "/bin/imkr");
        assert!(started.starts_with("codex"), "{started}");
    }

    /// A bee in another Claude account than its starter's gets the
    /// trust its starter has in its folder — and nothing its starter has
    /// not answered itself.
    #[test]
    fn a_bee_gets_the_trust_its_starter_has_and_no_more() {
        use crate::account::{Account, Store};
        let base = crate::testdir::root().join(format!("imkr-beetrust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        std::fs::create_dir_all(&store.home).unwrap();
        for name in ["keeper", "bee"] {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap();
        }
        let json = |name: &str| store.root.join(format!("claude/{name}/.claude.json"));
        std::fs::write(
            json("keeper"),
            r#"{"projects":{"/dev":{"hasTrustDialogAccepted":true}}}"#,
        )
        .unwrap();
        std::fs::write(json("bee"), "{}").unwrap();
        let keeper_dir = store.root.join("claude/keeper");
        let bee = store.find("claude", "bee").unwrap();
        let app = PathBuf::from("/dev/app");
        let elsewhere = PathBuf::from("/elsewhere");
        assert!(!store.trusts(&bee, &app));
        assert_eq!(
            super::carry_starters_trust(
                &store,
                Some(&keeper_dir),
                "<claude@bee>",
                &[app.clone(), elsewhere.clone()]
            ),
            1,
            "only the folder the keeper trusts"
        );
        assert!(store.trusts(&bee, &app));
        assert!(!store.trusts(&bee, &elsewhere));
        // Another agent, or the same account: nothing to carry.
        assert_eq!(
            super::carry_starters_trust(
                &store,
                Some(&keeper_dir),
                "<codex>",
                std::slice::from_ref(&app)
            ),
            0
        );
        assert_eq!(
            super::carry_starters_trust(&store, Some(&keeper_dir), "<claude@keeper>", &[elsewhere]),
            0
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A bee starts in its caller's account until that is 90 % full in
    /// one of its windows.
    #[test]
    fn a_bee_inherits_the_callers_account_until_it_is_nearly_full() {
        let usage = |used: f64| crate::usage::AccountUsage {
            tool: "claude".into(),
            name: "x".into(),
            names: vec!["x".into()],
            default: false,
            plan: None,
            note: None,
            windows: vec![
                crate::usage::Window {
                    label: "week".into(),
                    used: 20.0,
                    resets_at: None,
                },
                crate::usage::Window {
                    label: "5h".into(),
                    used,
                    resets_at: None,
                },
            ],
        };
        assert!(super::inherits(None), "unmeasured: inherited");
        assert!(super::inherits(Some(&usage(89.9))));
        assert!(!super::inherits(Some(&usage(90.0))));
        assert!(!super::inherits(Some(&usage(97.0))));

        let base = crate::testdir::root().join(format!("imkr-inherit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = crate::account::Store {
            root: base.join("accounts"),
            home: base.join("home"),
        };
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        store
            .add(crate::account::Account {
                name: "zweit".into(),
                tool: "claude".into(),
                ..Default::default()
            })
            .unwrap();
        let named = |dir: Option<&std::path::Path>| {
            super::account_in(&store, "claude", dir).map(|a| a.name)
        };
        assert_eq!(named(None).as_deref(), Some("standard"));
        let own = store.root.join("claude").join("zweit");
        assert_eq!(named(Some(&own)).as_deref(), Some("zweit"));
        assert_eq!(named(Some(std::path::Path::new("/elsewhere"))), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_bee_of_any_agent_starts_that_agent_not_the_default_one() {
        let config = crate::config::Config::parse(
            "default_agent = \"claude\"\n[agent_commands]\n\
             ollama = \"codex --oss --local-provider ollama -m gpt-oss:20b\"\n",
        )
        .unwrap();
        // pi has no accounts: its bee must not get `<agent>`, which is claude.
        assert_eq!(start_in("pi", &config), ("pi".into(), "<pi>".into(), None));
        assert_eq!(config.expand_agents("<pi>", "/bin/imkr"), "pi");
        // An agent of the config's own runs as the program it starts.
        assert!(starts_agent("ollama", &config));
        assert!(!starts_agent("ls", &config));
        let (tool, agent, _) = start_in("ollama", &config);
        assert_eq!((tool.as_str(), agent.as_str()), ("codex", "<ollama>"));
        assert_eq!(
            config.expand_agents(&agent, "/bin/imkr"),
            "codex --oss --local-provider ollama -m gpt-oss:20b"
        );
    }

    #[test]
    fn a_folder_that_is_not_there_starts_nothing() {
        let here = crate::testdir::root().join(format!("imkr-keeper-dir-{}", std::process::id()));
        std::fs::create_dir_all(&here).unwrap();
        assert!(existing_dir(&here).is_ok());
        let gone = here.join("not-there");
        let error = existing_dir(&gone).unwrap_err().to_string();
        assert!(error.contains("no folder"), "{error}");
        assert!(error.contains("not-there"), "{error}");
        let file = here.join("a-file");
        std::fs::write(&file, "").unwrap();
        assert!(existing_dir(&file).is_err());
        let _ = std::fs::remove_dir_all(&here);
    }

    #[test]
    fn a_keeper_folder_has_a_place_for_commands() {
        let dir =
            crate::testdir::root().join(format!("imkr-keeper-befehle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        prepare(&dir).unwrap();
        assert!(dir.join("briefings").is_dir());
        assert!(dir.join(BEFEHLE).is_dir());
        assert!(dir.join("keeper-stand.md").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_input_names_the_skill_the_agent_way() {
        let dir = Path::new("/s/keeper/keeper");
        assert!(first_input("claude", dir).starts_with("/keeper Keeper folder: /s/keeper/keeper"));
        assert!(first_input("claude", dir).contains("befehle/"));
        assert!(first_input("codex", dir).starts_with("$keeper "));
        assert!(first_input("pi", dir).contains("skill keeper"));
    }

    #[test]
    fn the_keeper_mark_is_kept_and_old_saves_have_none() {
        let mut saved = crate::persist::Saved::new(
            1,
            std::collections::BTreeMap::default(),
            std::collections::BTreeMap::default(),
        );
        assert!(!serde_json::to_string(&saved).unwrap().contains("keeper"));
        saved.keeper = true;
        let back: crate::persist::Saved =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert!(back.keeper);
        // What older versions send has no mark.
        let mut old = serde_json::to_value(protocol::SessionInfo {
            name: "imker".into(),
            keeper: true,
            ..Default::default()
        })
        .unwrap();
        old.as_object_mut().unwrap().remove("keeper");
        let info: protocol::SessionInfo = serde_json::from_value(old).unwrap();
        assert!(!info.keeper);
    }

    #[test]
    fn a_kept_briefing_is_for_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let state = temp("brief");
        let path = keep_brief(&state, "bee", "secret").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "secret");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&state);
    }
}
