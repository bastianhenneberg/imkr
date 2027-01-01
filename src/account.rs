//! Several accounts of a coding agent on one machine: Claude Code and Codex
//! subscriptions, each logged in on its own, and providers such as
//! `OpenRouter` or a local Ollama that Claude Code reaches by address and key.
//!
//! An account is a set of environment variables an agent starts with. A
//! subscription gets a directory of its own (`CLAUDE_CONFIG_DIR`,
//! `CODEX_HOME`) holding only its login; everything else in it links to
//! the agent's usual directory (`~/.claude`, `~/.codex`), so settings,
//! hooks, skills and above all the conversations are the same in every
//! account, and a conversation goes on under another one. The usual
//! directory is the account `standard` of each agent.
//!
//! Accounts live in `<state>/accounts/`: `accounts.toml` (0600, it holds
//! the providers' keys) and a directory per account.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The account every agent has without one of imkr's: its usual directory.
pub const STANDARD: &str = "standard";

/// The agents accounts are for.
pub const TOOLS: &[&str] = &["claude", "codex"];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub name: String,
    /// `claude` or `codex`.
    pub tool: String,
    /// A provider's address (`ANTHROPIC_BASE_URL`), for Claude Code; without
    /// one the account is a subscription, logged in in its directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The provider's key (`ANTHROPIC_AUTH_TOKEN`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The model to ask the provider for (`ANTHROPIC_MODEL`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Account {
    pub fn is_standard(&self) -> bool {
        self.name == STANDARD
    }

    /// What it is, for lists: subscription or provider.
    pub fn kind(&self) -> String {
        match (&self.url, &self.model) {
            (Some(url), Some(model)) => format!("{url} · {model}"),
            (Some(url), None) => url.clone(),
            _ if self.is_standard() => format!("~/.{} as it is", self.tool),
            _ => "subscription".into(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    /// The account new shells start in, by agent, when not `standard`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    default: std::collections::BTreeMap<String, String>,
    /// Old names of renamed accounts, `tool:old` → new name: panes and
    /// saves that still carry the old one find the account, and another
    /// machine's list does not bring the old name back (`merge_in`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    renamed: std::collections::BTreeMap<String, String>,
    /// In the order to fall back in when one is used up.
    #[serde(default, rename = "account")]
    accounts: Vec<Account>,
}

impl File {
    /// `name` is an account's own from now on, no longer the old name of
    /// another: a default noted under it goes on meaning that other one.
    fn take_name(&mut self, tool: &str, name: &str) {
        if let Some(now) = self.renamed.remove(&format!("{tool}:{name}"))
            && self.default.get(tool).is_some_and(|d| d == name)
        {
            self.default.insert(tool.to_owned(), now);
        }
    }
}

/// How far ahead a limit can reset: the longest window is a week. A reset
/// read further ahead is an old line read after its day had passed, taken
/// for the same day next year (an account showed "used up until 09.11." for
/// a whole year).
pub const MAX_RESET_AHEAD: u64 = 8 * 24 * 3600;

/// Where the accounts are kept, and the user's home with the agents'
/// usual directories.
pub struct Store {
    pub root: PathBuf,
    pub home: PathBuf,
}

impl Store {
    /// This machine's: `<state>/accounts` and `$HOME`.
    pub fn here() -> Result<Self> {
        Ok(Self {
            root: crate::persist::state_dir()?.join("accounts"),
            home: PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?),
        })
    }

    fn file(&self) -> PathBuf {
        self.root.join("accounts.toml")
    }

    fn read(&self) -> File {
        std::fs::read_to_string(self.file())
            .ok()
            .and_then(|text| toml::from_str::<File>(&text).ok())
            .unwrap_or_default()
    }

    /// `read` for writing the list back: one that is there but cannot be
    /// read is an error, taken for empty it would lose every account.
    fn read_to_change(&self) -> Result<File> {
        let path = self.file();
        match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File::default()),
            read => read
                .map_err(anyhow::Error::new)
                .and_then(|text| {
                    // Without the line it quotes: providers' keys are in there.
                    toml::from_str(&text).map_err(|e| anyhow::anyhow!("{}", e.message().trim()))
                })
                .with_context(|| format!("could not read {}", path.display())),
        }
    }

    /// An error if the list is there but cannot be read; the other readers
    /// take it for empty, so that agents still start in `standard`.
    pub fn check(&self) -> Result<()> {
        self.read_to_change().map(|_| ())
    }

    /// The registered accounts, in their order.
    pub fn load(&self) -> Vec<Account> {
        self.read().accounts
    }

    /// The account new shells of `tool` start in: the one marked with
    /// `imkr account default`, else `standard`. One marked but not logged
    /// in here (synced from another machine, see `merge_in`, or logged out)
    /// keeps its mark — lists say so, see `default_set` — but agents start
    /// meanwhile in the first that is logged in, so that a new agent does
    /// not start at a login screen. `~/.claude` without a login of its own
    /// is not one of those.
    pub fn default_of(&self, tool: &str) -> String {
        if let Some(account) = self
            .default_set(tool)
            .and_then(|name| self.find(tool, &name))
            .filter(|a| self.logged_in(a))
        {
            return account.name;
        }
        self.listed(tool)
            .into_iter()
            .find(|a| self.logged_in(a))
            .map_or_else(|| STANDARD.to_owned(), |a| a.name)
    }

    /// The list of accounts as a file, for `imkr settings sync`: names,
    /// order, default and providers, never a login.
    pub fn list_file(&self) -> PathBuf {
        self.file()
    }

    /// Leaves of the list `text` (`merge_in`) what a paired machine may add
    /// by itself: accounts to log in to here. Not one with a provider, nor
    /// which is the default: agents started here would send what they work
    /// on to an address that machine chose. Returns the list, and the
    /// accounts left out that are not here.
    pub fn without_providers(&self, text: &str) -> Result<(String, Vec<String>)> {
        // Without the line it quotes, as in `read_to_change`.
        let mut there: File = toml::from_str(text).map_err(|e| {
            anyhow::anyhow!(
                "the accounts from there are not readable: {}",
                e.message().trim()
            )
        })?;
        there.default.clear();
        let provided = |a: &mut Account| a.url.is_some() || a.token.is_some() || a.model.is_some();
        let left_out = there
            .accounts
            .extract_if(.., provided)
            .filter(|a| self.find(&a.tool, &a.name).is_none())
            .map(|a| format!("{}:{}", a.tool, a.name))
            .collect();
        Ok((toml::to_string(&there)?, left_out))
    }

    /// Takes the list of another machine (`text`, its accounts.toml): every
    /// account it has that is missing here is added at its end, with its
    /// directory, so a subscription shows as not logged in until
    /// `imkr account login`. Nothing here is removed or changed; the default
    /// comes along when this machine has none. Returns the accounts added.
    pub fn merge_in(&self, text: &str) -> Result<Vec<String>> {
        let there: File =
            toml::from_str(text).context("the accounts from there are not readable")?;
        let mut file = self.read_to_change()?;
        let mut added = Vec::new();
        for account in there.accounts {
            if !TOOLS.contains(&account.tool.as_str()) || !valid_name(&account.name) {
                continue;
            }
            if file
                .accounts
                .iter()
                .any(|a| a.tool == account.tool && a.name == account.name)
                || file
                    .renamed
                    .contains_key(&format!("{}:{}", account.tool, account.name))
            {
                continue;
            }
            // Named like the login `standard` has here (alice's machine
            // gets the account `alice`): that subscription is there.
            let standard = Account {
                name: STANDARD.into(),
                tool: account.tool.clone(),
                ..Account::default()
            };
            if account.url.is_none()
                && self
                    .identity(&standard)
                    .is_some_and(|_| shown(self, &standard) == account.name)
            {
                continue;
            }
            self.clear_left_link(&account, &file)?;
            self.link_shared(&account)?;
            added.push(format!("{}:{}", account.tool, account.name));
            file.accounts.push(account);
        }
        for (tool, name) in there.default {
            file.default.entry(tool).or_insert(name);
        }
        self.write(&file)?;
        Ok(added)
    }

    /// The account marked as the standard of `tool` (`imkr account
    /// default NAME`), whether logged in or not; `None` when none is
    /// marked, then `~/.claude` (`standard`) is it.
    pub fn default_set(&self, tool: &str) -> Option<String> {
        let name = self.read().default.get(tool).cloned()?;
        self.find(tool, &name).map(|a| a.name)
    }

    /// Makes `account` the one new shells of its agent start in.
    pub fn set_default(&self, account: &Account) -> Result<()> {
        let mut file = self.read_to_change()?;
        if account.is_standard() {
            file.default.remove(&account.tool);
        } else {
            file.default
                .insert(account.tool.clone(), account.name.clone());
        }
        self.write(&file)
    }

    /// The account of `tool` called `given`: by its name only. It used to
    /// be found by who is logged in to it as well (`info` found the account
    /// `acme`), so the same word meant another place whenever a login
    /// changed — and a login had to go to exactly the place named.
    pub fn named(&self, tool: &str, given: &str) -> Option<Account> {
        self.find(tool, given)
    }

    /// The account of `tool` someone called `given` is logged in to, for
    /// saying “did you mean …” when no account has that name.
    pub fn logged_in_as(&self, tool: &str, given: &str) -> Option<Account> {
        self.of_tool(tool).into_iter().find(|a| {
            a.url.is_none()
                && self.last_identity(a).is_some_and(|i| {
                    i.shown
                        .split('@')
                        .next()
                        .is_some_and(|who| who.eq_ignore_ascii_case(given))
                })
        })
    }

    /// Renames the account `from` of `tool` to `to`: its entry, its
    /// directory, the default and its used-up note. The old directory
    /// stays as a link to the new one, so agents running with the old path
    /// in `CLAUDE_CONFIG_DIR` go on; the old name is remembered, so panes
    /// that carry it still find the account. Back to a name it had before
    /// works too, and to one another account had: a link there gives way
    /// (`move_dir`). Only an account of that name, or a real directory,
    /// is in the way.
    pub fn rename(&self, tool: &str, from: &str, to: &str) -> Result<Account> {
        if !valid_name(to) {
            bail!("account names use letters, digits, - and _, and are not `standard`");
        }
        let mut file = self.read_to_change()?;
        let Some(at) = file
            .accounts
            .iter()
            .position(|a| a.tool == tool && a.name == from)
        else {
            bail!("there is no {tool} account {from}");
        };
        if file.accounts.iter().any(|a| a.tool == tool && a.name == to) {
            bail!("there is a {tool} account {to} already; nothing was changed");
        }
        let old = file.accounts[at].clone();
        let mut new = old.clone();
        to.clone_into(&mut new.name);
        if let (Some(old_dir), Some(new_dir)) = (self.dir_of(&old), self.dir_of(&new)) {
            move_dir(&old_dir, &new_dir)?;
        }
        file.accounts[at] = new.clone();
        file.take_name(tool, to);
        if file.default.get(tool).is_some_and(|d| d == from) {
            file.default.insert(tool.to_owned(), to.to_owned());
        }
        let of_tool = format!("{tool}:");
        for (key, target) in &mut file.renamed {
            if key.starts_with(&of_tool) && target == from {
                to.clone_into(target);
            }
        }
        file.renamed.insert(format!("{tool}:{from}"), to.to_owned());
        self.write(&file)?;
        let mut used_up: std::collections::BTreeMap<String, u64> =
            std::fs::read_to_string(self.used_up_file())
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
        // A note left under the new name is of an account that is gone.
        let left = used_up.remove(&format!("{tool}:{to}"));
        let own = used_up.remove(&format!("{tool}:{from}"));
        if let Some(until) = own {
            used_up.insert(format!("{tool}:{to}"), until);
        }
        if left.is_some() || own.is_some() {
            std::fs::write(self.used_up_file(), serde_json::to_string(&used_up)?)?;
        }
        Ok(new)
    }

    fn save(&self, accounts: &[Account]) -> Result<()> {
        let mut file = self.read_to_change()?;
        file.accounts = accounts.to_vec();
        self.write(&file)
    }

    fn write(&self, file: &File) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = self.file();
        std::fs::create_dir_all(&self.root)?;
        let text = toml::to_string(file)?;
        let tmp = path.with_extension("tmp");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(text.as_bytes())?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    /// Every account of `tool`, `standard` first, then the registered ones
    /// in their order: the order to fall back in.
    pub fn of_tool(&self, tool: &str) -> Vec<Account> {
        let mut all = vec![Account {
            name: STANDARD.into(),
            tool: tool.into(),
            ..Account::default()
        }];
        all.extend(self.load().into_iter().filter(|a| a.tool == tool));
        all
    }

    /// The account called `name` of `tool`, also by a name it had before
    /// `rename`.
    pub fn find(&self, tool: &str, name: &str) -> Option<Account> {
        let all = self.of_tool(tool);
        if let Some(found) = all.iter().find(|a| a.name == name) {
            return Some(found.clone());
        }
        let now = self
            .read()
            .renamed
            .get(&format!("{tool}:{name}"))
            .cloned()?;
        all.into_iter().find(|a| a.name == now)
    }

    /// What lists call an account: its name, and for `standard` the
    /// directory it is (`~/.claude`) — `standard` is no name a person
    /// gave, and who is logged in there is said beside it.
    pub fn label(&self, account: &Account) -> String {
        if account.is_standard() {
            format!("~/.{}", account.tool)
        } else {
            account.name.clone()
        }
    }

    /// Whether `~/.claude` (`standard`) holds a login of its own that is
    /// alive: only then lists show it. Everyone's named accounts share it,
    /// it is no account of anyone's without one.
    fn base_has_login(&self, tool: &str) -> bool {
        let base = Account {
            name: STANDARD.into(),
            tool: tool.into(),
            ..Account::default()
        };
        // Who `.claude.json` names, with a login that is not spent: the
        // login itself may live in the system's keychain (macOS), so its
        // file is not asked for.
        self.identity(&base).is_some()
    }

    /// The agent's usual directory, which accounts share everything but
    /// the login with.
    pub fn usual_dir(&self, tool: &str) -> PathBuf {
        match tool {
            "codex" => self.home.join(".codex"),
            _ => self.home.join(".claude"),
        }
    }

    /// The account's own directory, `None` for `standard`.
    pub fn dir_of(&self, account: &Account) -> Option<PathBuf> {
        (!account.is_standard()).then(|| self.root.join(&account.tool).join(&account.name))
    }

    /// The name of the account a process of `tool` runs in, read from its
    /// environment (`environ`: `NAME=value` parts split by NUL, as
    /// `platform::environ` gives it): the account whose directory its
    /// `CLAUDE_CONFIG_DIR` / `CODEX_HOME` names, `standard` without one.
    /// `None` for a directory that is no account here, and for an
    /// environment without a single variable: that one could not be read
    /// (macOS 27 shows none of its own programs', #1982), and taking it
    /// for `standard` would drop the account imkr noted. An agent started
    /// by hand (`imkr account run`, `CLAUDE_CONFIG_DIR=… claude`, plain
    /// `claude` in a shell started in another account) runs in this one,
    /// whatever imkr noted for its pane (#1973).
    pub fn in_environ(&self, tool: &str, environ: &[u8]) -> Option<String> {
        crate::platform::parts(environ).next()?;
        let key = format!("{}=", variables(tool)[0]);
        let value = crate::platform::parts(environ)
            .find_map(|part| part.strip_prefix(key.as_bytes()))
            .map(|value| String::from_utf8_lossy(value).into_owned())
            .filter(|value| !value.is_empty());
        let Some(value) = value else {
            return Some(STANDARD.to_owned());
        };
        let dir = Path::new(&value);
        let same = |a: &Path, b: &Path| {
            a.components().eq(b.components())
                || a.canonicalize()
                    .is_ok_and(|a| b.canonicalize().ok() == Some(a))
        };
        if same(dir, &self.usual_dir(tool)) {
            return Some(STANDARD.to_owned());
        }
        // Under its own name, or a name it had before (`rename` leaves a
        // link there): `find` knows both.
        if dir
            .parent()
            .is_some_and(|parent| same(parent, &self.root.join(tool)))
            && let Some(name) = dir.file_name().and_then(|name| name.to_str())
            && let Some(account) = self.find(tool, name)
        {
            return Some(account.name);
        }
        self.load()
            .into_iter()
            .filter(|account| account.tool == tool)
            .find(|account| self.dir_of(account).is_some_and(|own| same(dir, &own)))
            .map(|account| account.name)
    }

    /// The environment an agent starts with in `account`: names with
    /// values. `standard` sets nothing.
    pub fn env(&self, account: &Account) -> Vec<(&'static str, String)> {
        let Some(dir) = self.dir_of(account) else {
            return Vec::new();
        };
        let dir = dir.to_string_lossy().into_owned();
        if account.tool == "codex" {
            return vec![("CODEX_HOME", dir)];
        }
        let mut env = vec![("CLAUDE_CONFIG_DIR", dir)];
        if let Some(url) = &account.url {
            // As OpenRouter and Ollama say: the key as a bearer token, and
            // no Anthropic key that would win over it.
            env.push(("ANTHROPIC_BASE_URL", url.clone()));
            env.push((
                "ANTHROPIC_AUTH_TOKEN",
                account.token.clone().unwrap_or_default(),
            ));
            env.push(("ANTHROPIC_API_KEY", String::new()));
            if let Some(model) = &account.model {
                env.push(("ANTHROPIC_MODEL", model.clone()));
            }
        }
        env
    }

    /// Links everything of the usual directory into `account`'s but its
    /// login, entries added since too, and shares Claude's `.claude.json`.
    /// Returns the names linked now.
    pub fn link_shared(&self, account: &Account) -> Result<Vec<String>> {
        let Some(dir) = self.dir_of(account) else {
            return Ok(Vec::new());
        };
        let usual = self.usual_dir(&account.tool);
        // Not used here yet: made, so that what it keeps later is shared.
        std::fs::create_dir_all(&usual)?;
        std::fs::create_dir_all(&dir)?;
        let mut linked = Vec::new();
        for entry in std::fs::read_dir(&usual)
            .with_context(|| format!("cannot read {}", usual.display()))?
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if own_file(&account.tool, &name) {
                continue;
            }
            let at = dir.join(&name);
            if at.symlink_metadata().is_ok() {
                continue;
            }
            std::os::unix::fs::symlink(entry.path(), &at)?;
            linked.push(name);
        }
        if account.tool == "claude" {
            self.share_claude_json(&dir)?;
        }
        Ok(linked)
    }

    /// Claude Code keeps its MCP servers, trusted projects and the like in
    /// `~/.claude.json`, next to the account's identity: a new account gets
    /// a copy without the identity and the caches that belong to it, later
    /// the MCP servers again.
    fn share_claude_json(&self, dir: &Path) -> Result<()> {
        let Ok(text) = std::fs::read_to_string(self.home.join(".claude.json")) else {
            return Ok(());
        };
        let usual: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let Some(usual) = usual.as_object() else {
            return Ok(());
        };
        let path = dir.join(".claude.json");
        let mut own: serde_json::Map<String, serde_json::Value> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        if own.is_empty() {
            for (key, value) in usual {
                if !account_bound(key) {
                    own.insert(key.clone(), value.clone());
                }
            }
        } else if let Some(servers) = usual.get("mcpServers") {
            own.insert("mcpServers".into(), servers.clone());
        }
        std::fs::write(&path, serde_json::to_string_pretty(&own)?)?;
        Ok(())
    }

    /// Registers an account and sets up its directory. A subscription is
    /// logged in afterwards, see `login_command`.
    pub fn add(&self, account: Account) -> Result<Account> {
        if !TOOLS.contains(&account.tool.as_str()) {
            bail!("accounts are for {}", TOOLS.join(" and "));
        }
        if !valid_name(&account.name) {
            bail!("account names use letters, digits, - and _, and are not `standard`");
        }
        if account.url.is_some() && account.tool != "claude" {
            bail!("providers by address are for claude; codex sets them in its config.toml");
        }
        if self
            .load()
            .iter()
            .any(|a| a.tool == account.tool && a.name == account.name)
        {
            bail!(
                "there is a {} account {} already",
                account.tool,
                account.name
            );
        }
        let mut file = self.read_to_change()?;
        self.clear_left_link(&account, &file)?;
        self.link_shared(&account)?;
        file.take_name(&account.tool, &account.name);
        file.accounts.push(account.clone());
        self.write(&file)?;
        // A note left under the name is of an account that is gone.
        let mut used_up = self.used_up();
        if used_up
            .remove(&format!("{}:{}", account.tool, account.name))
            .is_some()
        {
            std::fs::write(self.used_up_file(), serde_json::to_string(&used_up)?)?;
        }
        Ok(account)
    }

    /// Takes away a link where the new `account` gets its directory: one
    /// left by `rename`, into another account, or leading nowhere. The
    /// new account would otherwise live in that other one's directory and
    /// log it out. A link out of here is someone's own choice and stays.
    fn clear_left_link(&self, account: &Account, file: &File) -> Result<()> {
        let Some(dir) = self.dir_of(account).filter(|dir| dir.is_symlink()) else {
            return Ok(());
        };
        let left = file
            .renamed
            .contains_key(&format!("{}:{}", account.tool, account.name))
            || match (
                dir.canonicalize(),
                self.root.join(&account.tool).canonicalize(),
            ) {
                (Ok(to), Ok(accounts)) => to.parent() == Some(accounts.as_path()),
                _ => true,
            };
        if left {
            let target = std::fs::read_link(&dir)?;
            point_past(&dir, &target)?;
            std::fs::remove_file(&dir)
                .with_context(|| format!("could not remove the link {}", dir.display()))?;
        }
        Ok(())
    }

    /// Forgets an account and removes its directory: its login, and links
    /// to what stays shared.
    pub fn remove(&self, tool: &str, name: &str) -> Result<()> {
        let mut accounts = self.read_to_change()?.accounts;
        let Some(at) = accounts
            .iter()
            .position(|a| a.tool == tool && a.name == name)
        else {
            bail!("there is no {tool} account {name}");
        };
        let account = accounts.remove(at);
        self.save(&accounts)?;
        let mut file = self.read_to_change()?;
        if file.default.get(tool) == Some(&account.name) {
            file.default.remove(tool);
        }
        // Links left by `rename` go with it.
        let old: Vec<String> = file
            .renamed
            .iter()
            .filter(|(key, to)| key.starts_with(&format!("{tool}:")) && **to == account.name)
            .map(|(key, _)| key.clone())
            .collect();
        for key in old {
            file.renamed.remove(&key);
            let link = self.root.join(tool).join(&key[tool.len() + 1..]);
            if link.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
                let _ = std::fs::remove_file(link);
            }
        }
        self.write(&file)?;
        if let Some(dir) = self.dir_of(&account) {
            // Links and the login only: remove_dir_all does not follow links.
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(())
    }

    fn used_up_file(&self) -> PathBuf {
        self.root.join("used-up.json")
    }

    /// Until when each account is used up, seconds since 1970, by
    /// `tool:name`; past ones left out, and those further ahead than any
    /// limit resets (`MAX_RESET_AHEAD`): written before that was checked.
    fn used_up(&self) -> std::collections::BTreeMap<String, u64> {
        let now = crate::persist::now();
        let mut all: std::collections::BTreeMap<String, u64> =
            std::fs::read_to_string(self.used_up_file())
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
        all.retain(|_, until| *until > now && *until <= now + MAX_RESET_AHEAD);
        all
    }

    /// Notes that `account` hit its limit, until `until` (seconds since
    /// 1970), so that falling back skips it till then.
    pub fn mark_used_up(&self, account: &Account, until: u64) -> Result<()> {
        if until > crate::persist::now() + MAX_RESET_AHEAD {
            return Ok(());
        }
        let mut all = self.used_up();
        all.insert(format!("{}:{}", account.tool, account.name), until);
        std::fs::create_dir_all(&self.root)?;
        std::fs::write(self.used_up_file(), serde_json::to_string(&all)?)?;
        Ok(())
    }

    /// When `account` can be used again, as local time, if it is used up.
    pub fn used_up_until(&self, account: &Account) -> Option<String> {
        crate::protocol::chrono_like(self.used_up_for(account, &self.used_up())?)
    }

    /// Until when `account` is used up: its own note, or that of another
    /// account logged in to the same subscription, as limits are the
    /// subscription's.
    fn used_up_for(
        &self,
        account: &Account,
        used_up: &std::collections::BTreeMap<String, u64>,
    ) -> Option<u64> {
        if let Some(until) = used_up.get(&format!("{}:{}", account.tool, account.name)) {
            return Some(*until);
        }
        let identity = self.identity(account)?;
        self.of_tool(&account.tool)
            .into_iter()
            .filter(|other| other.name != account.name)
            .filter(|other| self.identity(other).is_some_and(|i| i.key == identity.key))
            .find_map(|other| {
                used_up
                    .get(&format!("{}:{}", other.tool, other.name))
                    .copied()
            })
    }

    /// The accounts that could take over from `current` of `tool`: those
    /// logged in and not used up, the next after `current` first, round.
    /// `freest` picks among them; on its own this order decides only
    /// where no numbers do.
    fn free_after(&self, tool: &str, current: &str) -> Vec<Account> {
        let all = self.of_tool(tool);
        let used_up = self.used_up();
        let at = all.iter().position(|a| a.name == current).unwrap_or(0);
        (1..all.len())
            .map(|step| &all[(at + step) % all.len()])
            .filter(|a| self.logged_in(a) && self.used_up_for(a, &used_up).is_none())
            .cloned()
            .collect()
    }

    /// The account to go on in after `current` of `tool`: of those
    /// `free_after` offers, the one with most of its limit left by
    /// `numbers` (a `usage::report`) — its week first, its five hours
    /// second, see `usage::fullness` — together with the window that
    /// decided, so a message can name it.
    ///
    /// Accounts the numbers say nothing about keep `free_after`'s order
    /// and come after those they do — a number beats a guess, and without
    /// any numbers this is plainly the next free account. So is a tie:
    /// `sort_by` is stable, and the first of two equally free accounts is
    /// the next in the list.
    pub fn freest(
        &self,
        tool: &str,
        current: &str,
        numbers: &[crate::usage::AccountUsage],
    ) -> Option<(Account, Option<crate::usage::Window>)> {
        Self::freest_of(self.free_after(tool, current), tool, numbers)
    }

    /// The account to move `current` of `tool` to before it runs out:
    /// as `freest`, but only one the numbers show below `at`
    /// percent in every window. An account without numbers is no
    /// candidate here — moving a working agent on a guess could move it
    /// into a fuller account than the one it leaves.
    pub fn freest_below(
        &self,
        tool: &str,
        current: &str,
        numbers: &[crate::usage::AccountUsage],
        at: f64,
    ) -> Option<(Account, Option<crate::usage::Window>)> {
        let free = self
            .free_after(tool, current)
            .into_iter()
            .filter(|account| {
                crate::usage::numbers_for(numbers, tool, &account.name).is_some_and(|usage| {
                    !usage.windows.is_empty() && !crate::usage::reaches(usage, at)
                })
            })
            .collect();
        Self::freest_of(free, tool, numbers)
    }

    /// The account a new agent of `tool` starts in when none is given
    /// (`imkr spawn` and `imkr keeper`): of those logged in and not
    /// used up, the freest by `numbers` — the default first, so that
    /// without numbers, or on a tie, nothing changes.
    ///
    /// With a threshold `at` (`Config::account_switch_at`) only accounts
    /// below it in every window count, as long as there is one: a bee
    /// started in an account at 97 % of its five hours would be moved
    /// again after its first turn. The second value says whether one was
    /// below it — `false` means every account had reached it, and the
    /// freest of them was taken anyway.
    pub fn freest_to_start(
        &self,
        tool: &str,
        numbers: &[crate::usage::AccountUsage],
        at: Option<f64>,
    ) -> Option<((Account, Option<crate::usage::Window>), bool)> {
        let free = self.free_to_start(tool);
        if let Some(at) = at.filter(|_| !numbers.is_empty()) {
            let below: Vec<Account> = free
                .iter()
                .filter(|account| {
                    crate::usage::numbers_for(numbers, tool, &account.name).is_some_and(|usage| {
                        !usage.windows.is_empty() && !crate::usage::reaches(usage, at)
                    })
                })
                .cloned()
                .collect();
            if let Some(found) = Self::freest_of(below, tool, numbers) {
                return Some((found, true));
            }
            return Self::freest_of(free, tool, numbers).map(|found| (found, false));
        }
        Self::freest_of(free, tool, numbers).map(|found| (found, true))
    }

    /// Logged in and not used up, the default first.
    fn free_to_start(&self, tool: &str) -> Vec<Account> {
        let default = self.default_of(tool);
        let used_up = self.used_up();
        let mut free: Vec<Account> = self
            .of_tool(tool)
            .into_iter()
            .filter(|a| self.logged_in(a) && self.used_up_for(a, &used_up).is_none())
            .collect();
        if let Some(at) = free.iter().position(|a| a.name == default) {
            let first = free.remove(at);
            free.insert(0, first);
        }
        free
    }

    /// The first of `free` by `numbers`, see `freest`.
    fn freest_of(
        free: Vec<Account>,
        tool: &str,
        numbers: &[crate::usage::AccountUsage],
    ) -> Option<(Account, Option<crate::usage::Window>)> {
        let mut rated: Vec<(&Account, (f64, f64), &crate::usage::Window)> = free
            .iter()
            .filter_map(|account| {
                let usage = crate::usage::numbers_for(numbers, tool, &account.name)?;
                Some((
                    account,
                    crate::usage::fullness(usage)?,
                    crate::usage::deciding(usage)?,
                ))
            })
            .collect();
        rated.sort_by(|(_, a, _), (_, b, _)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        if let Some((account, _, window)) = rated.first() {
            return Some(((*account).clone(), Some((*window).clone())));
        }
        free.into_iter().next().map(|account| (account, None))
    }

    /// Who is logged in to a subscription account, as far as its login
    /// files tell: Claude Code's `oauthAccount` in `.claude.json`, the id
    /// token in Codex' `auth.json`. `None` for providers and accounts not
    /// logged in.
    pub fn identity(&self, account: &Account) -> Option<Identity> {
        if self.login_dead(account) {
            return None;
        }
        self.last_identity(account)
    }

    /// Who `account` is or was logged in as: `identity`, also when the
    /// login is spent and only `.claude.json` still names the person.
    pub fn last_identity(&self, account: &Account) -> Option<Identity> {
        if account.url.is_some() {
            return None;
        }
        if account.tool.as_str() == "codex" {
            let file = match self.dir_of(account) {
                Some(dir) => dir.join("auth.json"),
                None => self.usual_dir("codex").join("auth.json"),
            };
            let auth: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
            let token = auth["tokens"]["id_token"].as_str()?;
            let claims: serde_json::Value =
                serde_json::from_slice(&base64url(token.split('.').nth(1)?)?).ok()?;
            let email = claims["email"].as_str()?.to_owned();
            let id = claims["https://api.openai.com/auth"]["chatgpt_account_id"]
                .as_str()
                .unwrap_or_default();
            Some(Identity {
                key: format!("{email}|{id}"),
                shown: email,
            })
        } else {
            let file = match self.dir_of(account) {
                Some(dir) => dir.join(".claude.json"),
                None => self.home.join(".claude.json"),
            };
            let config: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
            let login = &config["oauthAccount"];
            let email = login["emailAddress"].as_str()?.to_owned();
            let org = login["organizationUuid"].as_str().unwrap_or_default();
            Some(Identity {
                key: format!("{email}|{org}"),
                shown: email,
            })
        }
    }

    /// Another account of the same agent logged in to the same
    /// subscription: a second one gains nothing, its limit is the same.
    pub fn same_login(&self, account: &Account) -> Option<Account> {
        let identity = self.identity(account)?;
        self.of_tool(&account.tool)
            .into_iter()
            .filter(|other| other.name != account.name)
            .find(|other| self.identity(other).is_some_and(|i| i.key == identity.key))
    }

    /// The accounts of `tool` as lists show them: every named one, logged
    /// in or not — a place keeps its name and its line when its login is
    /// gone, so that it can be logged in again by that name. `~/.claude`
    /// (`standard`) only when it holds a login of its own, or when there
    /// is no named account at all.
    pub fn listed(&self, tool: &str) -> Vec<Account> {
        let all = self.of_tool(tool);
        let named = all.len() > 1;
        all.into_iter()
            .filter(|a| !a.is_standard() || !named || self.base_has_login(tool))
            .collect()
    }

    /// Who each subscription account of `tool` is logged in to now, by
    /// name: the `Identity::key`, `None` when logged out. `App` compares
    /// it from look to look to notice a login that changed under running
    /// agents (a `/login` in one of them).
    pub fn logins(&self, tool: &str) -> Vec<(Account, Option<String>)> {
        self.of_tool(tool)
            .into_iter()
            .filter(|a| a.url.is_none())
            .map(|a| {
                let key = self.identity(&a).map(|i| i.key);
                (a, key)
            })
            .collect()
    }

    /// Claude Code's `.claude.json` of `account`: in its directory, for
    /// `standard` the one in the home.
    fn claude_json(&self, account: &Account) -> PathBuf {
        match self.dir_of(account) {
            Some(dir) => dir.join(".claude.json"),
            None => self.home.join(".claude.json"),
        }
    }

    /// Whether Claude Code in `account` trusts `dir`: it or a folder above
    /// it has the trust question answered (`projects[path]
    /// .hasTrustDialogAccepted`), as Claude Code itself looks.
    pub fn trusts(&self, account: &Account, dir: &Path) -> bool {
        let Some(config) = std::fs::read_to_string(self.claude_json(account))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            return false;
        };
        dir.ancestors().any(|at| {
            config["projects"][at.to_string_lossy().as_ref()]["hasTrustDialogAccepted"]
                .as_bool()
                .unwrap_or(false)
        })
    }

    /// Carries the trust in `dir` from account `from` into `into` on a
    /// switch: each account keeps its own list,
    /// so after a switch Claude Code asked again and the agent stood still.
    /// Only for exactly `dir`, only when `from` trusts it, and nothing
    /// else of the entry or the file. Returns whether it wrote.
    pub fn carry_trust(&self, from: &Account, into: &Account, dir: &Path) -> Result<bool> {
        if from.tool != "claude"
            || into.tool != "claude"
            || into.url.is_some()
            || !self.trusts(from, dir)
            || self.trusts(into, dir)
        {
            return Ok(false);
        }
        let path = self.claude_json(into);
        let mut config: serde_json::Value = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("{} is not readable", path.display()))?,
            Err(_) => serde_json::json!({}),
        };
        let Some(top) = config.as_object_mut() else {
            bail!("{} is no JSON object", path.display());
        };
        let projects = top
            .entry("projects")
            .or_insert_with(|| serde_json::json!({}));
        let Some(projects) = projects.as_object_mut() else {
            bail!("projects in {} is no object", path.display());
        };
        let entry = projects
            .entry(dir.to_string_lossy().into_owned())
            .or_insert_with(|| serde_json::json!({}));
        let Some(entry) = entry.as_object_mut() else {
            bail!("the entry of {} is no object", dir.display());
        };
        entry.insert(
            "hasTrustDialogAccepted".into(),
            serde_json::Value::Bool(true),
        );
        write_claude_json(&path, &config)?;
        Ok(true)
    }

    /// One side of an account move as Claude Code names it in
    /// `approvedAccountMoves`: `login:<account uuid>:<organisation uuid>`
    /// from `oauthAccount` in the account's `.claude.json`. `None` for
    /// providers and accounts never logged in.
    fn login_key(&self, account: &Account) -> Option<String> {
        if account.tool != "claude" || account.url.is_some() {
            return None;
        }
        let config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(self.claude_json(account)).ok()?).ok()?;
        let login = &config["oauthAccount"];
        Some(format!(
            "login:{}:{}",
            login["accountUuid"].as_str().filter(|s| !s.is_empty())?,
            login["organizationUuid"]
                .as_str()
                .filter(|s| !s.is_empty())?
        ))
    }

    /// Answers Claude Code's "This session belongs to another account"
    /// ahead: a conversation resumed in
    /// `into` that another of these accounts started stops there and
    /// waits for a choice, at every switch and in every bee. Claude Code
    /// keeps the answer "Continue, and don't ask again" in the target's
    /// `.claude.json` as `approvedAccountMoves["<from>><into>"] = true`;
    /// this writes it for every other Claude account of this store and
    /// `standard`, all of them the user's own. Only missing keys, nothing
    /// else of the file. Returns whether it wrote.
    pub fn approve_moves(&self, into: &Account) -> Result<bool> {
        let Some(to) = self.login_key(into) else {
            return Ok(false);
        };
        let standard = Account {
            name: STANDARD.into(),
            tool: "claude".into(),
            ..Account::default()
        };
        let mut moves: Vec<String> = self
            .load()
            .into_iter()
            .chain(std::iter::once(standard))
            .filter_map(|a| self.login_key(&a))
            .filter(|from| *from != to)
            .map(|from| format!("{from}>{to}"))
            .collect();
        moves.sort();
        moves.dedup();
        if moves.is_empty() {
            return Ok(false);
        }
        let path = self.claude_json(into);
        let mut config: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .with_context(|| format!("cannot read {}", path.display()))?,
        )
        .with_context(|| format!("{} is not readable", path.display()))?;
        let Some(top) = config.as_object_mut() else {
            bail!("{} is no JSON object", path.display());
        };
        let approved = top
            .entry("approvedAccountMoves")
            .or_insert_with(|| serde_json::json!({}));
        let Some(approved) = approved.as_object_mut() else {
            bail!("approvedAccountMoves in {} is no object", path.display());
        };
        let mut wrote = false;
        for key in moves {
            if approved.get(&key).and_then(serde_json::Value::as_bool) != Some(true) {
                approved.insert(key, serde_json::Value::Bool(true));
                wrote = true;
            }
        }
        if wrote {
            write_claude_json(&path, &config)?;
        }
        Ok(wrote)
    }

    /// The file holding the Claude login of `account`, `standard`'s too.
    pub fn claude_credentials(&self, account: &Account) -> PathBuf {
        self.dir_of(account)
            .unwrap_or_else(|| self.usual_dir("claude"))
            .join(".credentials.json")
    }

    /// Whether the Claude login of `account` is there but spent: Claude
    /// Code empties it when the server refuses its refresh token, and
    /// `.claude.json` still names who was logged in. Such a login needs
    /// `/login` again; it is no subscription to fall back to or to count
    /// twice. A login file it cannot read is not called dead.
    pub fn login_dead(&self, account: &Account) -> bool {
        if account.url.is_some() || account.tool != "claude" {
            return false;
        }
        let Ok(text) = std::fs::read_to_string(self.claude_credentials(account)) else {
            return false;
        };
        let Ok(login) = serde_json::from_str::<serde_json::Value>(&text) else {
            return false;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        login_spent(&login, now)
    }

    /// Whether the account can be used: a subscription needs its login.
    pub fn logged_in(&self, account: &Account) -> bool {
        if account.url.is_some() {
            return true;
        }
        if self.login_dead(account) {
            return false;
        }
        let Some(dir) = self.dir_of(account) else {
            return true;
        };
        match account.tool.as_str() {
            "codex" => dir.join("auth.json").exists(),
            _ => dir.join(".credentials.json").exists(),
        }
    }
}

