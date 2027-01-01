//! Settings shared between machines (`imkr settings sync`): the config
//! without what belongs to one machine, session templates, saved layouts
//! and the user's own plugins. Against the state both had after the last
//! sync (the base), what one side changed goes to the other: the config
//! setting by setting, the other files whole. What both changed: the
//! config keeps this machine's value, a file the newer one. Without a
//! base, only missing config keys travel; differing values stay as conflicts.
//! Files keep the newer one. The file replaced is backed up first.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Config keys of one machine: they never travel, and the ones there stay.
pub const LOCAL_KEYS: &[&str] = &[
    "name",
    "hosts",
    "remote",
    "remote_listen",
    "remote_tls_listen",
    "remote_plain_page",
    "transcribe",
    "computer_use",
    "computer_use_monitor",
    "revive_at_boot",
];

/// The only config keys a paired machine may bring by itself
/// (`leave_commands`): how imkr looks and what its keys do. Not one that runs
/// a command, picks a program or an account, names an address, or says what
/// goes to whom: it would act here later, in the user's name. A new key stays
/// out until it stands here.
const GATED_KEYS: &[&str] = &[
    "bars",
    "images",
    "marks_on_alt",
    "nerd_font",
    "new_agent_in",
    "notes_at",
    "own_window_per_client",
    "renumber_windows",
    "session_banner",
    "session_banner_at",
    "sessions_on_start",
    "shared_borders",
    "sidebar",
    "spacing",
    "theme",
    "which_key",
];

/// The config, as an item's path, whatever the file is called here.
const CONFIG: &str = "config.toml";
const LAYOUTS: &str = "layouts.json";
/// The list of accounts (`account::Store`), kept in the state folder, not
/// the config's: names, order, default and providers, never a login. Both
/// sides get the accounts of both (`Store::merge_in`).
const ACCOUNTS: &str = "accounts.toml";

/// One settings file: its path relative to the config's folder, when it
/// last changed (seconds since the epoch) and its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub path: String,
    pub modified: u64,
    pub text: String,
}

/// Which way a file goes in a sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// From the other machine to this one.
    Pull,
    /// From this machine to the other one.
    Push,
}

/// A file to copy, and why. `text` is set for the config: the merged
/// settings to write instead of either side's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub path: String,
    pub way: Way,
    pub why: String,
    pub text: Option<String>,
}

/// The settings files here, as `imkr settings export` sends them. An error
/// if one is there but cannot be read: left out, it would pass for one the
/// user does not have, and a sync acts on that (#2067).
///
/// A config or layouts that is a link into the user's dotfiles comes only
/// with `links`: an imkr up to 0.21.228 leaves its own such file out, and
/// with one from here it would write over it.
pub fn collect(links: bool) -> Result<Vec<Item>> {
    let config = crate::config::path()?;
    let dir = config.parent().context("the config has no folder")?;
    let mut items = collect_in(dir, &config, links)?;
    if let Ok(store) = crate::account::Store::here() {
        items.extend(read_item(ACCOUNTS, &store.list_file())?);
    }
    check(&items)?;
    Ok(items)
}

/// Takes those of this machine's files out of `local` that an older imkr may
/// have there and not say so (`remote`): a config that is a link or cannot be
/// read. Taken for missing, it was written over.
pub fn leave_unsaid(local: &mut Vec<Item>, remote: &[Item]) -> Vec<String> {
    let unsaid = |item: &Item| {
        [CONFIG, LAYOUTS, ACCOUNTS].contains(&&*item.path)
            && !remote.iter().any(|there| there.path == item.path)
    };
    let left = local.extract_if(.., |item| unsaid(item));
    left.map(|item| item.path).collect()
}

/// Whether the config and the account list among `items` are TOML: what is
/// not would be taken for one without any setting.
pub fn check(items: &[Item]) -> Result<()> {
    for item in items
        .iter()
        .filter(|i| [CONFIG, ACCOUNTS].contains(&&*i.path))
    {
        parse(&item.path, &item.text)?;
    }
    Ok(())
}

/// The TOML in `text`, the file `path`. The error names the line, without
/// quoting it: an account list holds keys.
fn parse(path: &str, text: &str) -> Result<toml::Table> {
    text.parse().map_err(|e: toml::de::Error| {
        let line = e
            .span()
            .and_then(|span| text.get(..span.start))
            .map_or(1, |before| before.matches('\n').count() + 1);
        anyhow::anyhow!("{path}, line {line}: {}", e.message().trim())
    })
}

/// `found`, or `None` for a file that is not there. Any other reason not
/// to have it is an error naming `file`.
fn if_there<T>(found: std::io::Result<T>, file: &Path) -> Result<Option<T>> {
    match found {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        found => found
            .map(Some)
            .with_context(|| format!("could not read {}", file.display())),
    }
}

