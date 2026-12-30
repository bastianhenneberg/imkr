//! `imkr plugins` and `imkr plugin`.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

use crate::client;
use crate::protocol::{self, Request};

use super::{ask, wait_for_enter};

/// Prints a row with words from plugin files, a catalog or a repository.
fn say(row: &str) {
    println!("{}", crate::plain::visible(row));
}

/// `imkr plugins`: the plugins and what is wrong with broken files.
#[expect(
    clippy::unnecessary_wraps,
    reason = "main.rs runs every subcommand as one that can fail"
)]
pub fn plugins() -> Result<()> {
    let (plugins, broken) = crate::plugin::load();
    let dir = crate::plugin::dir();
    if let Some(dir) = &dir {
        say(&format!("plugins in {}", dir.display()));
    }
    if plugins.is_empty() && broken.is_empty() {
        println!("none yet");
    }
    let sources = dir.as_deref().map_or_default(plugin_sources);
    for plugin in &plugins {
        let key = plugin.key.map_or_default(|k| format!("^B p {k}"));
        let from = sources
            .get(&plugin.name)
            .map_or_default(|s| format!("  (from {s})"));
        say(&format!(
            "  {:<16} {:<10} {}{from}",
            plugin.name, key, plugin.command
        ));
    }
    for file in &broken {
        say(&format!("  {:<16} broken: {}", file.name, file.problem));
    }
    Ok(())
}

/// Which source (`imkr plugin add`) each linked plugin file comes from.
fn plugin_sources(dir: &Path) -> HashMap<String, String> {
    let mut from = HashMap::new();
    for source in crate::plugin::load_sources(dir) {
        let root = source.root(dir);
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if std::fs::read_link(&path).is_ok_and(|t| t.starts_with(&root))
                && let Some(name) = path.file_stem()
            {
                from.insert(name.to_string_lossy().into_owned(), source.name.clone());
            }
        }
    }
    from
}

/// `imkr plugin add SOURCE [--yes]`, `update [NAME]`, `rm NAME`: plugins
/// from a git repository or a directory, see `plugin::Source`.
pub fn plugin(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: imkr plugin [ls] | search [WORD] | market | add SOURCE|NAME [--yes] \
                         | update [NAME] [--yes] | rm NAME";
    let dir = crate::plugin::dir().context("no config directory")?;
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let args: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| *a != "--yes" && *a != "-y")
        .collect();
    let mut sources = crate::plugin::load_sources(&dir);
    match args.as_slice() {
        ["search"] | ["search", _] => {
            let word = args.get(1).map(|w| w.to_lowercase());
            let offers = catalog_offers(&dir)?;
            let shown: Vec<_> = offers
                .iter()
                .filter(|o| {
                    word.as_ref().is_none_or(|w| {
                        o.entry.name.to_lowercase().contains(w)
                            || o.entry.description.to_lowercase().contains(w)
                    })
                })
                .collect();
            if shown.is_empty() {
                println!("nothing found");
            }
            print_offers(&shown, &sources);
            Ok(())
        }
        ["market"] => market(&dir),
        ["add", given] => add(&dir, &mut sources, given, yes),
        ["update"] | ["update", _] => {
            let only = args.get(1).copied();
            if let Some(only) = only
                && !sources.iter().any(|s| s.name == only)
            {
                bail!("no plugin source {only}, see `imkr plugin`");
            }
            if sources.is_empty() {
                println!("no plugins added with `imkr plugin add`");
            }
            for source in sources.iter().filter(|s| only.is_none_or(|o| o == s.name)) {
                let root = source.root(&dir);
                if source.git && !update_clone(source, &root, yes)? {
                    continue;
                }
                let linked = crate::plugin::link_source(&dir, &root)?;
                say(&format!("{}:", source.name));
                report_linked(&linked);
            }
            reload_plugins();
            Ok(())
        }
        ["rm", name] => {
            let Some(at) = sources.iter().position(|s| s.name == *name) else {
                bail!("no plugin source {name}, see `imkr plugin`");
            };
            let source = sources.remove(at);
            let root = source.root(&dir);
            let removed = crate::plugin::unlink_source(&dir, &root)?;
            if source.git {
                std::fs::remove_dir_all(source.clone_dir(&dir)).ok();
            }
            crate::plugin::save_sources(&dir, &sources)?;
            say(&format!("removed {}: {}", source.name, removed.join(", ")));
            reload_plugins();
            Ok(())
        }
        _ => bail!(USAGE),
    }
}