/// Moves an account's directory and leaves a link to the new one. A link
/// at the new path gives way, wherever it leads: only the link goes, never
/// what it leads to, and links that went through it are pointed past it
/// first, so the agents of another account on an older path stay in
/// theirs. A real directory or file there is an error. A step that fails
/// takes the move back: the list of accounts still has the old name then.
fn move_dir(old: &Path, new: &Path) -> Result<()> {
    use std::os::unix::fs::symlink;
    let link = match new.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("could not look at {}", new.display())),
        Ok(there) if there.is_symlink() => Some(std::fs::read_link(new)?),
        Ok(_) => bail!(
            "{} is there already and belongs to no account; nothing was changed. Move it away \
             to use the name",
            new.display()
        ),
    };
    let same = |a: &Path, b: &Path| {
        a.canonicalize()
            .is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
    };
    if link.is_some() && old.is_symlink() && same(old, new) {
        // Both only lead to a directory elsewhere, maybe one through the
        // other: the new path is right as it is.
        return Ok(());
    }
    if let Some(target) = &link {
        if !same(old, new) {
            point_past(new, target)?;
        }
        std::fs::remove_file(new)
            .with_context(|| format!("could not remove the link {}", new.display()))?;
    }
    if !old.exists() {
        return Ok(());
    }
    let put_link_back = || {
        if let Some(target) = &link {
            let _ = symlink(target, new);
        }
    };
    if let Err(e) = std::fs::rename(old, new) {
        put_link_back();
        return Err(e).with_context(|| format!("could not rename {}", old.display()));
    }
    // Both lie next to each other, so the name alone is the way there.
    if let Err(e) = symlink(new.file_name().unwrap_or(new.as_os_str()), old) {
        if std::fs::rename(new, old).is_ok() {
            put_link_back();
        }
        return Err(e).with_context(|| format!("could not leave a link at {}", old.display()));
    }
    Ok(())
}