/// The settings file `file` as the item `path`, `None` if there is none.
fn read_item(path: &str, file: &Path) -> Result<Option<Item>> {
    let Some(meta) = if_there(fs::metadata(file), file)? else {
        return Ok(None);
    };
    let Some(text) = if_there(fs::read_to_string(file), file)? else {
        return Ok(None);
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Ok(Some(Item {
        path: path.to_owned(),
        modified,
        text,
    }))
}

fn collect_in(dir: &Path, config: &Path, links: bool) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    for (path, file) in [(CONFIG, config), (LAYOUTS, &dir.join(LAYOUTS))] {
        let meta = if_there(fs::symlink_metadata(file), file)?;
        if links || meta.is_some_and(|m| m.is_file()) {
            items.extend(read_item(path, file)?);
        }
    }
    for folder in ["templates", "plugins"] {
        let folder_here = dir.join(folder);
        let Some(entries) = if_there(fs::read_dir(&folder_here), &folder_here)? else {
            continue;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| allowed(&format!("{folder}/{name}")))
            .collect();
        names.sort();
        for name in names {
            let file = folder_here.join(&name);
            // Links are plugins from a source (`imkr plugin add`), which
            // every machine installs for itself.
            let meta = if_there(fs::symlink_metadata(&file), &file)?;
            if meta.is_some_and(|m| m.is_file()) {
                items.extend(read_item(&format!("{folder}/{name}"), &file)?);
            }
        }
    }
    Ok(items)
}

/// Whether an item may be written here: only the files a sync is about,
/// never a path out of the config's folder.
pub fn allowed(path: &str) -> bool {
    if path == CONFIG || path == LAYOUTS || path == ACCOUNTS {
        return true;
    }
    let Some((folder, name)) = path.split_once('/') else {
        return false;
    };
    #[expect(
        clippy::case_sensitive_file_extension_comparisons,
        reason = "imkr writes these names itself, in lower case"
    )]
    let toml = name.ends_with(".toml");
    matches!(folder, "templates" | "plugins")
        && toml
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && name != ".toml"
}

/// Refuses an item that is no settings file, before its path is used.
fn refuse_others(item: &Item) -> Result<()> {
    if !allowed(&item.path) {
        bail!("refusing to write {}: not a settings file", item.path);
    }
    Ok(())
}

/// What to copy between here (`local`) and another machine (`remote`),
/// given their state after the last sync (`base`, `None` before the
/// first). Also returns unresolved config keys and files both changed
/// to the same age, left alone. A file with nothing in it counts as missing:
/// imkr writes none, and it would empty the other machine's too (#2093).
pub fn plan(local: &[Item], remote: &[Item], base: Option<&[Item]>) -> (Vec<Step>, Vec<String>) {
    let find = |items: &[Item], path: &str| items.iter().find(|i| i.path == path).cloned();
    let mut paths: Vec<&str> = local
        .iter()
        .chain(remote)
        .map(|i| i.path.as_str())
        .collect();
    paths.sort_unstable();
    paths.dedup();
    let mut steps = Vec::new();
    let mut undecided = Vec::new();
    for path in paths {
        let filled = |item: &Item| !item.text.trim().is_empty();
        let (here, there) = (
            find(local, path).filter(filled),
            find(remote, path).filter(filled),
        );
        let was = base.and_then(|b| find(b, path));
        if path == CONFIG {
            let (config, conflicts) =
                config_steps(here.as_ref(), there.as_ref(), was.as_ref(), base.is_some());
            steps.extend(config);
            undecided.extend(conflicts);
            continue;
        }
        let step = |way, why: &str| Step {
            path: path.to_owned(),
            way,
            why: why.to_owned(),
            text: None,
        };
        // Accounts are joined, not replaced: each side takes what it lacks.
        // The lists may differ for good (a machine leaves out the account
        // its own login is already), so only what is new goes: ours when it
        // changed since the last sync, theirs when it has accounts we lack.
        if path == ACCOUNTS
            && let (Some(here), Some(there)) = (&here, &there)
        {
            let (mine, theirs) = (account_names(&here.text), account_names(&there.text));
            let changed_here = was.as_ref().is_none_or(|w| w.text != here.text);
            if changed_here && !mine.is_subset(&theirs) {
                steps.push(step(Way::Push, "accounts new here"));
            }
            if !theirs.is_subset(&mine) {
                steps.push(step(Way::Pull, "accounts new there"));
            }
            continue;
        }
        match (here, there) {
            (Some(_), None) => steps.push(step(Way::Push, "only here")),
            (None, Some(_)) => steps.push(step(Way::Pull, "only there")),
            (Some(here), Some(there)) => {
                if here.text == there.text {
                    continue;
                }
                match was.map(|w| w.text) {
                    Some(w) if w == here.text => steps.push(step(Way::Pull, "changed there")),
                    Some(w) if w == there.text => steps.push(step(Way::Push, "changed here")),
                    _ => match here.modified.cmp(&there.modified) {
                        std::cmp::Ordering::Greater => steps.push(step(Way::Push, "newer here")),
                        std::cmp::Ordering::Less => steps.push(step(Way::Pull, "newer there")),
                        std::cmp::Ordering::Equal => undecided.push(path.to_owned()),
                    },
                }
            }
            (None, None) => {}
        }
    }
    (steps, undecided)
}

/// The accounts a list names, as `tool:name`.
fn account_names(text: &str) -> std::collections::BTreeSet<String> {
    let table: toml::Table = text.parse().unwrap_or_default();
    table
        .get("account")
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some(format!(
                "{}:{}",
                a.get("tool")?.as_str()?,
                a.get("name")?.as_str()?
            ))
        })
        .collect()
}

/// The shared settings of a config: without this machine's own keys.
fn shared_table(item: Option<&Item>) -> toml::Table {
    let mut table: toml::Table = item.and_then(|i| i.text.parse().ok()).unwrap_or_default();
    for key in LOCAL_KEYS {
        table.remove(*key);
    }
    table
}

