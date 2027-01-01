//! Reading `config.toml` so that one unusable setting never costs the
//! others.
//!
//! A strict parse throws the whole file away for one bad line: an old
//! `sidebar = false` once cost `name`, `notifications`, `hosts` and every
//! other setting, and the CLI ran on defaults without a word. Here a line
//! that does not parse, a value of the wrong kind and a key imkr does not
//! know are each left out on their own and named with their line; every
//! other setting counts as written.

use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::io::IsTerminal;
use std::ops::Range;
use std::path::Path;
use std::sync::Mutex;

use serde::Deserialize;
use toml::Spanned;
use toml::de::{DeTable, DeValue, Deserializer};

use super::Config;
use crate::locks::Recover;

/// A setting that does not count as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// 1-based line in the file.
    pub line: usize,
    /// Where in the file, e.g. `sidebar.side` or `hooks[2]`; empty for a
    /// line that is not TOML at all.
    pub key: String,
    pub reason: String,
    /// What counts instead.
    pub instead: String,
}

impl Problem {
    /// `file:line: key: reason; instead`, the way compilers name a place.
    pub fn describe(&self, file: &str) -> String {
        let key = if self.key.is_empty() {
            String::new()
        } else {
            format!("{}: ", self.key)
        };
        format!(
            "{file}:{}: {key}{}; {}",
            self.line, self.reason, self.instead
        )
    }
}

/// What a file counts as that nothing can be taken from.
pub const ALL_DEFAULTS: &str = "the whole file is ignored, every setting has its default";

/// More bad settings than this and the file is taken for something else.
const MAX_DROPS: usize = 64;

/// The config in `text`, and what of it does not count as written.
pub fn parse(text: &str) -> (Config, Vec<Problem>) {
    let mut problems = Vec::new();
    let readable = without_broken_lines(text, &mut problems);
    let Ok(mut root) = DeTable::parse(&readable) else {
        return whole_file_ignored(problems, 1, "it is not TOML".to_owned());
    };
    problems.extend(old_forms(text, root.get_ref()));
    let defaults = toml::Value::try_from(Config::default()).ok();
    // What was taken out so far, and the problem that says so.
    let mut dropped: Vec<(Vec<Step>, usize)> = Vec::new();
    for _ in 0..MAX_DROPS {
        let mut unknown = Vec::new();
        let parsed: Result<Config, _> =
            serde_ignored::deserialize(Deserializer::from(root.clone()), |path| {
                unknown.push(segments(&path));
            });
        let e = match parsed {
            Ok(config) => {
                problems.extend(unknown.iter().map(|path| Problem {
                    line: line_at(text, root.get_ref(), path),
                    key: name(path),
                    reason: "unknown setting".to_owned(),
                    instead: "ignored".to_owned(),
                }));
                problems.extend(readable_addresses(&config).map(|(path, reason)| Problem {
                    line: line_at(text, root.get_ref(), &path),
                    key: name(&path),
                    reason: reason.to_owned(),
                    instead: "nothing is sent there".to_owned(),
                }));
                problems.sort_by_key(|p| p.line);
                return (config, problems);
            }
            Err(e) => e,
        };
        let taken = match e.span() {
            Some(span) => drop_at(root.get_mut(), &span),
            None => drop_first_failing(root.get_mut()),
        };
        let Some((path, at)) = taken else {
            let line = e.span().map_or(1, |span| line_of(text, span.start));
            return whole_file_ignored(problems, line, e.message().trim().to_owned());
        };
        let instead = instead(defaults.as_ref(), &path);
        // A key its table cannot do without: the table goes too, and the
        // key's own problem says so rather than a second one.
        if let Some((_, i)) = dropped
            .iter()
            .find(|(earlier, _)| earlier.len() > path.len() && earlier.starts_with(&path))
        {
            problems[*i].instead = instead;
            continue;
        }
        dropped.push((path.clone(), problems.len()));
        problems.push(Problem {
            line: line_of(text, at),
            instead,
            key: name(&path),
            reason: e.message().trim().to_owned(),
        });
    }
    whole_file_ignored(
        problems,
        1,
        format!("more than {MAX_DROPS} settings are unusable"),
    )
}