/// `imkr plugin add SOURCE|NAME [--yes]`: shows what the plugins of a
/// source run and adds them, asked or with `--yes`.
fn add(dir: &Path, sources: &mut Vec<crate::plugin::Source>, given: &str, yes: bool) -> Result<()> {
    let source = resolve_plugin(dir, given)?;
    let name = source.name.clone();
    if sources.iter().any(|s| s.name == name) {
        bail!("{name} is added already: `imkr plugin update {name}`");
    }
    let git = source.git;
    let root = source.root(dir);
    let clone_dir = source.clone_dir(dir);
    if git {
        let clone = crate::plugin::git()
            .args(["clone", "--quiet", "--depth", "1", "--", &source.from])
            .arg(&clone_dir)
            .status()
            .context("git is needed to add plugins from a repository")?;
        if !clone.success() {
            bail!("could not clone {}", source.from);
        }
    }
    let (found, skipped) = crate::plugin::read_source(&root);
    for (name, problem) in &skipped {
        say(&format!("not a plugin: {name}: {problem}"));
    }
    if found.is_empty() {
        if git {
            let _ = std::fs::remove_dir_all(&clone_dir);
        }
        bail!("{given} has no plugin files (*.toml in plugins/ or at its top)");
    }
    say(&format!("{} brings, to run on this machine:", source.name));
    for (plugin, _) in &found {
        for line in crate::plugin::describe(plugin) {
            say(&format!("  {line}"));
        }
    }
    if !yes && !ask("Add these plugins?")? {
        if git {
            let _ = std::fs::remove_dir_all(&clone_dir);
        }
        bail!("not added");
    }
    let linked = crate::plugin::link_source(dir, &root)?;
    report_linked(&linked);
    sources.push(source);
    crate::plugin::save_sources(dir, sources)?;
    reload_plugins();
    Ok(())
}

/// A plugin a catalog offers, with what `imkr plugin add` is given for it.
struct Offer {
    entry: crate::plugin::CatalogEntry,
    catalog: String,
    source: String,
}

/// What the catalogs of the settings offer, each brought up to date.
fn catalog_offers(dir: &Path) -> Result<Vec<Offer>> {
    let catalogs = crate::config::Config::load().0.plugin_catalogs;
    if catalogs.is_empty() {
        bail!(
            "no plugin catalogs: add them to the settings, e.g.\n  \
             plugin_catalogs = [\"owner/imkr-plugins\"]"
        );
    }
    let mut offers = Vec::new();
    for given in &catalogs {
        let fetched = crate::plugin::fetch_catalog(dir, given, true).and_then(|(catalog, root)| {
            Ok((crate::plugin::catalog_entries(&root)?, catalog, root))
        });
        match fetched {
            Ok((entries, catalog, root)) => {
                for entry in entries {
                    let source = crate::plugin::entry_source(&entry, &catalog, &root);
                    offers.push(Offer {
                        entry,
                        catalog: catalog.name.clone(),
                        source,
                    });
                }
            }
            Err(e) => eprintln!("{given}: {}", crate::plain::visible(&format!("{e:#}"))),
        }
    }
    Ok(offers)
}

fn print_offers(offers: &[&Offer], sources: &[crate::plugin::Source]) {
    let width = offers.iter().map(|o| o.entry.name.len()).max().unwrap_or(0);
    for (i, offer) in offers.iter().enumerate() {
        let added = if sources.iter().any(|s| s.name == offer.entry.name) {
            " ✓ added"
        } else {
            ""
        };
        say(&format!(
            "{:>3}  {:<width$}  {}{added}  ({})",
            i + 1,
            offer.entry.name,
            offer.entry.description,
            offer.catalog
        ));
    }
}

/// What `imkr plugin add` was given: a source, or the name of a plugin in
/// a catalog, which then keeps that name.
fn resolve_plugin(dir: &Path, given: &str) -> Result<crate::plugin::Source> {
    let plain = !given.contains('/') && !given.contains(':') && !Path::new(given).exists();
    if !plain {
        return crate::plugin::parse_source(given).map_err(|e| anyhow!(e));
    }
    let offers = catalog_offers(dir)?;
    let offer = offers
        .into_iter()
        .find(|o| o.entry.name == given)
        .with_context(|| format!("no plugin {given} in the catalogs, see `imkr plugin search`"))?;
    let mut source = crate::plugin::parse_source(&offer.source).map_err(|e| anyhow!(e))?;
    source.name = offer.entry.name;
    Ok(source)
}