/// The config, setting by setting: what one side changed since `was`
/// wins; what both changed keeps this machine's value. Without a base, or
/// with no config at all on one side, only missing keys travel and existing
/// differences are reported as conflicts: a file that is gone, or has nothing
/// in it, is not every setting taken out. Nor is one begun anew since: what it
/// does not say counts as it was.
fn config_steps(
    here: Option<&Item>,
    there: Option<&Item>,
    was: Option<&Item>,
    synced: bool,
) -> (Vec<Step>, Vec<String>) {
    // A write cut off halfway leaves an empty file, and it emptied the other
    // machine's too (#2093).
    let says_something = |item: &&Item| item.text.parse().is_ok_and(|t: toml::Table| !t.is_empty());
    let (here, there) = (here.filter(says_something), there.filter(says_something));
    let (mine, theirs, base) = (shared_table(here), shared_table(there), shared_table(was));
    let anew = [here, there].map(|item| item.is_some_and(|i| crate::config::begun_anew(&i.text)));
    if !synced || here.is_none() || there.is_none() {
        let why = match (here, there) {
            (None, _) => "only there",
            (_, None) => "only here",
            _ => "first sync, missing keys only",
        };
        let mut for_here = mine.clone();
        let mut for_there = theirs.clone();
        let mut conflicts = Vec::new();
        for (key, value) in &mine {
            match theirs.get(key) {
                None => {
                    for_there.insert(key.clone(), value.clone());
                }
                Some(other) if value != other => {
                    conflicts.push(format!(
                        "config.toml: {key} (conflict; existing values kept)"
                    ));
                }
                _ => {}
            }
        }
        for (key, value) in &theirs {
            for_here.entry(key.clone()).or_insert_with(|| value.clone());
        }
        let mut steps = Vec::new();
        for (way, merged, original, anew) in [
            (Way::Pull, for_here, &mine, anew[0]),
            (Way::Push, for_there, &theirs, anew[1]),
        ] {
            if &merged != original || anew {
                steps.push(Step {
                    path: CONFIG.to_owned(),
                    way,
                    why: why.into(),
                    text: Some(toml::to_string(&merged).unwrap_or_default()),
                });
            }
        }
        return (steps, conflicts);
    }
    let as_it_was = |table: &toml::Table, anew: bool| {
        let mut full = if anew {
            base.clone()
        } else {
            toml::Table::new()
        };
        full.extend(table.clone());
        full
    };
    let (from_here, from_there) = (as_it_was(&mine, anew[0]), as_it_was(&theirs, anew[1]));
    let mut merged = from_here.clone();
    let mut taken = Vec::new();
    let mut kept = Vec::new();
    let mut keys: Vec<&String> = from_here.keys().chain(from_there.keys()).collect();
    keys.sort_unstable();
    keys.dedup();
    for key in keys {
        let (m, t, b) = (from_here.get(key), from_there.get(key), base.get(key));
        if m == t {
            continue;
        }
        if m == b {
            match t {
                Some(value) => merged.insert(key.clone(), value.clone()),
                None => merged.remove(key),
            };
            taken.push(key.clone());
        } else {
            kept.push(key.clone());
        }
    }
    let text = toml::to_string(&merged).unwrap_or_default();
    let mut steps = Vec::new();
    // One begun anew is always written: it is a whole one again from here on.
    let why = |anew: bool, changed: &str, keys: &[String]| {
        let mut why = Vec::new();
        if anew {
            why.push("begun anew, the rest comes back".to_owned());
        }
        if !keys.is_empty() {
            why.push(format!("{changed}: {}", keys.join(", ")));
        }
        why.join("; ")
    };
    if merged != mine || anew[0] {
        steps.push(Step {
            path: CONFIG.to_owned(),
            way: Way::Pull,
            why: why(anew[0], "changed there", &taken),
            text: Some(text.clone()),
        });
    }
    if merged != theirs || anew[1] {
        steps.push(Step {
            path: CONFIG.to_owned(),
            way: Way::Push,
            why: why(anew[1], "changed here", &kept),
            text: Some(text),
        });
    }
    (steps, Vec::new())
}

/// Takes out of `items` what a paired machine may not bring by itself, see
/// `Store::without_providers`. Returns the accounts left out.
pub fn leave_providers(items: &mut [Item]) -> Result<Vec<String>> {
    let mut left_out = Vec::new();
    for item in items.iter_mut().filter(|i| i.path == ACCOUNTS) {
        let (text, without) = crate::account::Store::here()?.without_providers(&item.text)?;
        item.text = text;
        left_out.extend(without);
    }
    Ok(left_out)
}

/// Takes out of `items` what a paired machine may not bring by itself: of the
/// config only `GATED_KEYS` come, the others stay as they are here, and
/// plugins and templates with commands do not come. Returns what was left out,
/// only what differs from here.
pub fn leave_commands(items: &mut Vec<Item>) -> Result<Vec<String>> {
    let config = crate::config::path()?;
    let dir = config.parent().context("the config has no folder")?;
    leave_commands_in(dir, &config, items)
}

fn leave_commands_in(dir: &Path, config: &Path, items: &mut Vec<Item>) -> Result<Vec<String>> {
    let mut left_out = Vec::new();
    let mut kept = Vec::new();
    for mut item in std::mem::take(items) {
        refuse_others(&item)?;
        if item.path == CONFIG {
            let here = if_there(fs::read_to_string(config), config)?.unwrap_or_default();
            let (text, without) = only_gated_keys(&here, &item.text)?;
            item.text = text;
            left_out.extend(without);
        } else if runs_commands(&item) {
            let file = dir.join(&item.path);
            if if_there(fs::read_to_string(&file), &file)?.as_ref() != Some(&item.text) {
                left_out.push(item.path);
            }
            continue;
        }
        kept.push(item);
    }
    *items = kept;
    Ok(left_out)
}