/// Points the links next to `link` that lead to it at its `target`.
fn point_past(link: &Path, target: &Path) -> Result<()> {
    let Some(parent) = link.parent() else {
        return Ok(());
    };
    for entry in std::fs::read_dir(parent)?.flatten() {
        let path = entry.path();
        if path == link || !std::fs::read_link(&path).is_ok_and(|to| parent.join(to) == link) {
            continue;
        }
        // Renamed over it, so that the path is never gone.
        let tmp = parent.join(".imkr-link-tmp");
        let _ = std::fs::remove_file(&tmp);
        std::os::unix::fs::symlink(target, &tmp)
            .and_then(|()| std::fs::rename(&tmp, &path))
            .with_context(|| format!("could not point {} elsewhere", path.display()))?;
    }
    Ok(())
}

/// What a pane's frame says about the account its agent runs in: the
/// provider and model for one by address (`Ollama · qwen3-coder`), else who is logged
/// in, the address before the @ (`alice`), else the account's name.
pub fn shown(store: &Store, account: &Account) -> String {
    if let Some(url) = &account.url {
        // A provider's model is the account's choice, not in a transcript.
        return match &account.model {
            Some(model) => format!("{} · {model}", provider_name(url)),
            None => provider_name(url),
        };
    }
    store
        .identity(account)
        .map(|i| i.shown.split('@').next().unwrap_or_default().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| account.name.clone())
}