fn whole_file_ignored(
    mut problems: Vec<Problem>,
    line: usize,
    reason: String,
) -> (Config, Vec<Problem>) {
    let config = Config {
        unread: Some(reason.clone()),
        ..Config::default()
    };
    problems.push(Problem {
        line,
        key: String::new(),
        reason,
        instead: ALL_DEFAULTS.to_owned(),
    });
    (config, problems)
}

/// `text` with each line that keeps it from being TOML emptied, the line
/// count kept so the lines after it keep their numbers.
fn without_broken_lines(text: &str, problems: &mut Vec<Problem>) -> String {
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    for _ in 0..MAX_DROPS {
        let joined = lines.join("\n");
        let Err(e) = DeTable::parse(&joined) else {
            return joined;
        };
        let line = e.span().map_or(1, |span| line_of(&joined, span.start));
        let Some(broken) = lines.get_mut(line - 1).filter(|l| !l.trim().is_empty()) else {
            return joined;
        };
        broken.clear();
        problems.push(Problem {
            line,
            key: String::new(),
            reason: e.message().trim().to_owned(),
            instead: "this line is skipped".to_owned(),
        });
    }
    lines.join("\n")
}

/// Forms imkr wrote once and still reads, said so the file can be brought
/// up to date. `sidebar = false` became `[sidebar]` with `enabled`.
fn old_forms(text: &str, root: &DeTable<'_>) -> Vec<Problem> {
    root.iter()
        .filter(|(key, _)| key.get_ref().as_ref() == "sidebar")
        .filter_map(|(key, value)| match value.get_ref() {
            DeValue::Boolean(enabled) => Some(Problem {
                line: line_of(text, key.span().start),
                key: "sidebar".to_owned(),
                reason: "old form".to_owned(),
                instead: format!(
                    "read as [sidebar] enabled = {enabled}; write it that way, the old form may go"
                ),
            }),
            _ => None,
        })
        .collect()
}

/// The settings that name an address imkr will not send to, and why
/// (`curl::refuse_readable`). They stay in the config as written.
fn readable_addresses(config: &Config) -> impl Iterator<Item = (Vec<Step>, &'static str)> {
    [
        ("push", "ntfy", &config.push.ntfy),
        ("push", "webhook", &config.push.webhook),
        ("transcribe", "url", &config.transcribe.url),
    ]
    .into_iter()
    .filter_map(|(table, key, address)| {
        let address = address.as_deref()?.trim();
        let why = crate::curl::refuse_readable(address).err()?;
        let path = [table, key].map(|k| Step::Key(k.to_owned())).to_vec();
        (!address.is_empty()).then_some((path, why))
    })
}

/// One step of a path into the file.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(usize),
}

fn segments(path: &serde_ignored::Path<'_>) -> Vec<Step> {
    use serde_ignored::Path;
    match path {
        Path::Root => Vec::new(),
        Path::Seq { parent, index } => {
            let mut steps = segments(parent);
            steps.push(Step::Index(*index));
            steps
        }
        Path::Map { parent, key } => {
            let mut steps = segments(parent);
            steps.push(Step::Key(key.clone()));
            steps
        }
        Path::Some { parent }
        | Path::NewtypeStruct { parent }
        | Path::NewtypeVariant { parent } => segments(parent),
    }
}

/// `sidebar.side`, `hooks[2].on`: entries counted from 1, as people do.
fn name(path: &[Step]) -> String {
    let mut out = String::new();
    for step in path {
        match step {
            Step::Key(key) if out.is_empty() => out.push_str(key),
            Step::Key(key) => {
                out.push('.');
                out.push_str(key);
            }
            Step::Index(i) => {
                let _ = write!(out, "[{}]", i + 1);
            }
        }
    }
    out
}