/// The config `here` with the `GATED_KEYS` of the one `there`, and the other
/// keys that differ. Not a machine's own: they never travel.
fn only_gated_keys(here: &str, there: &str) -> Result<(String, Vec<String>)> {
    let theirs: toml::Table = there.parse().context("the config from there is not TOML")?;
    let mine = parse("the config here", here)?;
    let comes = |key: &str| GATED_KEYS.contains(&key);
    let mut merged = mine.clone();
    merged.retain(|key, _| !comes(key));
    merged.extend(theirs.clone().into_iter().filter(|(key, _)| comes(key)));
    let mut left_out: Vec<String> = mine
        .keys()
        .chain(theirs.keys())
        .filter(|key| !comes(key) && !LOCAL_KEYS.contains(&key.as_str()))
        .filter(|key| mine.get(*key) != theirs.get(*key))
        .cloned()
        .collect();
    left_out.sort_unstable();
    left_out.dedup();
    Ok((toml::to_string(&merged)?, left_out))
}

/// Whether the settings file `item` runs commands once it is here: a plugin,
/// or a template that starts something. One that cannot be read counts.
fn runs_commands(item: &Item) -> bool {
    if item.path.starts_with("plugins/") {
        return true;
    }
    item.path.starts_with("templates/")
        && toml::from_str::<crate::template::Template>(&item.text).map_or(true, |template| {
            template
                .windows
                .iter()
                .any(|w| w.command.is_some() || w.panes.iter().any(|p| p.command.is_some()))
        })
}

/// Writes `items` here, each after a backup of the file it replaces, and
/// keeps their age. The config keeps this machine's own keys, and stays as it
/// is if nothing else changes. Returns the paths written.
pub fn apply(items: &[Item]) -> Result<Vec<String>> {
    let config = crate::config::path()?;
    let dir = config.parent().context("the config has no folder")?;
    let (accounts, files): (Vec<Item>, Vec<Item>) =
        items.iter().cloned().partition(|i| i.path == ACCOUNTS);
    let mut written = apply_in(dir, &config, &files)?;
    for item in accounts {
        let added = crate::account::Store::here()?.merge_in(&item.text)?;
        if !added.is_empty() {
            written.push(format!("{ACCOUNTS} (+{})", added.join(", ")));
        }
    }
    Ok(written)
}

fn apply_in(dir: &Path, config: &Path, items: &[Item]) -> Result<Vec<String>> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let backup = dir.join(".sync-backup").join(stamp.to_string());
    // Every text first: one that cannot be made leaves all files alone.
    let mut ready = Vec::new();
    for item in items {
        refuse_others(item)?;
        let target = if item.path == CONFIG {
            config.to_path_buf()
        } else {
            dir.join(&item.path)
        };
        let text = if item.path == CONFIG {
            let here = if_there(fs::read_to_string(&target), &target)?.unwrap_or_default();
            let merged = merge_config(&here, &item.text)?;
            crate::config::Config::parse(&merged).with_context(|| {
                format!("the config from there does not load here: {}", item.path)
            })?;
            // The same settings, written anew, would lose the comments.
            if parse("the config here", &here)? == parse("the config", &merged)? {
                continue;
            }
            merged
        } else {
            item.text.clone()
        };
        ready.push((item, target, text));
    }
    let mut written = Vec::new();
    for (item, target, text) in ready {
        if target.exists() {
            let copy = backup.join(&item.path);
            if let Some(parent) = copy.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&target, &copy)
                .with_context(|| format!("could not back up {}", target.display()))?;
        }
        crate::config::replace(&target, &text)?;
        let when = UNIX_EPOCH + Duration::from_secs(item.modified);
        if let Ok(file) = fs::File::options().write(true).open(&target) {
            let _ = file.set_modified(when);
        }
        written.push(item.path.clone());
    }
    Ok(written)
}

/// The config from there with this machine's own keys from `here`.
fn merge_config(here: &str, there: &str) -> Result<String> {
    let mut table: toml::Table = there.parse().context("the config from there is not TOML")?;
    let mine = parse("the config here", here)?;
    for key in LOCAL_KEYS {
        table.remove(*key);
        if let Some(value) = mine.get(*key) {
            table.insert((*key).to_owned(), value.clone());
        }
    }
    Ok(toml::to_string(&table)?)
}

/// The files that `steps` move the given way, from `items`; the config as
/// merged.
pub fn picked(items: &[Item], steps: &[Step], way: Way) -> Vec<Item> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    steps
        .iter()
        .filter(|s| s.way == way)
        .filter_map(|s| match &s.text {
            Some(text) => Some(Item {
                path: s.path.clone(),
                modified: now,
                text: text.clone(),
            }),
            None => items.iter().find(|i| i.path == s.path).cloned(),
        })
        .collect()
}

/// The state both had after the last sync with `host`, kept here.
pub fn base(host: &str) -> Option<Vec<Item>> {
    let text = fs::read_to_string(base_file(host).ok()?).ok()?;
    serde_json::from_str(&text).ok()
}