/// A provider by its address: the known ones by name, others by host.
pub fn provider_name(url: &str) -> String {
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', '?'])
        .next()
        .unwrap_or_default();
    let known = [
        ("openrouter", "OpenRouter"),
        ("11434", "Ollama"),
        ("ollama", "Ollama"),
        ("anthropic", "Anthropic"),
        ("openai", "OpenAI"),
    ];
    known
        .iter()
        .find(|(part, _)| host.contains(part))
        .map_or_else(|| host.to_owned(), |(_, name)| (*name).to_owned())
}

/// Writes Claude Code's `.claude.json` next to it and renames it over
/// it: Claude Code reads it any time.
fn write_claude_json(path: &Path, config: &serde_json::Value) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("json.imkr-tmp");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(serde_json::to_string_pretty(config)?.as_bytes())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Who an account is logged in as: `shown` in lists, `key` to compare
/// (the address with the organisation or account it belongs to).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub shown: String,
    /// The login and its organisation: alike for one subscription.
    pub key: String,
}

/// Decodes unpadded base64url, as in the parts of a JSON web token.
fn base64url(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bits = 0u32;
    let mut count = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "bits keeps only its low count + 8 bits, so bits >> count < 256"
            )]
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    Some(out)
}

/// Whether a Claude login (`.credentials.json`) can no longer renew
/// itself at `now` (seconds): no refresh token, or one past its end.
pub fn login_spent(login: &serde_json::Value, now: u64) -> bool {
    let oauth = &login["claudeAiOauth"];
    if !oauth.is_object() {
        return false;
    }
    let refresh = oauth["refreshToken"].as_str().unwrap_or_default();
    let ends = oauth["refreshTokenExpiresAt"].as_u64().unwrap_or(0) / 1000;
    refresh.is_empty() || (ends > 0 && ends <= now)
}

pub fn valid_name(name: &str) -> bool {
    crate::protocol::valid_session_name(name) && name != STANDARD
}

/// What stays an account's own in its directory: the login.
fn own_file(tool: &str, name: &str) -> bool {
    match tool {
        "codex" => name == "auth.json",
        _ => name == ".credentials.json" || name == ".claude.json",
    }
}

/// Keys of `.claude.json` that belong to the logged in account.
fn account_bound(key: &str) -> bool {
    matches!(
        key,
        "oauthAccount" | "userID" | "anonymousId" | "hasAvailableSubscription"
    ) || key.starts_with("cached")
        || key.ends_with("Cache")
}

/// What any account of `tool` may set: cleared before another one's are,
/// so that nothing of the one before is left.
pub fn variables(tool: &str) -> &'static [&'static str] {
    match tool {
        "codex" => &["CODEX_HOME"],
        _ => &[
            "CLAUDE_CONFIG_DIR",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_MODEL",
        ],
    }
}

/// Whether the conversation an agent would be restarted with is there.
/// A switch of account is always a restart — the environment of a running
/// process cannot be changed from outside — and `claude --resume <id>`
/// ends with “No conversation found with session ID” when the id has
/// nothing saved behind it. The agent is then gone, and with it whatever
/// it was told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conversation {
    /// Saved and ready to be picked up again.
    Found,
    /// Looked where it would have to be, and it is not there: restarting
    /// would end the agent for nothing.
    Missing,
    /// Cannot be told from here — then the restart is watched instead of
    /// refused (`App::check_resumed`).
    Unknown,
}

impl Store {
    /// Whether `session` of `tool` has a saved conversation, looked up
    /// where the agent keeps it. For Claude Code that is
    /// `<account>/projects/<directory>/<id>.jsonl`; `projects` is a link
    /// to the one shared directory (see `sync`), so a conversation
    /// started in another account is found here too — that is why a
    /// switch can carry it over at all.
    ///
    /// `Unknown` where there is nothing to check against: no session id
    /// (the command is then `--continue`, which takes whatever is newest)
    /// or an agent whose store this does not know.
    pub fn conversation(&self, tool: &str, session: Option<&str>) -> Conversation {
        if tool != "claude" {
            return Conversation::Unknown;
        }
        let Some(session) = session.filter(|s| !s.is_empty()) else {
            return Conversation::Unknown;
        };
        let file = format!("{session}.jsonl");
        let mut looked = false;
        for dir in self.conversation_dirs(tool) {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            looked = true;
            for entry in entries.flatten() {
                let kept = entry.path().join(&file);
                if std::fs::metadata(&kept).is_ok_and(|m| m.len() > 0) {
                    return Conversation::Found;
                }
            }
        }
        // Only a directory that could be read says anything.
        if looked {
            Conversation::Missing
        } else {
            Conversation::Unknown
        }
    }

    /// Where the agents keep their conversations, newest account first:
    /// every account's `projects`, as they are links to the same shared
    /// directory but one of them may be missing.
    fn conversation_dirs(&self, tool: &str) -> Vec<PathBuf> {
        let mut dirs = vec![self.usual_dir(tool).join("projects")];
        for account in self.of_tool(tool) {
            if let Some(dir) = self.dir_of(&account) {
                dirs.push(dir.join("projects"));
            }
        }
        dirs
    }
}

/// What an agent prints when picking a conversation up again failed, so
/// that a session which dies on a restart is never lost quietly.
const RESUME_FAILED: &[&str] = &["no conversation found", "no conversation to resume"];

/// Whether `tail`, the end of a pane's screen, says the restart could not
/// pick the conversation up again.
pub fn resume_failed(tail: &str) -> bool {
    let lower = tail.to_lowercase();
    RESUME_FAILED.iter().any(|p| lower.contains(p))
}

/// The command that picks `session` (the agent's conversation id from its
/// hooks) up again, else the newest conversation where it runs.
pub fn resume_command(tool: &str, session: Option<&str>) -> Vec<String> {
    let session = session.filter(|s| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    });
    let words: &[&str] = match (tool, session) {
        ("codex", Some(id)) => &["codex", "resume", id],
        ("codex", None) => &["codex", "resume", "--last"],
        (_, Some(id)) => &["claude", "--resume", id],
        (_, None) => &["claude", "--continue"],
    };
    words.iter().map(|w| (*w).to_owned()).collect()
}

/// Whether the end of an agent's screen (`tail`, its last lines) says its
/// account is used up, as Claude Code (“5-hour limit reached ∙ resets
/// 7pm”, “usage limit reached … reset at 3pm”) and Codex (“You've hit your
/// usage limit”) do. With when it frees up again, seconds since 1970,
/// where it says so; five hours from now where not.
pub fn used_up_in(tail: &str, now: u64) -> Option<u64> {
    let lower = tail.to_lowercase();
    // The agents' own words, not anything about limits.
    //
    // **The second list for the same screen is `agent::FAILURES`**
    // (`src/agent.rs`). That one decides what the pane *shows* (✗
    // “limit reached”); this one decides whether imkr *acts* — it is the
    // only gate to the automatic switch, through `App::check_used_up`.
    // They ran apart once already: `FAILURES` matched “weekly limit” as a
    // substring while this list wanted “weekly limit reached”, so the
    // agent showed ✗ and nothing moved. A wording added to one
    // belongs in the other.
    let hit = [
        "usage limit reached",
        "-hour limit reached",
        "weekly limit reached",
        "limit reached ∙ resets",
    ]
    .iter()
    .any(|p| lower.contains(p))
        || hit_your_limit(&lower);
    if !hit {
        return None;
    }
    Some(reset_time(&lower, now).unwrap_or(now + 5 * 3600))
}

/// “hit your … limit”, whatever names the limit in between: Claude Code
/// says “You've hit your weekly limit”, “… your 5-hour limit”, “… your
/// opus weekly limit”. A fixed phrase misses every new wording, and
/// missing it is what left a bee standing in front of a full account:
/// this is the one gate to the automatic switch.
///
/// Only the next few words count, so a sentence that merely mentions a
/// limit somewhere later does not.
fn hit_your_limit(lower: &str) -> bool {
    lower.split("hit your ").skip(1).any(|rest| {
        rest.split_whitespace()
            .take(3)
            .any(|w| w.trim_matches(|c: char| !c.is_alphanumeric()) == "limit")
    })
}