/// What counts in place of the dropped `path`: its default, if it has one
/// to show.
fn instead(defaults: Option<&toml::Value>, path: &[Step]) -> String {
    if matches!(path.last(), Some(Step::Index(_))) {
        return "this entry is left out".to_owned();
    }
    let mut value = defaults;
    for step in path {
        value = match step {
            Step::Key(key) => value.and_then(|v| v.get(key)),
            Step::Index(_) => None,
        };
    }
    match value {
        Some(toml::Value::Table(_)) => format!("the defaults of [{}] apply", name(path)),
        Some(v) => format!("the default {} = {v} applies", name(path)),
        None => "its default applies".to_owned(),
    }
}

fn line_of(text: &str, offset: usize) -> usize {
    text.get(..offset)
        .map_or(1, |before| before.matches('\n').count() + 1)
}

/// Whether `value`, or anything inside it, lies over `span`. A table's own
/// span may cover only its `[header]`, so its entries are asked too.
fn holds(value: &Spanned<DeValue<'_>>, span: &Range<usize>) -> bool {
    covers(&value.span(), span)
        || match value.get_ref() {
            DeValue::Table(table) => table
                .iter()
                .any(|(key, v)| covers(&key.span(), span) || holds(v, span)),
            DeValue::Array(items) => items.iter().any(|item| holds(item, span)),
            _ => false,
        }
}

fn covers(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end && outer.start < outer.end
}

/// Takes out the innermost key or array entry where the error at `span`
/// lies, and returns its path and where it starts.
fn drop_at(table: &mut DeTable<'_>, span: &Range<usize>) -> Option<(Vec<Step>, usize)> {
    let key = table
        .iter()
        .find(|(key, value)| covers(&key.span(), span) || holds(value, span))
        .map(|(key, _)| key.clone())?;
    let step = Step::Key(key.get_ref().to_string());
    let at = key.span().start;
    if !covers(&key.span(), span)
        && let Some(value) = table.get_mut(&key)
        && let Some((mut inner, at)) = drop_inside(value, span)
    {
        inner.insert(0, step);
        return Some((inner, at));
    }
    table.remove(&key);
    Some((vec![step], at))
}

/// `drop_at` one level down: in a table, or the entry of an array.
fn drop_inside(
    value: &mut Spanned<DeValue<'_>>,
    span: &Range<usize>,
) -> Option<(Vec<Step>, usize)> {
    match value.get_mut() {
        DeValue::Table(table) => drop_at(table, span),
        DeValue::Array(items) => {
            let i = items.iter().position(|item| holds(item, span))?;
            if let Some((mut inner, at)) = drop_inside(items.get_mut(i)?, span) {
                inner.insert(0, Step::Index(i));
                return Some((inner, at));
            }
            let at = items[i].span().start;
            // `DeArray` has no `remove`; its array-of-tables flag only
            // matters while parsing, so a new one does.
            let mut kept = toml::de::DeArray::new();
            for (j, item) in std::mem::replace(items, toml::de::DeArray::new())
                .into_iter()
                .enumerate()
            {
                if j != i {
                    kept.push(item);
                }
            }
            *items = kept;
            Some((vec![Step::Index(i)], at))
        }
        _ => None,
    }
}

/// For an error that names no place: the first top-level key that fails
/// on its own, taken out.
fn drop_first_failing(table: &mut DeTable<'_>) -> Option<(Vec<Step>, usize)> {
    let key = table
        .iter()
        .find(|(key, value)| {
            let mut alone = DeTable::default();
            alone.insert((*key).clone(), (*value).clone());
            Config::deserialize(Deserializer::from(Spanned::new(0..0, alone))).is_err()
        })
        .map(|(key, _)| key.clone())?;
    table.remove(&key);
    let at = key.span().start;
    Some((vec![Step::Key(key.get_ref().to_string())], at))
}