/// What both have of `here` and `there`; where they differ, what both had
/// before (`was`). Remembered as the state after a sync in which the other
/// machine left something out: taken for shared, its old value would come
/// back here next time as if changed there.
pub fn agreed(here: Vec<Item>, there: &[Item], was: &[Item]) -> Vec<Item> {
    let find = |items: &[Item], path: &str| items.iter().find(|i| i.path == path).cloned();
    here.into_iter()
        .filter_map(|mut item| {
            let (theirs, before) = (find(there, &item.path), find(was, &item.path));
            if item.path == CONFIG {
                let (mine, theirs, before) = (
                    shared_table(Some(&item)),
                    shared_table(theirs.as_ref()),
                    shared_table(before.as_ref()),
                );
                let mut both = toml::Table::new();
                for key in mine.keys().chain(theirs.keys()).chain(before.keys()) {
                    let value = if mine.get(key) == theirs.get(key) {
                        mine.get(key)
                    } else {
                        before.get(key)
                    };
                    if let Some(value) = value {
                        both.insert(key.clone(), value.clone());
                    }
                }
                item.text = toml::to_string(&both).unwrap_or_default();
                return Some(item);
            }
            // The lists of accounts may differ for good, see `plan`.
            if item.path == ACCOUNTS || theirs.is_some_and(|t| t.text == item.text) {
                return Some(item);
            }
            before
        })
        .collect()
}