/// `imkr plugin market`: the catalogs' plugins to pick from and add, one
/// after the other, for `Ctrl+B p +`.
fn market(dir: &Path) -> Result<()> {
    loop {
        let offers = match catalog_offers(dir) {
            Ok(offers) => offers,
            Err(e) => {
                println!("{}", crate::plain::lines(&format!("{e:#}")));
                wait_for_enter();
                return Ok(());
            }
        };
        let sources = crate::plugin::load_sources(dir);
        println!("Plugin marketplace\n");
        if offers.is_empty() {
            println!("The catalogs offer no plugins.");
        }
        print_offers(&offers.iter().collect::<Vec<_>>(), &sources);
        print!("\nAdd which (number or name, Enter to close)? ");
        std::io::stdout().flush()?;
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim();
        if line.is_empty() {
            return Ok(());
        }
        let name = match line.parse::<usize>() {
            Ok(n) if (1..=offers.len()).contains(&n) => offers[n - 1].entry.name.clone(),
            _ => line.to_owned(),
        };
        println!();
        if let Err(e) = plugin(&["add".to_owned(), name]) {
            println!("{}", crate::plain::lines(&format!("{e:#}")));
        }
        println!();
    }
}

/// Fetches a source's repository and, if it changed, shows what its
/// plugins run now and takes it on asking. Whether there is something new.
fn update_clone(source: &crate::plugin::Source, root: &Path, yes: bool) -> Result<bool> {
    let git = |args: &[&str]| {
        crate::plugin::git()
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .context("git is needed to update plugins")
    };
    if !git(&["fetch", "--quiet", "--depth", "1", "origin"])?
        .status
        .success()
    {
        say(&format!("{}: could not fetch {}", source.name, source.from));
        return Ok(false);
    }
    let head = git(&["rev-parse", "HEAD"])?.stdout;
    let fetched = git(&["rev-parse", "FETCH_HEAD"])?.stdout;
    if head == fetched {
        say(&format!("{}: up to date", source.name));
        return Ok(false);
    }
    // What the new version runs, read without checking it out yet.
    let tree = git(&["ls-tree", "-r", "--name-only", "FETCH_HEAD"])?.stdout;
    let tree = String::from_utf8_lossy(&tree).into_owned();
    let in_plugins = tree
        .lines()
        .any(|f| f.starts_with("plugins/") && is_toml(f));
    say(&format!(
        "{} has a new version; its plugins run:",
        source.name
    ));
    for file in tree.lines().filter(|f| {
        is_toml(f)
            && if in_plugins {
                f.starts_with("plugins/") && f.matches('/').count() == 1
            } else {
                !f.contains('/')
            }
    }) {
        // `./`: relative to the plugins' directory, not the repository's top.
        let text = git(&["show", &format!("FETCH_HEAD:./{file}")])?.stdout;
        let Ok(plugin) = toml::from_str::<crate::plugin::Plugin>(&String::from_utf8_lossy(&text))
        else {
            continue;
        };
        let name = Path::new(file).file_stem().unwrap_or_default();
        let plugin = crate::plugin::Plugin {
            name: name.to_string_lossy().into_owned(),
            ..plugin
        };
        for line in crate::plugin::describe(&plugin) {
            say(&format!("  {line}"));
        }
    }
    if !yes && !ask(&format!("Update {}?", crate::plain::visible(&source.name)))? {
        return Ok(false);
    }
    if !git(&["reset", "--quiet", "--hard", "FETCH_HEAD"])?
        .status
        .success()
    {
        bail!("could not update {}", source.name);
    }
    Ok(true)
}

fn report_linked(linked: &crate::plugin::Linked) {
    for (plugin, _) in &linked.plugins {
        let key = plugin.key.map_or_default(|k| format!(" (Ctrl+B p {k})"));
        let missing = if plugin.installed() {
            ""
        } else {
            ", but its program is missing here"
        };
        say(&format!("  plugin {}{key}{missing}", plugin.name));
    }
    for name in &linked.taken {
        say(&format!(
            "  {name}: left out, a plugin of that name is there already"
        ));
    }
    for name in &linked.gone {
        say(&format!("  {name}: removed, it is no longer there"));
    }
}

/// Whether `file` is a plugin file: compared the way `plugin::load` does.
fn is_toml(file: &str) -> bool {
    Path::new(file).extension().is_some_and(|e| e == "toml")
}

/// Tells every session here to read the plugin files again.
fn reload_plugins() {
    for name in protocol::sessions() {
        if let Ok(path) = protocol::session_socket(&name) {
            let _ = client::request_at(&path, Request::ReloadPlugins);
        }
    }
}