/// The line of `path`, as far as it goes into the file.
fn line_at(text: &str, root: &DeTable<'_>, path: &[Step]) -> usize {
    let mut at = 0;
    let mut table = Some(root);
    let mut items: Option<&[Spanned<DeValue<'_>>]> = None;
    for step in path {
        let value = match step {
            Step::Key(name) => table.and_then(|t| {
                t.iter()
                    .find(|(key, _)| key.get_ref().as_ref() == name.as_str())
                    .map(|(key, value)| {
                        at = key.span().start;
                        value
                    })
            }),
            Step::Index(i) => items.and_then(|items| items.get(*i)).inspect(|value| {
                if value.span().start > at {
                    at = value.span().start;
                }
            }),
        };
        let Some(value) = value else { break };
        (table, items) = match value.get_ref() {
            DeValue::Table(t) => (Some(t), None),
            DeValue::Array(a) => (None, Some(&a[..])),
            _ => (None, None),
        };
    }
    line_of(text, at)
}

/// The last file state reported in this process, so one command that
/// loads the config ten times says it once.
static REPORTED: Mutex<Option<u64>> = Mutex::new(None);

/// Says `lines` on stderr, once per state of the file: a stamp in imkr's
/// state folder remembers the state last reported. A terminal and the
/// rest (hooks, scripts, agents) keep a stamp each, so a hook that runs
/// first does not use up what the person at the terminal should see.
pub fn report_once(path: &Path, text: &str, lines: &[String]) {
    let mut hasher = std::hash::DefaultHasher::new();
    path.hash(&mut hasher);
    text.hash(&mut hasher);
    let state = hasher.finish();
    let mut reported = REPORTED.lock_ok();
    if *reported == Some(state) {
        return;
    }
    *reported = Some(state);
    let terminal = std::io::stderr().is_terminal();
    let stamp = crate::persist::state_dir().ok().map(|dir| {
        dir.join(if terminal {
            "config-reported-terminal"
        } else {
            "config-reported"
        })
    });
    let stamped = format!("{state:016x}\n");
    if let Some(stamp) = &stamp
        && std::fs::read_to_string(stamp).is_ok_and(|seen| seen == stamped)
    {
        return;
    }
    eprint!("{}", report(lines));
    if let Some(stamp) = stamp {
        if let Some(dir) = stamp.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(stamp, stamped);
    }
}

/// The text `report_once` prints.
fn report(lines: &[String]) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str("imkr: config: ");
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("imkr: config: ");
    if !lines.iter().any(|line| line.ends_with(ALL_DEFAULTS)) {
        out.push_str("every other setting applies; ");
    }
    out.push_str("said once for this state of the file, `imkr settings check` shows it again\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problems(text: &str) -> Vec<(usize, String)> {
        parse(text).1.into_iter().map(|p| (p.line, p.key)).collect()
    }

    #[test]
    fn a_bad_value_costs_only_itself() {
        let text = "name = \"measured\"\nnotifications = \"loud\"\nhosts = [\"desktop\"]\n\n[push]\nntfy = \"https://ntfy.sh/x\"\n";
        let (config, found) = parse(text);
        assert_eq!(config.name.as_deref(), Some("measured"));
        assert_eq!(config.hosts, ["desktop"]);
        assert_eq!(config.push.ntfy.as_deref(), Some("https://ntfy.sh/x"));
        assert_eq!(config.notifications, super::super::Notifications::System);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].key.as_str()), (2, "notifications"));
        assert!(found[0].reason.contains("loud"), "{:?}", found[0]);
        assert_eq!(
            found[0].describe("c.toml"),
            format!(
                "c.toml:2: notifications: {}; the default notifications = \"system\" applies",
                found[0].reason
            )
        );
    }

    #[test]
    fn a_bad_value_in_a_table_costs_only_that_key() {
        let text = "[sidebar]\nenabled = false\nside = \"middle\"\nfiles = false\n";
        let (config, found) = parse(text);
        assert!(!config.sidebar.enabled);
        assert!(!config.sidebar.files);
        assert_eq!(config.sidebar.side, super::super::Side::Right);
        assert_eq!(problems(text), [(3, "sidebar.side".to_owned())]);
        assert!(found[0].instead.contains("\"right\""), "{:?}", found[0]);
    }

    #[test]
    fn a_broken_entry_of_a_list_costs_only_that_entry() {
        let text = "[[commands]]\nkey = \"t\"\nname = \"btop\"\ncommand = \"btop\"\n\n[[commands]]\nkey = \"too long\"\nname = \"x\"\ncommand = \"x\"\n";
        let (config, found) = parse(text);
        assert_eq!(config.commands.len(), 1);
        assert_eq!(config.commands[0].name, "btop");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].key, "commands[2].key", "{found:?}");
        assert_eq!(found[0].instead, "this entry is left out");
        assert_eq!(found[0].line, 7, "{found:?}");
    }

    #[test]
    fn a_line_that_is_not_toml_costs_only_itself() {
        let text = "name = \"measured\"\nthis is not toml\nhosts = [\"desktop\"]\n";
        let (config, found) = parse(text);
        assert_eq!(config.name.as_deref(), Some("measured"));
        assert_eq!(config.hosts, ["desktop"]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].line, 2);
        assert_eq!(found[0].instead, "this line is skipped");
    }

    #[test]
    fn the_old_sidebar_switch_is_understood_and_named() {
        let text = "name = \"measured\"\nsidebar = false\nnotifications = \"off\"\n";
        let (config, found) = parse(text);
        assert_eq!(config.name.as_deref(), Some("measured"));
        assert_eq!(config.notifications, super::super::Notifications::Off);
        assert!(!config.sidebar.enabled);
        assert!(config.sidebar.files);
        assert_eq!(problems(text), [(2, "sidebar".to_owned())]);
        assert!(found[0].instead.contains("[sidebar] enabled = false"));
        assert!(parse("sidebar = true\n").0.sidebar.enabled);
    }

    #[test]
    fn unknown_settings_are_named_and_the_rest_applies() {
        let text = "notifcations = \"off\"\nname = \"m\"\n\n[sidebar]\nenabled = false\nsize = 3\n";
        let (config, _) = parse(text);
        assert_eq!(config.name.as_deref(), Some("m"));
        assert!(!config.sidebar.enabled);
        assert_eq!(
            problems(text),
            [
                (1, "notifcations".to_owned()),
                (6, "sidebar.size".to_owned())
            ]
        );
    }

    /// Task #12228: an address from before is not used any more, said with its
    /// line and without the address, which may be a secret.
    #[test]
    fn an_address_everyone_could_read_along_to_is_a_problem() {
        let text = "[push]\nntfy = \"http://192.168.1.5/topic\"\n\
                    webhook = \"http://127.0.0.1:9/hook\"\n\n\
                    [transcribe]\nurl = \"http://gpu:8092/transcribe\"\n";
        let (config, found) = parse(text);
        let places: Vec<_> = found.iter().map(|p| (p.line, p.key.as_str())).collect();
        assert_eq!(places, [(2, "push.ntfy"), (6, "transcribe.url")]);
        let said = found[0].describe("c.toml");
        assert!(said.ends_with("; nothing is sent there"), "{said}");
        assert!(
            said.contains("100.x address") && !said.contains("topic"),
            "{said}"
        );
        // Saving the settings keeps it.
        assert_eq!(
            config.push.ntfy.as_deref(),
            Some("http://192.168.1.5/topic")
        );
    }

    #[test]
    fn a_good_file_has_no_problems_and_reads_as_strictly() {
        let text = "name = \"m\"\nhosts = [\"a\"]\n\n[sidebar]\nside = \"left\"\n\n[[hooks]]\non = \"blocked\"\nrun = \"true\"\n";
        let (config, found) = parse(text);
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(config, Config::parse(text).unwrap());
        assert_eq!(parse(""), (Config::default(), Vec::new()));
    }

    #[test]
    fn the_report_names_each_line_and_how_to_see_it_again() {
        let out = report(&["c.toml:2: x: bad; ignored".to_owned()]);
        assert!(out.starts_with("imkr: config: c.toml:2: x: bad; ignored\n"));
        assert!(out.contains("imkr settings check"));
    }
}