/// The months as the agents abbreviate them, in the order of `tm_mon`.
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// The time after “resets” or “reset at”, like `7pm`, `3:30 pm` or
/// `19:00`, as the next such moment, local time, seconds since 1970.
/// A reset that names a day as well — “resets Nov 5, 4am” — is read as
/// that day, not as the hour `5`: a day too early puts a still full
/// account back in the pool, and the fallback then moves an agent onto
/// it.
fn reset_time(text: &str, now: u64) -> Option<u64> {
    let at = text.find("reset")?;
    let rest = &text[at..];
    if let Some(day) = reset_date(rest, now) {
        return Some(day);
    }
    let start = rest.find(|c: char| c.is_ascii_digit())?;
    // Only a time right after the word, not one further on.
    if start > 14 {
        return None;
    }
    let rest = &rest[start..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let mut hour: u32 = digits.parse().ok()?;
    let mut minute = 0;
    let mut after = &rest[digits.len()..];
    if let Some(m) = after.strip_prefix(':') {
        let digits: String = m.chars().take_while(char::is_ascii_digit).collect();
        minute = digits.parse().ok()?;
        after = &m[digits.len()..];
    }
    let after = after.trim_start();
    if after.starts_with("pm") && hour < 12 {
        hour += 12;
    } else if after.starts_with("am") && hour == 12 {
        hour = 0;
    }
    if hour > 23 || minute > 59 {
        return None;
    }
    // The next time it is hour:minute here.
    let t: libc::time_t = now.cast_signed();
    // SAFETY: localtime_r only writes the `tm` it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r only writes the `tm` it is given.
    if unsafe { libc::localtime_r(&raw const t, &raw mut tm) }.is_null() {
        return None;
    }
    let since_midnight = u64::try_from(tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec).ok()?;
    let midnight = now - since_midnight;
    let target = midnight + u64::from(hour * 3600 + minute * 60);
    Some(if target > now {
        target
    } else {
        target + 24 * 3600
    })
}

/// A reset that names a month and a day, counted from `rest`, which
/// starts at the word “reset”: `resets nov 5, 4am`. `None` where no
/// month stands close behind the word, so the plain hour is read as
/// before.
fn reset_date(rest: &str, now: u64) -> Option<u64> {
    // Only just behind the word — and cut on a character boundary: these
    // lines carry “·” and “∙”, and slicing a `str` by bytes panics in the
    // middle of one. This runs in the tick for every agent's screen.
    let head: String = rest.chars().take(24).collect();
    let (at, mon) = MONTHS
        .iter()
        .enumerate()
        .filter_map(|(i, m)| head.find(m).map(|at| (at, i)))
        .min_by_key(|(at, _)| *at)?;
    let after = &rest[at + 3..];
    let digits = |s: &str| -> Option<(u32, usize)> {
        let start = s.find(|c: char| c.is_ascii_digit())?;
        let text: String = s[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        Some((text.parse().ok()?, start + text.len()))
    };
    let (day, used) = digits(after)?;
    if !(1..=31).contains(&day) {
        return None;
    }
    // The time behind the day, where one stands there: “nov 5, 4am”.
    let (mut hour, minute) = match digits(&after[used..]) {
        Some((h, end)) if h <= 23 => {
            let mut rest = &after[used + end..];
            let mut minute = 0;
            if let Some(m) = rest.strip_prefix(':')
                && let Some((min, end)) = digits(m)
            {
                if min > 59 {
                    return None;
                }
                minute = min;
                rest = &m[end..];
            }
            let rest = rest.trim_start();
            if rest.starts_with("pm") && h < 12 {
                (h + 12, minute)
            } else if rest.starts_with("am") && h == 12 {
                (0, minute)
            } else {
                (h, minute)
            }
        }
        _ => (0, 0),
    };
    if hour > 23 {
        hour = 0;
    }
    // That day in the year it is next, local time.
    let t: libc::time_t = now.cast_signed();
    // SAFETY: localtime_r only writes the `tm` it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r only writes the `tm` it is given.
    if unsafe { libc::localtime_r(&raw const t, &raw mut tm) }.is_null() {
        return None;
    }
    for year in [tm.tm_year, tm.tm_year + 1] {
        // SAFETY: mktime only reads and normalises the `tm` it is given.
        let mut want: libc::tm = unsafe { std::mem::zeroed() };
        want.tm_year = year;
        want.tm_mon = i32::try_from(mon).ok()?;
        want.tm_mday = i32::try_from(day).ok()?;
        want.tm_hour = i32::try_from(hour).ok()?;
        want.tm_min = i32::try_from(minute).ok()?;
        want.tm_isdst = -1;
        // SAFETY: mktime only reads and normalises the `tm` it is given.
        let stamp = unsafe { libc::mktime(&raw mut want) };
        if let Ok(stamp) = u64::try_from(stamp)
            && stamp > now
            && stamp <= now + MAX_RESET_AHEAD
        {
            return Some(stamp);
        }
    }
    None
}

/// The command that logs a subscription in, run in a terminal with the
/// account's environment.
pub fn login_command(account: &Account) -> Vec<String> {
    match account.tool.as_str() {
        "codex" => vec!["codex".into(), "login".into()],
        _ => vec!["claude".into(), "/login".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude_login(dir: &Path, email: &str, org: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(".claude.json"),
            format!(
                r#"{{"oauthAccount":{{"emailAddress":"{email}","organizationUuid":"{org}"}}}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join(".credentials.json"), "secret").unwrap();
    }

    /// The account an agent runs in is read from its environment: its
    /// directory under its name, under a name it had before (`rename`
    /// leaves a link there), `standard` without a directory or with the
    /// usual one, and nothing for a directory that is no account (#1973).
    #[test]
    fn the_account_is_read_from_an_agents_environment() {
        let base = crate::testdir::root().join(format!("imkr-in-environ-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        for (tool, name) in [("claude", "old"), ("codex", "work")] {
            store
                .add(Account {
                    name: name.into(),
                    tool: tool.into(),
                    ..Account::default()
                })
                .unwrap();
        }
        let env = |pairs: &[(&str, &Path)]| -> Vec<u8> {
            let mut raw = b"HOME=/h\0PATH=/bin\0".to_vec();
            for (key, value) in pairs {
                raw.extend(format!("{key}={}\0", value.display()).bytes());
            }
            raw
        };
        let old = store.root.join("claude/old");
        assert_eq!(
            store.in_environ("claude", &env(&[("CLAUDE_CONFIG_DIR", &old)])),
            Some("old".into())
        );
        store.rename("claude", "old", "new").unwrap();
        // A process started before the rename still names the old folder.
        assert_eq!(
            store.in_environ("claude", &env(&[("CLAUDE_CONFIG_DIR", &old)])),
            Some("new".into())
        );
        assert_eq!(
            store.in_environ(
                "claude",
                &env(&[("CLAUDE_CONFIG_DIR", &store.root.join("claude/new/"))])
            ),
            Some("new".into())
        );
        // Through a link to the accounts' folder.
        let link = base.join("link");
        std::os::unix::fs::symlink(&store.root, &link).unwrap();
        assert_eq!(
            store.in_environ(
                "claude",
                &env(&[("CLAUDE_CONFIG_DIR", &link.join("claude/new"))])
            ),
            Some("new".into())
        );
        assert_eq!(store.in_environ("claude", &env(&[])), Some(STANDARD.into()));
        // An environment that could not be read says nothing (#1982).
        assert_eq!(store.in_environ("claude", b""), None);
        assert_eq!(store.in_environ("codex", b""), None);
        assert_eq!(
            store.in_environ(
                "claude",
                &env(&[("CLAUDE_CONFIG_DIR", &store.usual_dir("claude"))])
            ),
            Some(STANDARD.into())
        );
        assert_eq!(
            store.in_environ(
                "claude",
                &env(&[("CLAUDE_CONFIG_DIR", &base.join("elsewhere"))])
            ),
            None
        );
        // Each agent its own variable.
        let work = store.root.join("codex/work");
        assert_eq!(
            store.in_environ("codex", &env(&[("CODEX_HOME", &work)])),
            Some("work".into())
        );
        assert_eq!(
            store.in_environ("claude", &env(&[("CODEX_HOME", &work)])),
            Some(STANDARD.into())
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Standard and a second account logged in to the same subscription:
    /// found as the same, and used up together, since the limit is the
    /// subscription's (a real setup: `standard` and `bob`).
    #[test]
    fn the_same_subscription_twice_is_found_and_used_up_together() {
        let base = crate::testdir::root().join(format!("imkr-same-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        claude_login(&store.home, "me@x", "org1");
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        for name in ["twin", "other"] {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap();
        }
        let dir = |name: &str| store.root.join("claude").join(name);
        claude_login(&dir("twin"), "me@x", "org1");
        claude_login(&dir("other"), "me@x", "org2");
        let find = |name: &str| store.find("claude", name).unwrap();

        assert_eq!(store.identity(&find("twin")).unwrap().shown, "me@x");
        assert_eq!(store.same_login(&find("twin")).unwrap().name, STANDARD);
        assert_eq!(store.same_login(&find(STANDARD)).unwrap().name, "twin");
        // Same address, other organisation: another subscription.
        assert!(store.same_login(&find("other")).is_none());

        store
            .mark_used_up(&find(STANDARD), crate::persist::now() + 3600)
            .unwrap();
        assert!(store.used_up_until(&find("twin")).is_some());
        assert_eq!(
            store.freest("claude", STANDARD, &[]).unwrap().0.name,
            "other"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The numbers decide, not the list order: a real case was
    /// `bob` at 88 % of its week and `department` at 12 %, with a
    /// third account standing between them in the list.
    #[test]
    fn the_freest_account_is_picked_by_its_numbers_not_by_the_order() {
        let base = crate::testdir::root().join(format!("imkr-freest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        claude_login(&store.home, "me@x", "org1");
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        for name in ["middle", "department", "twin"] {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap();
        }
        let dir = |name: &str| store.root.join("claude").join(name);
        claude_login(&dir("middle"), "middle@x", "org2");
        claude_login(&dir("department"), "dep@x", "org3");
        // `twin` shares the subscription of `standard`, the account left.
        claude_login(&dir("twin"), "me@x", "org1");
        let window = |label: &str, used: f64| crate::usage::Window {
            label: label.into(),
            used,
            resets_at: None,
        };
        let numbers =
            |names: &[&str], windows: Vec<crate::usage::Window>| crate::usage::AccountUsage {
                tool: "claude".into(),
                name: names[0].into(),
                names: names.iter().map(|n| (*n).to_owned()).collect(),
                default: false,
                plan: None,
                windows,
                note: None,
            };
        let all = vec![
            numbers(&[STANDARD, "twin"], vec![window("week", 88.0)]),
            numbers(&["middle"], vec![window("week", 55.0)]),
            // Two thirds of its five hours gone, its week nearly whole:
            // the week decides, so this is the account to go to. A five
            // hour window that runs out is over in five hours — and were
            // it out already, `used_up` would keep it out of the list.
            numbers(
                &["department"],
                vec![window("5h", 61.0), window("week", 12.0)],
            ),
        ];
        // Without numbers the next in the list wins; with them, the freest
        // — and the window that bound is named for the message.
        assert_eq!(
            store.freest("claude", STANDARD, &[]).unwrap().0.name,
            "middle"
        );
        let (picked, bound) = store.freest("claude", STANDARD, &all).unwrap();
        assert_eq!(picked.name, "department");
        let bound = bound.unwrap();
        assert_eq!((bound.label.as_str(), bound.used), ("week", 12.0));
        // `standard` used up takes `twin` with it — one subscription, one
        // limit. From `middle` only `department` is left to go to, and
        // from `department` only `middle`: nobody is sent to a used up
        // account, and nobody to the account they already run in.
        store
            .mark_used_up(
                &store.find("claude", STANDARD).unwrap(),
                crate::persist::now() + 3600,
            )
            .unwrap();
        let names: Vec<String> = ["middle", "department"]
            .iter()
            .map(|from| store.freest("claude", from, &all).unwrap().0.name)
            .collect();
        assert_eq!(names, ["department", "middle"]);
        // An account the numbers say nothing about comes after one they
        // do: a number beats a guess.
        let only_middle = vec![numbers(&["middle"], vec![window("week", 99.0)])];
        assert_eq!(
            store
                .freest("claude", STANDARD, &only_middle)
                .unwrap()
                .0
                .name,
            "middle"
        );
        // Equal weeks: the five hours break the tie, and only then.
        let tied = vec![
            numbers(&["middle"], vec![window("week", 40.0), window("5h", 70.0)]),
            numbers(
                &["department"],
                vec![window("week", 40.0), window("5h", 10.0)],
            ),
        ];
        assert_eq!(
            store.freest("claude", STANDARD, &tied).unwrap().0.name,
            "department"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Ahead of the limit: a new agent starts in the freest account,
    /// the default on a tie or without numbers; a resting one moves only to
    /// an account the numbers show below the threshold in every window.
    #[test]
    fn ahead_of_the_limit_only_an_account_below_the_threshold_counts() {
        let base = crate::testdir::root().join(format!("imkr-ahead-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        claude_login(&store.home, "me@x", "org1");
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        for name in ["work", "spare"] {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap();
        }
        claude_login(&store.root.join("claude/work"), "work@x", "org2");
        claude_login(&store.root.join("claude/spare"), "spare@x", "org3");
        let numbers = |name: &str, week: f64, hours: f64| crate::usage::AccountUsage {
            tool: "claude".into(),
            name: name.into(),
            names: vec![name.into()],
            default: false,
            plan: None,
            windows: vec![
                crate::usage::Window {
                    label: "week".into(),
                    used: week,
                    resets_at: None,
                },
                crate::usage::Window {
                    label: "5h".into(),
                    used: hours,
                    resets_at: None,
                },
            ],
            note: None,
        };
        let start = |numbers: &[crate::usage::AccountUsage]| {
            store
                .freest_to_start("claude", numbers, None)
                .unwrap()
                .0
                .0
                .name
        };
        // Without numbers, and on a tie, the default as before.
        assert_eq!(start(&[]), STANDARD);
        let tie = [
            numbers(STANDARD, 30.0, 10.0),
            numbers("work", 30.0, 10.0),
            numbers("spare", 30.0, 10.0),
        ];
        assert_eq!(start(&tie), STANDARD);
        let all = [
            numbers(STANDARD, 80.0, 96.0),
            numbers("work", 40.0, 97.0),
            numbers("spare", 60.0, 5.0),
        ];
        // The week alone would start a new agent in `work`…
        assert_eq!(start(&all), "work");
        // …but with the threshold it takes one below it in every window,
        // or says that none was.
        let at = |numbers: &[crate::usage::AccountUsage], at: f64| {
            let ((account, _), below) = store.freest_to_start("claude", numbers, Some(at)).unwrap();
            (account.name, below)
        };
        assert_eq!(at(&all, 95.0), ("spare".to_owned(), true));
        assert_eq!(at(&all, 50.0), ("work".to_owned(), false));
        assert_eq!(at(&[], 95.0), (STANDARD.to_owned(), true));
        // …but moving ahead of the limit wants every window below it:
        // `work`'s five hours are at 97 %, so `spare` it is.
        assert!(crate::usage::reaches(&all[0], 95.0));
        let (to, _) = store.freest_below("claude", STANDARD, &all, 95.0).unwrap();
        assert_eq!(to.name, "spare");
        // Nothing below the threshold: no move. Nor to an account without
        // numbers — that would be a guess.
        assert!(store.freest_below("claude", STANDARD, &all, 50.0).is_none());
        assert!(
            store
                .freest_below("claude", STANDARD, &all[..1], 95.0)
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `~/.claude` logged out by Claude Code (refresh token emptied) while
    /// `.claude.json` still names the address: no second subscription to
    /// `bob`, not a default to start in, and not shown by the address
    /// (otherwise `account add` removes the fresh `bob` for it).
    #[test]
    fn a_spent_login_is_no_subscription() {
        let base = crate::testdir::root().join(format!("imkr-spent-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        claude_login(&store.home, "me@x", "org1");
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        let spent = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0,
            "refreshTokenExpiresAt":4102444800000}}"#;
        std::fs::write(store.usual_dir("claude").join(".credentials.json"), spent).unwrap();
        store
            .add(Account {
                name: "me".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        claude_login(&store.root.join("claude/me"), "me@x", "org1");
        let find = |name: &str| store.find("claude", name).unwrap();

        assert!(store.login_dead(&find(STANDARD)));
        assert!(!store.logged_in(&find(STANDARD)));
        assert!(store.identity(&find(STANDARD)).is_none());
        assert_eq!(shown(&store, &find(STANDARD)), STANDARD);
        assert!(store.same_login(&find("me")).is_none());
        // No default set: the first logged in, not the logged out standard.
        assert_eq!(store.default_of("claude"), "me");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// An account keeps its name whoever is or
    /// was logged in to it, a logged out one stays listed under it, and
    /// `~/.claude` without a login of its own is no account in the list.
    #[test]
    fn every_account_keeps_its_name() {
        let base = crate::testdir::root().join(format!("imkr-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        let spent = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0}}"#;
        let alive = r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":0}}"#;
        claude_login(&store.home, "bob@x", "org1");
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        std::fs::write(store.usual_dir("claude").join(".credentials.json"), spent).unwrap();
        for name in ["alice", "acme"] {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap();
        }
        let dir = |name: &str| store.root.join(format!("claude/{name}"));
        claude_login(&dir("alice"), "alice@x", "org1");
        std::fs::write(dir("alice").join(".credentials.json"), alive).unwrap();
        claude_login(&dir("acme"), "info@y", "org2");
        std::fs::write(dir("acme").join(".credentials.json"), spent).unwrap();
        let names = || -> Vec<String> {
            store
                .listed("claude")
                .iter()
                .map(|a| store.label(a))
                .collect()
        };
        // The spent ~/.claude is no account; acme is listed although
        // logged out, under its name, not as `info`.
        assert_eq!(names(), ["alice", "acme"]);
        assert!(!store.logged_in(&store.find("claude", "acme").unwrap()));
        assert_eq!(
            store
                .last_identity(&store.find("claude", "acme").unwrap())
                .unwrap()
                .shown,
            "info@y"
        );
        // Found by name only; the login only for saying what was meant.
        assert!(store.named("claude", "info").is_none());
        assert_eq!(store.logged_in_as("claude", "info").unwrap().name, "acme");
        // With a login of its own, ~/.claude is listed, as itself.
        std::fs::write(store.usual_dir("claude").join(".credentials.json"), alive).unwrap();
        assert_eq!(names(), ["~/.claude", "alice", "acme"]);

        // Who each is logged in to, for noticing a change under agents.
        let logins: Vec<(String, Option<String>)> = store
            .logins("claude")
            .into_iter()
            .map(|(a, key)| (a.name, key))
            .collect();
        assert_eq!(
            logins,
            [
                (STANDARD.to_owned(), Some("bob@x|org1".to_owned())),
                ("alice".to_owned(), Some("alice@x|org1".to_owned())),
                ("acme".to_owned(), None),
            ]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The standard is a mark on an account, chosen freely, and stays on
    /// it while it is logged out — agents start elsewhere meanwhile, and
    /// lists say so instead of moving the mark.
    #[test]
    fn the_standard_mark_stays_where_it_was_set() {
        let base = crate::testdir::root().join(format!("imkr-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        for name in ["alice", "department"] {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap();
        }
        let dir = |name: &str| store.root.join(format!("claude/{name}"));
        std::fs::write(dir("department").join(".credentials.json"), "{}").unwrap();
        store
            .set_default(&store.find("claude", "alice").unwrap())
            .unwrap();
        assert_eq!(store.default_set("claude").as_deref(), Some("alice"));
        // alice has no login: agents start in department, not in a
        // ~/.claude without one.
        assert_eq!(store.default_of("claude"), "department");
        std::fs::write(dir("alice").join(".credentials.json"), "{}").unwrap();
        assert_eq!(store.default_of("claude"), "alice");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `imkr account rename acme info`: the directory moves and the old
    /// path links to it (agents running with it go on), the default and
    /// the used-up note follow, the old name still finds it, and another
    /// machine's list does not bring the old name back.
    #[test]
    fn an_account_is_renamed_without_stopping_its_agents() {
        let base = crate::testdir::root().join(format!("imkr-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        let acme = store
            .add(Account {
                name: "acme".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        let old_dir = store.root.join("claude/acme");
        std::fs::write(old_dir.join(".credentials.json"), "login").unwrap();
        store.set_default(&acme).unwrap();
        let soon = crate::persist::now() + 3600;
        store.mark_used_up(&acme, soon).unwrap();

        let info = store.rename("claude", "acme", "info").unwrap();
        assert_eq!(info.name, "info");
        let new_dir = store.root.join("claude/info");
        assert_eq!(
            std::fs::read_to_string(new_dir.join(".credentials.json")).unwrap(),
            "login"
        );
        // The old path is a link and still reaches the login.
        assert!(old_dir.symlink_metadata().unwrap().is_symlink());
        assert_eq!(
            std::fs::read_to_string(old_dir.join(".credentials.json")).unwrap(),
            "login"
        );
        assert_eq!(store.default_set("claude").as_deref(), Some("info"));
        assert!(store.used_up_until(&info).is_some());
        assert_eq!(store.find("claude", "acme").unwrap().name, "info");
        assert!(store.rename("claude", "info", "standard").is_err());
        // A list from before the rename adds nothing back.
        let added = store
            .merge_in("[[account]]\nname = \"acme\"\ntool = \"claude\"\n")
            .unwrap();
        assert_eq!(added, Vec::<String>::new());
        assert_eq!(store.load().len(), 1);
        // Removing it takes the link along.
        store.remove("claude", "info").unwrap();
        assert!(old_dir.symlink_metadata().is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn rename_world(name: &str) -> (PathBuf, Store) {
        let base = crate::testdir::root().join(format!("imkr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        let account = store
            .add(Account {
                name: "acme".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        std::fs::write(store.root.join("claude/acme/.credentials.json"), "login").unwrap();
        store.set_default(&account).unwrap();
        let soon = crate::persist::now() + 3600;
        store.mark_used_up(&account, soon).unwrap();
        (base, store)
    }

    /// Back to the name before, again and again: the link there gives way
    /// and the name left gets one; every path and name still lead to it.
    #[test]
    fn an_account_gets_a_name_back_it_had_before() {
        let (base, store) = rename_world("rename-back");
        let dir = |name: &str| store.root.join("claude").join(name);
        let mut from = "acme";
        for to in ["info", "acme", "info", "acme", "third", "acme"] {
            // The link as it was made, or by its whole path.
            if dir(to).symlink_metadata().is_ok() && to == "info" {
                std::fs::remove_file(dir(to)).unwrap();
                std::os::unix::fs::symlink(dir(from), dir(to)).unwrap();
            }
            let now = store.rename("claude", from, to).unwrap();
            assert!(dir(to).symlink_metadata().unwrap().is_dir());
            assert_eq!(std::fs::read_link(dir(from)).unwrap(), Path::new(to));
            for name in [from, to] {
                let login = dir(name).join(".credentials.json");
                assert_eq!(std::fs::read_to_string(login).unwrap(), "login");
                assert_eq!(store.find("claude", name).unwrap().name, to);
            }
            assert_eq!(store.read().default["claude"], to);
            assert!(store.used_up_until(&now).is_some());
            assert_eq!(store.used_up().len(), 1);
            let renamed = store.read().renamed;
            assert!(!renamed.contains_key(&format!("claude:{to}")));
            assert!(renamed.values().all(|target| target == to));
            assert_eq!(store.load().len(), 1);
            from = to;
        }
        // A chain of links: info leads to it, and takes the name again.
        assert_eq!(std::fs::read_link(dir("info")).unwrap(), Path::new("acme"));
        store.rename("claude", "acme", "third").unwrap();
        store.rename("claude", "third", "info").unwrap();
        for name in ["acme", "third", "info"] {
            assert!(dir(name).join(".credentials.json").exists());
        }
        store.remove("claude", "info").unwrap();
        assert_eq!(
            std::fs::read_dir(store.root.join("claude"))
                .unwrap()
                .count(),
            0
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A real directory or file, or an account of that name, is in the
    /// way; nothing changes then.
    #[test]
    fn a_rename_stops_at_a_real_directory_or_an_account() {
        let (base, store) = rename_world("rename-stops");
        let dir = |name: &str| store.root.join("claude").join(name);
        std::fs::create_dir_all(dir("folder")).unwrap();
        std::fs::write(dir("folder/keep"), "mine").unwrap();
        std::fs::write(dir("file"), "mine").unwrap();
        store
            .add(Account {
                name: "other".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        let before = std::fs::read_to_string(store.file()).unwrap();
        for to in ["folder", "file", "other", "acme"] {
            let error = store.rename("claude", "acme", to).unwrap_err().to_string();
            assert!(error.contains("already"), "{error}");
            if matches!(to, "folder" | "file") {
                assert!(error.contains(&dir(to).display().to_string()), "{error}");
            }
            assert!(dir("acme").symlink_metadata().unwrap().is_dir());
            assert_eq!(std::fs::read_to_string(store.file()).unwrap(), before);
        }
        assert_eq!(std::fs::read_to_string(dir("folder/keep")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(dir("file")).unwrap(), "mine");
        // A name remembered for the other agent is not this account's.
        let mut file = store.read();
        file.renamed.insert("codex:old".into(), "acme".into());
        store.write(&file).unwrap();
        store.rename("claude", "acme", "info").unwrap();
        assert_eq!(store.read().renamed["codex:old"], "acme");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Any link gives way, dead or leading elsewhere; what it leads to
    /// stays, and a used-up note of an account that is gone is not taken.
    #[test]
    fn a_rename_takes_the_place_of_any_link() {
        let (base, store) = rename_world("rename-links");
        let dir = |name: &str| store.root.join("claude").join(name);
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep"), "mine").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir("foreign")).unwrap();
        std::os::unix::fs::symlink("nowhere", dir("dead")).unwrap();
        std::os::unix::fs::symlink("self", dir("self")).unwrap();
        let mut from = "acme";
        for to in ["foreign", "dead", "self"] {
            store.rename("claude", from, to).unwrap();
            assert!(dir(to).symlink_metadata().unwrap().is_dir());
            for name in ["acme", from, to] {
                let login = dir(name).join(".credentials.json");
                assert_eq!(std::fs::read_to_string(login).unwrap(), "login");
            }
            from = to;
        }
        assert_eq!(
            std::fs::read_to_string(elsewhere.join("keep")).unwrap(),
            "mine"
        );
        assert!(!elsewhere.join(".credentials.json").exists());
        std::fs::write(
            store.used_up_file(),
            format!("{{\"claude:gone\":{}}}", crate::persist::now() + 3600),
        )
        .unwrap();
        let gone = store.rename("claude", "self", "gone").unwrap();
        assert!(store.used_up_until(&gone).is_none());
        // No directory yet: the link must not become the account's.
        std::fs::remove_dir_all(dir("gone")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir("again")).unwrap();
        store.rename("claude", "gone", "again").unwrap();
        assert!(dir("again").symlink_metadata().is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// An old name of another account can be taken: that account keeps
    /// its directory, and its still older path goes on leading there.
    #[test]
    fn a_rename_takes_an_old_name_of_another_account() {
        let (base, store) = rename_world("rename-other");
        let dir = |name: &str| store.root.join("claude").join(name);
        let login =
            |name: &str| std::fs::read_to_string(dir(name).join(".credentials.json")).unwrap();
        store
            .add(Account {
                name: "first".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        std::fs::write(dir("first").join(".credentials.json"), "other").unwrap();
        store.rename("claude", "first", "second").unwrap();
        store.rename("claude", "second", "third").unwrap();

        store.rename("claude", "acme", "second").unwrap();
        for (name, whose, account) in [
            ("first", "other", "third"),
            ("third", "other", "third"),
            ("second", "login", "second"),
            ("acme", "login", "second"),
        ] {
            assert_eq!(login(name), whose, "{name}");
            assert_eq!(store.find("claude", name).unwrap().name, account);
        }
        assert_eq!(store.default_set("claude").as_deref(), Some("second"));
        // Removing the other leaves this one alone.
        store.remove("claude", "third").unwrap();
        assert_eq!(login("second"), "login");
        assert!(dir("first").symlink_metadata().is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `account add` with a name an account had before makes a new one,
    /// with a directory of its own.
    #[test]
    fn an_old_name_can_be_added_as_a_new_account() {
        let (base, store) = rename_world("rename-add");
        let dir = |name: &str| store.root.join("claude").join(name);
        let login =
            |name: &str| std::fs::read_to_string(dir(name).join(".credentials.json")).unwrap();
        let add = |name: &str| {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap()
        };
        store.rename("claude", "acme", "info").unwrap();
        store.rename("claude", "info", "third").unwrap();
        // acme leads through info; a default and a note by the name.
        std::fs::remove_file(dir("acme")).unwrap();
        std::os::unix::fs::symlink("info", dir("acme")).unwrap();
        let mut file = store.read();
        file.default.insert("claude".into(), "info".into());
        store.write(&file).unwrap();
        let mut used_up = store.used_up();
        used_up.insert("claude:info".into(), crate::persist::now() + 3600);
        std::fs::write(
            store.used_up_file(),
            serde_json::to_string(&used_up).unwrap(),
        )
        .unwrap();

        let info = add("info");
        assert!(dir("info").symlink_metadata().unwrap().is_dir());
        assert!(!store.logged_in(&info));
        assert!(store.used_up_until(&info).is_none());
        assert_eq!(login("third"), "login");
        // The older path still leads to the account it was.
        assert_eq!(login("acme"), "login");
        assert_eq!(store.find("claude", "acme").unwrap().name, "third");
        assert_eq!(store.find("claude", "info").unwrap().name, "info");
        assert!(!store.read().renamed.contains_key("claude:info"));
        assert_eq!(store.default_set("claude").as_deref(), Some("third"));
        // Removing one leaves the other.
        store.remove("claude", "info").unwrap();
        assert_eq!(login("third"), "login");

        // A dead link is cleared, one out of here is kept, and what
        // another machine adds does not move into another account.
        std::os::unix::fs::symlink("nowhere", dir("dead")).unwrap();
        add("dead");
        assert!(dir("dead").symlink_metadata().unwrap().is_dir());
        let own = base.join("own");
        std::fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(&own, dir("chosen")).unwrap();
        add("chosen");
        assert!(dir("chosen").is_symlink());
        std::os::unix::fs::symlink("third", dir("synced")).unwrap();
        store
            .merge_in("[[account]]\nname = \"synced\"\ntool = \"claude\"\n")
            .unwrap();
        assert!(dir("synced").symlink_metadata().unwrap().is_dir());
        assert_eq!(login("third"), "login");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A directory that is itself a link, with the new path leading to the
    /// same place, through it or the other way round.
    #[test]
    fn a_rename_between_two_links_to_one_place_makes_no_loop() {
        for through_new in [true, false] {
            let (base, store) = rename_world(&format!("rename-loop-{through_new}"));
            let dir = |name: &str| store.root.join("claude").join(name);
            let elsewhere = base.join("elsewhere");
            std::fs::rename(dir("acme"), &elsewhere).unwrap();
            let (near, far) = if through_new {
                ("info", "acme")
            } else {
                ("acme", "info")
            };
            std::os::unix::fs::symlink(&elsewhere, dir(near)).unwrap();
            std::os::unix::fs::symlink(near, dir(far)).unwrap();
            store.rename("claude", "acme", "info").unwrap();
            for name in ["acme", "info"] {
                assert!(dir(name).join(".credentials.json").exists());
            }
            let _ = std::fs::remove_dir_all(&base);
        }
    }

    /// Every own Claude account's move into this one is answered
    /// ahead, in Claude Code's own key, and nothing else is touched;
    /// accounts without a login and providers name no side.
    #[test]
    fn moves_between_own_accounts_are_approved_ahead() {
        let base = crate::testdir::root().join(format!("imkr-moves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        let add = |name: &str| {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap()
        };
        let (a, b, empty) = (add("alice"), add("info"), add("leer"));
        let file = |name: &str| store.root.join(format!("claude/{name}/.claude.json"));
        let login = |acc: &str, org: &str| {
            format!(
                r#"{{"oauthAccount":{{"accountUuid":"{acc}","organizationUuid":"{org}"}},"mcpServers":{{"brain":{{}}}}}}"#
            )
        };
        std::fs::write(file("alice"), login("aa", "o1")).unwrap();
        std::fs::write(file("info"), login("bb", "o2")).unwrap();
        std::fs::write(file("leer"), "{}").unwrap();
        std::fs::write(base.join("home/.claude.json"), login("cc", "o3")).unwrap();
        assert!(store.approve_moves(&b).unwrap());
        let config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file("info")).unwrap()).unwrap();
        let approved = config["approvedAccountMoves"].as_object().unwrap();
        assert_eq!(approved["login:aa:o1>login:bb:o2"], true);
        assert_eq!(approved["login:cc:o3>login:bb:o2"], true, "standard too");
        assert_eq!(approved.len(), 2, "no move from itself, none from no login");
        assert!(config["mcpServers"]["brain"].is_object());
        // Again: nothing to write. An account without a login: nothing.
        assert!(!store.approve_moves(&b).unwrap());
        assert!(!store.approve_moves(&empty).unwrap());
        assert!(store.approve_moves(&a).unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// F200: a switch carries the trust in exactly the pane's folder from
    /// the account it comes from, when that one trusts it (also through a
    /// folder above), and touches nothing else.
    #[test]
    fn a_switch_carries_the_trust_in_exactly_this_folder() {
        let base = crate::testdir::root().join(format!("imkr-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        let add = |name: &str| {
            store
                .add(Account {
                    name: name.into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .unwrap()
        };
        let (from, into) = (add("bob"), add("department"));
        let dir = |name: &str| store.root.join(format!("claude/{name}/.claude.json"));
        std::fs::write(
            dir("bob"),
            r#"{"projects":{"/dev":{"hasTrustDialogAccepted":true},"/other":{"hasTrustDialogAccepted":true}}}"#,
        )
        .unwrap();
        std::fs::write(
            dir("department"),
            r#"{"mcpServers":{"brain":{}},"projects":{"/dev/app":{"allowedTools":["x"]}}}"#,
        )
        .unwrap();
        let app = Path::new("/dev/app");
        assert!(store.trusts(&from, app));
        assert!(!store.trusts(&into, app));
        assert!(store.carry_trust(&from, &into, app).unwrap());
        assert!(store.trusts(&into, app));
        let config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir("department")).unwrap()).unwrap();
        // Its own entry kept, nothing else of the source taken along.
        assert_eq!(config["projects"]["/dev/app"]["allowedTools"][0], "x");
        assert!(config["projects"]["/dev"].is_null());
        assert!(config["projects"]["/other"].is_null());
        assert!(config["mcpServers"]["brain"].is_object());
        // Again: nothing to do. Not trusted at the source: nothing written.
        assert!(!store.carry_trust(&from, &into, app).unwrap());
        assert!(
            !store
                .carry_trust(&into, &from, Path::new("/elsewhere"))
                .unwrap()
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// An account stood “used up until 09.11.” for a year: an old line
    /// read after the 9th was taken for the 9th of next year. No limit
    /// resets further ahead than a week.
    #[test]
    fn a_reset_further_ahead_than_a_week_is_no_reset() {
        let base = crate::testdir::root().join(format!("imkr-reset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        let account = Account {
            name: "department".into(),
            tool: "claude".into(),
            ..Account::default()
        };
        let now = crate::persist::now();
        // Written by an older imkr: left out when read.
        std::fs::create_dir_all(&store.root).unwrap();
        std::fs::write(
            store.root.join("used-up.json"),
            format!("{{\"claude:department\":{}}}", now + 340 * 24 * 3600),
        )
        .unwrap();
        assert!(store.used_up_until(&account).is_none());
        // Not written any more either.
        store.mark_used_up(&account, now + 30 * 24 * 3600).unwrap();
        assert!(store.used_up_until(&account).is_none());
        store.mark_used_up(&account, now + 3 * 24 * 3600).unwrap();
        assert!(store.used_up_until(&account).is_some());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn spent_logins_are_told_from_old_keys() {
        let login = |refresh: &str, ends: u64| {
            serde_json::json!({"claudeAiOauth": {
                "accessToken": "a", "refreshToken": refresh, "expiresAt": 0,
                "refreshTokenExpiresAt": ends * 1000}})
        };
        // An old access key alone is no logout: Claude Code renews it.
        assert!(!login_spent(&login("r", 2000), 1000));
        assert!(login_spent(&login("", 2000), 1000));
        assert!(login_spent(&login("r", 1000), 2000));
        // Without an end date the refresh token counts as good.
        assert!(!login_spent(&login("r", 0), 1000));
        assert!(!login_spent(&serde_json::json!("secret"), 1000));
    }

    #[test]
    fn frames_name_providers_and_subscriptions() {
        assert_eq!(provider_name("http://localhost:11434"), "Ollama");
        assert_eq!(provider_name("https://openrouter.ai/api"), "OpenRouter");
        assert_eq!(
            provider_name("https://llm.example.com/v1"),
            "llm.example.com"
        );
        let store = Store {
            root: std::env::temp_dir().join("imkr-shown-none"),
            home: std::env::temp_dir().join("imkr-shown-none"),
        };
        let local = Account {
            name: "local".into(),
            tool: "claude".into(),
            url: Some("http://localhost:11434".into()),
            model: Some("qwen3-coder".into()),
            ..Account::default()
        };
        assert_eq!(shown(&store, &local), "Ollama · qwen3-coder");
        // Not logged in (no login files): the account's name.
        let privat = Account {
            name: "privat".into(),
            tool: "claude".into(),
            ..Account::default()
        };
        assert_eq!(shown(&store, &privat), "privat");
    }

    /// A real case: `standard` is bob's login, alice is the one
    /// the user means to start in.
    #[test]
    fn a_default_account_and_names_by_subscription() {
        let base = crate::testdir::root().join(format!("imkr-default-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        claude_login(&store.home, "bob@x", "o1");
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        store
            .add(Account {
                name: "work".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        claude_login(&store.root.join("claude/work"), "alice@x", "o2");

        assert_eq!(store.default_of("claude"), STANDARD);
        // By name only: the login is said, not taken.
        assert!(store.named("claude", "bob").is_none());
        assert_eq!(store.logged_in_as("claude", "alice").unwrap().name, "work");
        store
            .set_default(&store.find("claude", "work").unwrap())
            .unwrap();
        assert_eq!(store.default_of("claude"), "work");
        assert_eq!(store.default_of("codex"), STANDARD);
        // Gone with its account.
        store.remove("claude", "work").unwrap();
        assert_eq!(store.default_of("claude"), STANDARD);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Another machine's list adds what is missing, logins stay out, and a
    /// default not logged in here does not count yet.
    #[test]
    fn lists_from_another_machine_are_joined() {
        let base = crate::testdir::root().join(format!("imkr-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        store
            .add(Account {
                name: "mine".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        let there = r#"
default = { claude = "work" }

[[account]]
name = "work"
tool = "claude"

[[account]]
name = "mine"
tool = "claude"

[[account]]
name = "local"
tool = "claude"
url = "http://localhost:11434"
model = "qwen3-coder"
"#;
        // `standard` here is logged in as `me@…`: an account `me` from there
        // is that same subscription and stays out.
        claude_login(&store.home, "me@x", "o0");
        let there = format!("{there}\n[[account]]\nname = \"me\"\ntool = \"claude\"\n");
        let added = store.merge_in(&there).unwrap();
        assert_eq!(added, vec!["claude:work", "claude:local"]);
        // A list here that cannot be read is not written over (#2067), by
        // nothing that changes it (#2077).
        let kept = std::fs::read(store.list_file()).unwrap();
        for broken in [&b"[[account]]\nname = \"\xff\"\n"[..], b"[[account]\n"] {
            std::fs::write(store.list_file(), broken).unwrap();
            assert!(store.check().is_err());
            assert!(store.merge_in(&there).is_err());
            let work = Account {
                name: "work".into(),
                tool: "claude".into(),
                ..Account::default()
            };
            assert!(store.set_default(&work).is_err());
            assert!(store.rename("claude", "work", "other").is_err());
            assert!(store.remove("claude", "work").is_err());
            assert!(store.save(&[]).is_err());
            assert!(store.add(work).is_err());
            assert_eq!(std::fs::read(store.list_file()).unwrap(), broken);
        }
        std::fs::write(store.list_file(), kept).unwrap();
        let names: Vec<String> = store.load().into_iter().map(|a| a.name).collect();
        assert_eq!(names, vec!["mine", "work", "local"]);
        let work = store.find("claude", "work").unwrap();
        assert!(store.dir_of(&work).unwrap().is_dir());
        assert!(!store.logged_in(&work));
        // Not logged in here: new shells stay in standard for now.
        assert_eq!(store.default_of("claude"), STANDARD);
        claude_login(&store.root.join("claude/work"), "w@x", "o");
        assert_eq!(store.default_of("claude"), "work");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn codex_logins_are_read_from_the_id_token() {
        let base = crate::testdir::root().join(format!("imkr-codex-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        let usual = store.usual_dir("codex");
        std::fs::create_dir_all(&usual).unwrap();
        // {"email":"me@x","https://api.openai.com/auth":{"chatgpt_account_id":"a1"}}
        let claims = "eyJlbWFpbCI6Im1lQHgiLCJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9hY2NvdW50X2lkIjoiYTEifX0";
        std::fs::write(
            usual.join("auth.json"),
            format!(r#"{{"tokens":{{"id_token":"x.{claims}.y"}}}}"#),
        )
        .unwrap();
        let standard = store.find("codex", STANDARD).unwrap();
        assert_eq!(store.identity(&standard).unwrap().shown, "me@x");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn accounts_share_all_but_their_login() {
        let base = crate::testdir::root().join(format!("imkr-accounts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        let usual = store.usual_dir("claude");
        std::fs::create_dir_all(usual.join("projects")).unwrap();
        std::fs::write(usual.join("settings.json"), "{}").unwrap();
        std::fs::write(usual.join(".credentials.json"), "secret").unwrap();
        std::fs::write(
            base.join("home/.claude.json"),
            r#"{"oauthAccount":{"emailAddress":"a@b"},"userID":"x","mcpServers":{"brain":{}},"projects":{"/p":{}},"cachedStatsigGates":{}}"#,
        )
        .unwrap();
        let account = store
            .add(Account {
                name: "privat".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        let dir = store.dir_of(&account).unwrap();
        assert!(dir.join("projects").is_symlink());
        assert!(dir.join("settings.json").is_symlink());
        assert!(!dir.join(".credentials.json").exists());
        let own: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(".claude.json")).unwrap())
                .unwrap();
        assert!(own.get("oauthAccount").is_none() && own.get("userID").is_none());
        assert!(own.get("cachedStatsigGates").is_none());
        assert!(own["mcpServers"].get("brain").is_some());
        assert!(own["projects"].get("/p").is_some());
        assert!(!store.logged_in(&account));
        assert_eq!(
            store.env(&account),
            [("CLAUDE_CONFIG_DIR", dir.to_string_lossy().into_owned())]
        );
        // A provider: address and key, no Anthropic key besides.
        let router = store
            .add(Account {
                name: "router".into(),
                tool: "claude".into(),
                url: Some("https://openrouter.ai/api".into()),
                token: Some("sk-or-1".into()),
                model: Some("qwen/qwen3-coder".into()),
            })
            .unwrap();
        let env = store.env(&router);
        assert!(env.contains(&("ANTHROPIC_AUTH_TOKEN", "sk-or-1".into())));
        assert!(env.contains(&("ANTHROPIC_API_KEY", String::new())));
        assert!(env.contains(&("ANTHROPIC_BASE_URL", "https://openrouter.ai/api".into())));
        // In order, standard first; the file keeps the key to itself.
        let names: Vec<String> = store
            .of_tool("claude")
            .into_iter()
            .map(|a| a.name)
            .collect();
        assert_eq!(names, ["standard", "privat", "router"]);
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store.file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(
            store
                .add(Account {
                    name: "privat".into(),
                    tool: "claude".into(),
                    ..Account::default()
                })
                .is_err()
        );
        // Falling back skips what is used up and what has no login.
        std::fs::write(dir.join(".credentials.json"), "x").unwrap();
        assert_eq!(
            store.freest("claude", "standard", &[]).unwrap().0.name,
            "privat"
        );
        store
            .mark_used_up(&account, crate::persist::now() + 3600)
            .unwrap();
        assert_eq!(
            store.freest("claude", "standard", &[]).unwrap().0.name,
            "router"
        );
        assert_eq!(
            store.freest("claude", "router", &[]).unwrap().0.name,
            "standard"
        );
        assert!(store.used_up_until(&account).is_some());
        store.remove("claude", "privat").unwrap();
        // What the agents say when an account is used up.
        let now = 1_791_900_000;
        assert!(used_up_in("> fix the tests\n  ⎿ All good.\n", now).is_none());
        let until = used_up_in(
            "5-hour limit reached ∙ resets 7pm\n/upgrade to increase",
            now,
        )
        .unwrap();
        assert!(until > now && until <= now + 24 * 3600);
        assert!(
            used_up_in(
                "Claude usage limit reached. Your limit will reset at 3:30 pm.",
                now
            )
            .is_some()
        );
        assert_eq!(
            used_up_in("■ You've hit your usage limit. Try again later.", now),
            Some(now + 5 * 3600)
        );
        assert!(!dir.exists());
        assert!(usual.join("projects").is_dir(), "the shared stays");
        assert!(usual.join(".credentials.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
    /// The wording Claude Code shows today. An agent stood in front of
    /// exactly these two lines and did not move to the free account,
    /// because this is the one gate to the automatic way
    /// (`App::check_used_up`, the only caller) — and it
    /// knew only “weekly limit *reached*”, never “*hit your* weekly limit”.
    /// `agent::FAILURES` matches the same screen on the substring “weekly
    /// limit”, so the agent did show ✗ limit reached: the display saw it,
    /// the switch did not.
    #[test]
    fn the_wording_claude_code_shows_today_counts_as_used_up() {
        let now = 1_791_900_000;
        let seen = "You've hit your weekly limit · resets Nov 5, 4am (Europe/Berlin)\n\
                    /usage-credits to finish what you're working on.\n";
        assert!(
            used_up_in(seen, now).is_some(),
            "the screen that stopped the bee must count as used up"
        );
        // Wordings taken from what the agents were seen to print: the
        // line above, and the two that `used_up_in` already knew.
        for seen in [
            "Claude usage limit reached. Your limit will reset at 3:30 pm.",
            "5-hour limit reached ∙ resets 7pm",
            "■ You've hit your usage limit. Try again later.",
        ] {
            assert!(used_up_in(seen, now).is_some(), "not seen: {seen}");
        }
        // Constructed, not observed: the rule is meant to hold for the
        // whole family “hit your <what> limit”, so a reworded limit does
        // not fall out of the automatic way again. Named as made up, so
        // nobody reads them as evidence of what Claude Code prints.
        for made_up in ["You've hit your 5-hour limit", "hit your opus weekly limit"] {
            assert!(used_up_in(made_up, now).is_some(), "not seen: {made_up}");
        }
        // And nothing that merely talks about limits.
        for quiet in [
            "> raise the rate limit in the config",
            "  ⎿ Updated weekly limit docs",
        ] {
            assert!(used_up_in(quiet, now).is_none(), "wrongly seen: {quiet}");
        }
    }

    /// The guard in front of the SIGTERM: a switch of account restarts
    /// the agent, so without a saved conversation it dies for nothing.
    /// That is how an agent was lost once (“No conversation found with
    /// session ID”).
    #[test]
    fn a_conversation_that_was_never_saved_is_seen_as_missing() {
        let base = crate::testdir::root().join(format!("imkr-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let store = Store {
            root: base.join("state/accounts"),
            home: base.join("home"),
        };
        claude_login(&store.home, "me@x", "org1");
        std::fs::create_dir_all(store.usual_dir("claude")).unwrap();
        store
            .add(Account {
                name: "other".into(),
                tool: "claude".into(),
                ..Account::default()
            })
            .unwrap();
        // Nowhere to look yet: nothing is claimed either way.
        assert_eq!(
            store.conversation("claude", Some("3b15b173")),
            Conversation::Unknown,
            "without a projects directory nothing can be told"
        );
        // The shared directory exists, the conversation does not: this is
        // the fresh session whose restart would end it.
        let shared = store.usual_dir("claude").join("projects/-home-me-work");
        std::fs::create_dir_all(&shared).unwrap();
        assert_eq!(
            store.conversation("claude", Some("3b15b173")),
            Conversation::Missing,
            "a session id with nothing saved must not be restarted"
        );
        // An empty file is not a conversation either.
        std::fs::write(shared.join("3b15b173.jsonl"), "").unwrap();
        assert_eq!(
            store.conversation("claude", Some("3b15b173")),
            Conversation::Missing
        );
        // Saved: the switch may carry it over.
        std::fs::write(shared.join("3b15b173.jsonl"), "{\"type\":\"user\"}\n").unwrap();
        assert_eq!(
            store.conversation("claude", Some("3b15b173")),
            Conversation::Found
        );
        // Found through another account too — `projects` is one shared
        // directory, which is why a switch can keep the conversation.
        let linked = store.root.join("claude/other/projects");
        std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(store.usual_dir("claude").join("projects"), &linked).unwrap();
        assert_eq!(
            store.conversation("claude", Some("3b15b173")),
            Conversation::Found
        );
        // No id at all means `--continue`, which takes whatever is
        // newest: nothing to check, so nothing is refused.
        assert_eq!(store.conversation("claude", None), Conversation::Unknown);
        assert_eq!(
            store.conversation("claude", Some("")),
            Conversation::Unknown
        );
        // Another agent keeps its conversations elsewhere.
        assert_eq!(
            store.conversation("codex", Some("3b15b173")),
            Conversation::Unknown
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A restart that fails anyway must be seen, not stay quiet: the
    /// keeper switched seven sessions and could not tell what had
    /// happened to them.
    #[test]
    fn a_resume_that_found_nothing_is_recognised_on_the_screen() {
        assert!(resume_failed(
            "imkr account run claude:department -- claude --resume 3b15b173-\n             No conversation found with session ID"
        ));
        assert!(resume_failed("Error: no conversation to resume"));
        assert!(!resume_failed(
            "fake claude running in account: free\ncarrying on with the work"
        ));
    }

    /// A multi-byte character where the search window ends. Slicing a
    /// `str` by bytes panics on a character boundary, and this runs in
    /// the server's tick for every agent's screen — a panic there takes
    /// the whole multiplexer with it.
    #[test]
    fn a_reset_line_with_wide_characters_does_not_panic() {
        let now = 1_793_701_200;
        for pad in 0..40 {
            let text = format!("resets{}∙ nov 5, 4am", " ".repeat(pad));
            let _ = used_up_in(&format!("you've hit your weekly limit {text}"), now);
            let _ = used_up_in(&format!("weekly limit reached {text}"), now);
        }
        // And the real line, which carries “·” and “∙”.
        assert!(
            used_up_in(
                "You've hit your weekly limit · resets Nov 5, 4am (Europe/Berlin)",
                now
            )
            .is_some()
        );
    }

    /// A reset that names a date, not just a time: “resets Nov 5, 4am”.
    /// The digit right behind “resets” is the *day* there, and reading it
    /// as the hour puts the account back in the pool a day early — so the
    /// fallback would move an agent onto an account that is still full.
    #[test]
    fn a_reset_with_a_date_is_not_read_as_an_hour() {
        // 2026-11-03 11:20:00 +01:00
        let now = 1_793_701_200;
        let until = used_up_in(
            "You've hit your weekly limit · resets Nov 5, 4am (Europe/Berlin)",
            now,
        )
        .expect("seen as used up");
        // Nov 5, 4am local is a bit over 40 hours away; a day earlier
        // (reading the 5 as 5am) would be under 20.
        let hours = (until - now) / 3600;
        assert!(
            (36..=48).contains(&hours),
            "resets in {hours}h, expected Nov 5 4am (~41h)"
        );
    }
}