/// Remembers `items` as the state after a sync with `host`.
pub fn remember_base(host: &str, items: &[Item]) -> Result<()> {
    let file = base_file(host)?;
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    // It holds the account list, with providers' keys: the owner's only.
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&file)?
        .write_all(serde_json::to_string(items)?.as_bytes())?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn base_file(host: &str) -> Result<std::path::PathBuf> {
    let config = crate::config::path()?;
    let dir = config.parent().context("the config has no folder")?;
    let name: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.@".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    Ok(dir.join(".sync-base").join(format!("{name}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new setting does not come from a paired machine by itself. Whoever
    /// adds one says here that it stays out, or why not in `GATED_KEYS`.
    #[test]
    fn every_setting_is_known_to_come_through_the_gate_or_not() {
        let stays_out = [
            "account_fallback",
            "account_switch_at",
            "agent_commands",
            "brain_inbox",
            "checkpoints",
            "commands",
            "default_agent",
            "extra_agents",
            "hooks",
            "keeper_digest_after",
            "keeper_pings_in_chat",
            "keeper_reports_in_chat",
            "keeper_waiting_after",
            "notifications",
            "plugin_catalogs",
            "push",
            "question_phrases",
            "resume",
            "resume_commands",
            "revive_sessions",
            "tell_keeper",
            "tmux_shim",
            "worktree",
        ];
        let source = include_str!("config.rs");
        let config = source.split("pub struct Config {").nth(1).unwrap();
        let mut fields: Vec<&str> = config
            .split("\n}")
            .next()
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("    pub ")?.split(':').next())
            .filter(|field| *field != "unread")
            .collect();
        fields.sort_unstable();
        let mut known = [GATED_KEYS, LOCAL_KEYS, &stays_out].concat();
        known.sort_unstable();
        assert_eq!(fields, known);

        // Each is taken or left as its list says, one not known here as well.
        for key in fields
            .into_iter()
            .chain(["from_a_newer_imkr", "web_listen"])
        {
            let there = format!("{key} = \"theirs\"\n");
            let here = format!("{key} = \"mine\"\n");
            let (comes, local) = (GATED_KEYS.contains(&key), LOCAL_KEYS.contains(&key));
            let named = if comes || local { vec![] } else { vec![key] };
            let (merged, left_out) = only_gated_keys(&here, &there).unwrap();
            assert_eq!(merged.contains("theirs"), comes, "{key}: {merged}");
            assert_eq!(left_out, named);
            let (merged, left_out) = only_gated_keys("", &there).unwrap();
            assert_eq!(merged.contains("theirs"), comes, "{key}: {merged}");
            assert_eq!(left_out, named);
        }
    }

    /// Whether agents may drive this screen is each machine's own answer:
    /// a `computer_use = "on"` on a machine nobody sits at must never
    /// turn itself on over on the laptop.
    #[test]
    fn computer_use_stays_on_its_machine() {
        assert!(LOCAL_KEYS.contains(&"computer_use"));
        let item = |text: &str, modified| Item {
            path: CONFIG.into(),
            modified,
            text: text.into(),
        };
        let here = item("computer_use = \"off\"\nnerd_font = true\n", 1);
        let there = item("computer_use = \"on\"\nnerd_font = false\n", 9);
        // There is newer, so its `nerd_font` comes over — but not its
        // permission, and ours does not go either way.
        let (steps, _) = plan(
            std::slice::from_ref(&here),
            std::slice::from_ref(&there),
            None,
        );
        for step in &steps {
            assert!(
                !step
                    .text
                    .as_deref()
                    .unwrap_or_default()
                    .contains("computer_use"),
                "a sync carried the permission: {step:?}"
            );
        }
        let merged = merge_config(&here.text, &there.text).unwrap();
        assert!(merged.contains("computer_use = \"off\""), "{merged}");
        // And the other way round: what we hold does not land there.
        let theirs = merge_config(&there.text, &here.text).unwrap();
        assert!(theirs.contains("computer_use = \"on\""), "{theirs}");
    }

    /// Bringing sessions back at boot is for the machine nobody sits at:
    /// turned on on workstation, it must not install a unit on every
    /// laptop the settings sync reaches.
    #[test]
    fn revive_at_boot_stays_on_its_machine() {
        let item = |text: &str, modified| Item {
            path: CONFIG.into(),
            modified,
            text: text.into(),
        };
        let here = item("revive_at_boot = false\n", 1);
        let there = item("revive_at_boot = true\n", 9);
        let merged = merge_config(&here.text, &there.text).unwrap();
        assert!(merged.contains("revive_at_boot = false"), "{merged}");
        let (steps, _) = plan(
            std::slice::from_ref(&here),
            std::slice::from_ref(&there),
            None,
        );
        assert!(
            steps.iter().all(|s| !s
                .text
                .as_deref()
                .unwrap_or_default()
                .contains("revive_at_boot")),
            "{steps:?}"
        );
    }

    /// Account lists are joined: differing, they go both ways, and the
    /// other machine's newer list never replaces this one's.
    #[test]
    fn account_lists_go_both_ways() {
        let item = |text: &str, modified| Item {
            path: ACCOUNTS.into(),
            modified,
            text: text.into(),
        };
        let list = |names: &[&str]| {
            use std::fmt::Write as _;
            names.iter().fold(String::new(), |mut toml, n| {
                let _ = write!(toml, "[[account]]\nname = \"{n}\"\ntool = \"claude\"\n");
                toml
            })
        };
        let ways = |steps: Vec<Step>| steps.iter().map(|s| s.way).collect::<Vec<_>>();
        let (a, b) = (list(&["work"]), list(&["play"]));
        let (steps, undecided) = plan(&[item(&a, 1)], &[item(&b, 9)], None);
        assert!(undecided.is_empty(), "{undecided:?}");
        assert_eq!(ways(steps), vec![Way::Push, Way::Pull]);
        let got = plan(&[item(&a, 1)], &[item(&a, 9)], None).0;
        assert!(got.is_empty(), "{got:?}");
        // There leaves `work` out for good (its own login): once synced,
        // nothing goes again until here changes.
        let (both, other) = (list(&["work", "play"]), list(&["play"]));
        let base = [item(&both, 1)];
        let got = plan(&[item(&both, 1)], &[item(&other, 9)], Some(&base)).0;
        assert!(got.is_empty(), "{got:?}");
        let more = list(&["work", "play", "new"]);
        assert_eq!(
            ways(plan(&[item(&more, 2)], &[item(&other, 9)], Some(&base)).0),
            vec![Way::Push]
        );
        assert!(allowed(ACCOUNTS));
    }

    fn item(path: &str, modified: u64, text: &str) -> Item {
        Item {
            path: path.into(),
            modified,
            text: text.into(),
        }
    }

    fn paths(steps: &[Step]) -> Vec<(&str, Way)> {
        steps.iter().map(|s| (s.path.as_str(), s.way)).collect()
    }

    #[test]
    fn files_follow_the_side_that_changed_them() {
        let base = [
            item("templates/a.toml", 1, "old"),
            item("templates/b.toml", 1, "old"),
        ];
        let here = [
            item("templates/a.toml", 1, "old"),
            item("templates/b.toml", 5, "mine"),
            item("plugins/p.toml", 9, "p"),
        ];
        let there = [
            item("templates/a.toml", 3, "theirs"),
            item("templates/b.toml", 9, "old"),
            item("layouts.json", 3, "{}"),
        ];
        let (steps, undecided) = plan(&here, &there, Some(&base));
        assert!(undecided.is_empty(), "{undecided:?}");
        // b is newer there, but only here was it changed.
        assert_eq!(
            paths(&steps),
            [
                ("layouts.json", Way::Pull),
                ("plugins/p.toml", Way::Push),
                ("templates/a.toml", Way::Pull),
                ("templates/b.toml", Way::Push),
            ]
        );
    }

    #[test]
    fn config_merges_setting_by_setting() {
        let base = [item("config.toml", 1, "a = 1\nb = 1\nc = 1\n")];
        let here = [item(
            "config.toml",
            1,
            "a = 2\nb = 1\nc = 1\nname = \"desk\"\n",
        )];
        let there = [item(
            "config.toml",
            9,
            "a = 1\nb = 3\nc = 1\nname = \"srv\"\n",
        )];
        let (steps, _) = plan(&here, &there, Some(&base));
        assert_eq!(
            paths(&steps),
            [("config.toml", Way::Pull), ("config.toml", Way::Push)]
        );
        let merged: toml::Table = steps[0].text.as_deref().unwrap().parse().unwrap();
        assert_eq!(merged["a"].as_integer(), Some(2));
        assert_eq!(merged["b"].as_integer(), Some(3));
        assert!(merged.get("name").is_none());
    }

    #[test]
    fn first_sync_preserves_existing_values() {
        let here = [item(
            "config.toml",
            1,
            "catalogs = [\"x\"]\nname = \"desk\"\n",
        )];
        let there = [item("config.toml", 9, "catalogs = []\nname = \"srv\"\n")];
        let (steps, conflicts) = plan(&here, &there, None);
        assert!(steps.is_empty(), "{steps:?}");
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts[0].contains("catalogs"));
    }

    #[test]
    fn first_sync_fills_both_sides_without_touching_conflicts() {
        let here = [item(CONFIG, 1, "a = 1\nb = 2\n")];
        let there = [item(CONFIG, 2, "a = 9\nc = 3\n")];
        let (steps, conflicts) = plan(&here, &there, None);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(paths(&steps), [(CONFIG, Way::Pull), (CONFIG, Way::Push)]);
        let tables: Vec<toml::Table> = steps
            .iter()
            .map(|s| s.text.as_ref().unwrap().parse().unwrap())
            .collect();
        assert_eq!(tables[0]["a"].as_integer(), Some(1));
        assert_eq!(tables[1]["a"].as_integer(), Some(9));
        for table in &tables {
            assert_eq!(table["b"].as_integer(), Some(2));
            assert_eq!(table["c"].as_integer(), Some(3));
        }
        // No baseline is recorded while conflicts remain. A repeat must
        // report the same conflict, even after the safe copies succeeded.
        let next_here = [item(CONFIG, 3, steps[0].text.as_ref().unwrap())];
        let next_there = [item(CONFIG, 3, steps[1].text.as_ref().unwrap())];
        let (next, still) = plan(&next_here, &next_there, None);
        assert!(next.is_empty(), "{next:?}");
        assert_eq!(still, conflicts);
    }

    #[test]
    fn first_sync_copies_a_wholly_missing_config_both_ways() {
        let config = [item(CONFIG, 1, "theme = \"dark\"\n")];
        assert_eq!(paths(&plan(&config, &[], None).0), [(CONFIG, Way::Push)]);
        assert_eq!(paths(&plan(&[], &config, None).0), [(CONFIG, Way::Pull)]);
    }

    #[test]
    fn merged_config_keeps_this_machines_keys() {
        let merged = merge_config(
            "name = \"desk\"\nhosts = [\"server\"]\ntheme = \"old\"\n",
            "name = \"server\"\nremote = true\ntheme = \"new\"\n",
        )
        .unwrap();
        let table: toml::Table = merged.parse().unwrap();
        assert_eq!(table["name"].as_str(), Some("desk"));
        assert_eq!(table["theme"].as_str(), Some("new"));
        assert!(table.get("remote").is_none());
        assert_eq!(table["hosts"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn only_settings_files_are_written() {
        assert!(allowed("config.toml"));
        assert!(allowed("templates/coding.toml"));
        assert!(allowed("plugins/deploy.toml"));
        assert!(!allowed("../.bashrc"));
        assert!(!allowed("templates/../../x.toml"));
        assert!(!allowed("plugins/.sources/x.toml"));
        assert!(!allowed("plugins/.hidden.toml"));
        assert!(!allowed("templates/notes.txt"));
        assert!(!allowed("/etc/passwd"));
    }

    #[test]
    fn apply_backs_up_and_keeps_age() {
        let root = crate::testdir::root().join(format!("imkr-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("templates")).unwrap();
        let config = root.join("config.toml");
        fs::write(&config, "name = \"desk\"\ntheme = \"old\"\n").unwrap();
        fs::write(root.join("templates/a.toml"), "old").unwrap();
        let written = apply_in(
            &root,
            &config,
            &[
                item(
                    "config.toml",
                    1_000_000,
                    "name = \"server\"\ntheme = \"new\"\n",
                ),
                item("templates/a.toml", 2_000_000, "new"),
            ],
        )
        .unwrap();
        assert_eq!(written.len(), 2);
        let now = fs::read_to_string(&config).unwrap();
        assert!(now.contains("desk") && now.contains("new"), "{now}");
        assert_eq!(
            fs::read_to_string(root.join("templates/a.toml")).unwrap(),
            "new"
        );
        let age = fs::metadata(root.join("templates/a.toml"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(age, UNIX_EPOCH + Duration::from_secs(2_000_000));
        let backups: Vec<_> = fs::read_dir(root.join(".sync-backup")).unwrap().collect();
        assert_eq!(backups.len(), 1);
        let collected = collect_in(&root, &config, true).unwrap();
        assert_eq!(collected.len(), 2);
        let _ = fs::remove_dir_all(&root);
    }

    /// A folder of its own for a config and what belongs to it.
    fn folder(name: &str) -> std::path::PathBuf {
        let root = crate::testdir::root().join(format!("imkr-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("templates")).unwrap();
        root
    }

    /// #2067: left out of what is compared, such a file passed for one the
    /// user had emptied, and the sync emptied the other machine's.
    #[test]
    fn a_file_that_cannot_be_read_stops_the_sync() {
        let root = folder("settings-unreadable");
        let config = root.join("config.toml");
        assert_eq!(collect_in(&root, &config, true).unwrap(), []);
        fs::write(&config, "theme = \"a\"\n").unwrap();
        for file in ["config.toml", "layouts.json", "templates/a.toml"] {
            let file = root.join(file);
            let before = fs::read(&file).ok();
            fs::write(&file, b"theme = \"\xff\"\n").unwrap();
            let why = format!("{:#}", collect_in(&root, &config, true).unwrap_err());
            assert!(why.contains(&file.display().to_string()), "{why}");
            match before {
                Some(text) => fs::write(&file, text).unwrap(),
                None => fs::remove_file(&file).unwrap(),
            }
        }
        // A config kept among the dotfiles is the config all the same.
        let kept = root.join("dotfiles.toml");
        fs::rename(&config, &kept).unwrap();
        std::os::unix::fs::symlink(&kept, &config).unwrap();
        assert_eq!(collect_in(&root, &config, true).unwrap().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_config_that_is_not_toml_stops_the_sync() {
        let broken = "theme = \"a\"\nkey = = \"hunter2\"\n";
        for path in [CONFIG, ACCOUNTS] {
            let why = check(&[item(path, 1, broken)]).unwrap_err().to_string();
            assert!(why.starts_with(&format!("{path}, line 2: ")), "{why}");
            assert!(!why.contains("hunter2"), "{why}");
        }
        // Copied as they are, not read.
        check(&[item("templates/a.toml", 1, broken), item(LAYOUTS, 1, "{")]).unwrap();
    }

    #[test]
    fn a_config_here_that_cannot_be_read_is_not_written_over() {
        let root = folder("settings-kept");
        let config = root.join("config.toml");
        let theirs = [
            item("templates/a.toml", 9, "new"),
            item(CONFIG, 9, "theme = \"new\"\n"),
        ];
        for text in [&b"name = \"\xff\"\n"[..], b"name = = \"desk\"\n"] {
            fs::write(&config, text).unwrap();
            assert!(apply_in(&root, &config, &theirs).is_err());
            assert_eq!(fs::read(&config).unwrap(), text);
            assert!(!root.join("templates/a.toml").exists());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_config_gone_on_one_side_comes_back_from_the_other() {
        let config = [item(CONFIG, 1, "theme = \"dark\"\nname = \"desk\"\n")];
        for (here, there, way) in [
            (&config[..], &[][..], Way::Push),
            (&[][..], &config[..], Way::Pull),
        ] {
            let (steps, undecided) = plan(here, there, Some(&config));
            assert!(undecided.is_empty(), "{undecided:?}");
            assert_eq!(paths(&steps), [(CONFIG, way)]);
            assert_eq!(steps[0].text.as_deref(), Some("theme = \"dark\"\n"));
        }
    }

    #[test]
    fn an_empty_file_empties_no_other_one() {
        for path in [LAYOUTS, "templates/a.toml", "plugins/b.toml"] {
            let full = [item(path, 1, "{\"a\": 1}\n")];
            for nothing in ["", "\n"] {
                let empty = [item(path, 9, nothing)];
                for base in [None, Some(&full[..])] {
                    let (steps, _) = plan(&full, &empty, base);
                    assert_eq!(paths(&steps), [(path, Way::Push)], "{base:?}");
                    let (steps, _) = plan(&empty, &full, base);
                    assert_eq!(paths(&steps), [(path, Way::Pull)], "{base:?}");
                }
                assert_eq!(plan(&empty, &empty, Some(&full)), (vec![], vec![]));
            }
            // The last layout taken out by imkr leaves a file that says so.
            let none = [item(path, 9, "{}\n")];
            let (steps, _) = plan(&none, &full, Some(&full));
            assert_eq!(paths(&steps), [(path, Way::Push)]);
        }
    }

    /// #2093: one setting saved over an emptied config took all the others out
    /// on the other machine.
    #[test]
    fn a_config_begun_anew_gets_the_rest_back() {
        let was = "nerd_font = true\nscroll = 3\ntheme = \"dark\"\n";
        let base = [item(CONFIG, 1, was)];
        let anew = "# Begun anew by imkr: what is not set here was not taken out, a settings \
                    sync brings it back.\nscroll = 5\n";
        let anew = [item(CONFIG, 9, anew)];
        // Meanwhile the other one took out one setting and changed one.
        let other = [item(CONFIG, 5, "scroll = 3\ntheme = \"light\"\n")];
        let whole = Some("scroll = 5\ntheme = \"light\"\n");
        for (here, there) in [(&anew, &other), (&other, &anew)] {
            let (steps, undecided) = plan(here, there, Some(&base));
            assert!(undecided.is_empty(), "{undecided:?}");
            assert_eq!(paths(&steps), [(CONFIG, Way::Pull), (CONFIG, Way::Push)]);
            assert!(
                steps.iter().all(|s| s.text.as_deref() == whole),
                "{steps:?}"
            );
        }
        // Without one to go by, as in any first sync; it is whole afterwards
        // also if nothing was missing.
        for (there, base) in [
            (&other[..], None),
            (&[item(CONFIG, 5, "scroll = 5\n")], None),
        ] {
            let (steps, _) = plan(&anew, there, base);
            assert_eq!(steps[0].way, Way::Pull);
        }
        // Nothing missing: still written once, or what is taken out of it
        // later would come back with every sync.
        let same = [item(CONFIG, 5, "scroll = 5\n")];
        let (steps, _) = plan(&anew, &same, Some(&same));
        assert_eq!(paths(&steps), [(CONFIG, Way::Pull)]);
        let (steps, _) = plan(&same, &anew, Some(&same));
        assert_eq!(paths(&steps), [(CONFIG, Way::Push)]);
        // Both begun anew: as they were.
        let (steps, _) = plan(&anew, &anew, Some(&base));
        let both = Some("nerd_font = true\nscroll = 5\ntheme = \"dark\"\n");
        assert_eq!(steps.len(), 2);
        assert!(steps.iter().all(|s| s.text.as_deref() == both), "{steps:?}");
    }

    /// #2093: as if every setting had been taken out there, the sync took
    /// them out here too.
    #[test]
    fn an_empty_config_empties_no_other_one() {
        let config = [item(CONFIG, 1, "theme = \"dark\"\nname = \"desk\"\n")];
        for nothing in ["", "\n# only a note\n"] {
            let empty = [item(CONFIG, 9, nothing)];
            for (here, there, way) in [
                (&config[..], &empty[..], Way::Push),
                (&empty[..], &config[..], Way::Pull),
            ] {
                let (steps, undecided) = plan(here, there, Some(&config));
                assert!(undecided.is_empty(), "{undecided:?}");
                assert_eq!(paths(&steps), [(CONFIG, way)]);
                assert_eq!(steps[0].text.as_deref(), Some("theme = \"dark\"\n"));
            }
            assert_eq!(plan(&empty, &empty, Some(&config)), (vec![], vec![]));
        }
        // One setting taken out among others still is.
        let fewer = [item(CONFIG, 9, "name = \"desk\"\n")];
        let (steps, _) = plan(&fewer, &config, Some(&config));
        assert_eq!(paths(&steps), [(CONFIG, Way::Push)]);
        assert_eq!(steps[0].text.as_deref(), Some(""));
    }
}
