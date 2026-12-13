//! What each account has used of its plan, for `imkr account usage` and
//! `Ctrl+B s u`: Claude's windows as Anthropic tells them (the numbers of
//! Claude Code's `/usage`), Codex's from its own logs, and the tokens in
//! the transcripts. Accounts of one agent share their transcripts (see
//! `account::Store::link_shared`), so tokens count per agent, not per account.

use crate::account::{Account, Store};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One limit window: how much of it is used and when it starts anew.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// `5h`, `week`, or e.g. `week opus`.
    pub label: String,
    /// Percent used, 0 to 100.
    pub used: f64,
    /// When it resets, seconds since 1970.
    pub resets_at: Option<u64>,
}

/// An account with its plan and windows, or why they are unknown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUsage {
    pub tool: String,
    /// As the frame shows it: who is logged in, or provider and model.
    pub name: String,
    /// The registered names these numbers hold for: the account asked and
    /// every other one logged in to the same subscription, as the limit is
    /// the subscription's. `numbers_for` looks an account up by them.
    #[serde(default)]
    pub names: Vec<String>,
    /// The account new shells start in.
    pub default: bool,
    pub plan: Option<String>,
    pub windows: Vec<Window>,
    /// Why there are no windows, or where they come from.
    pub note: Option<String>,
}

/// Tokens an agent used, all its accounts together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub tool: String,
    pub last_5h: u64,
    pub last_7d: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub accounts: Vec<AccountUsage>,
    pub tokens: Vec<Tokens>,
}

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// Every account of this machine, each subscription once, with its usage.
/// Keeps the answer for `cached`, so picking an account does not have to
/// ask Anthropic again.
pub fn report() -> Result<Report> {
    let store = Store::here()?;
    let now = crate::persist::now();
    let accounts = accounts_of(&store, now);
    let tokens = vec![
        Tokens {
            tool: "claude".into(),
            last_5h: claude_tokens(&store.usual_dir("claude").join("projects"), now, 5 * HOUR),
            last_7d: claude_tokens(&store.usual_dir("claude").join("projects"), now, 7 * DAY),
        },
        Tokens {
            tool: "codex".into(),
            last_5h: codex_tokens(&store.usual_dir("codex").join("sessions"), now, 5 * HOUR),
            last_7d: codex_tokens(&store.usual_dir("codex").join("sessions"), now, 7 * DAY),
        },
    ];
    let report = Report { accounts, tokens };
    keep_in(&store.root, &report, now);
    Ok(report)
}

/// The accounts of `tool` grouped by subscription, in their list order:
/// those logged in to the same one share a limit, and so one group has
/// one set of numbers. Accounts without an identity (providers, logged
/// out ones) stand alone.
fn subscriptions(store: &Store, tool: &str) -> Vec<Vec<Account>> {
    let mut groups: Vec<(Option<String>, Vec<Account>)> = Vec::new();
    for account in store.listed(tool) {
        let key = store.identity(&account).map(|i| i.key);
        let group = key
            .as_ref()
            .and_then(|key| groups.iter_mut().find(|(k, _)| k.as_ref() == Some(key)));
        match group {
            Some((_, group)) => group.push(account),
            None => groups.push((key, vec![account])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// The limits of every account here, without the tokens of `report`, and
/// kept for `cached` just as well: what deciding about an account needs.
/// Reading a week of transcripts for the tokens is the costly part, and a
/// server that watches its agents' limits asks every few minutes.
pub fn limits() -> Result<Vec<AccountUsage>> {
    let store = Store::here()?;
    let now = crate::persist::now();
    let accounts = accounts_of(&store, now);
    let report = Report {
        accounts,
        tokens: Vec::new(),
    };
    keep_in(&store.root, &report, now);
    Ok(report.accounts)
}

/// The usage of every subscription here, see `report`.
fn accounts_of(store: &Store, now: u64) -> Vec<AccountUsage> {
    let mut accounts = Vec::new();
    for tool in crate::account::TOOLS {
        let default = store.default_of(tool);
        for group in subscriptions(store, tool) {
            // The same subscription twice has one limit: asked once, and
            // the answer counts for every name in the group.
            let first = &group[0];
            let default = group.iter().any(|a| a.name == default);
            let mut usage = usage_of(store, first, default, now);
            usage.names = group.iter().map(|a| a.name.clone()).collect();
            accounts.push(usage);
        }
    }
    accounts
}

/// How long a kept report is good enough to pick an account from. Long
/// enough that a key press answers at once, short enough that a window
/// that ran full in the meantime is not sold as free.
pub const FRESH: u64 = 120;

/// Where the last report waits for the next decision about accounts.
fn cache_file(root: &Path) -> PathBuf {
    root.join("usage.json")
}

/// A report and when it was taken.
#[derive(Serialize, Deserialize)]
struct Kept {
    at: u64,
    report: Report,
}

/// Writes `report` for `cached`, with the time it was taken. A failure is
/// none: the numbers are then simply not there, and whoever asks falls
/// back to the list order.
fn keep_in(root: &Path, report: &Report, at: u64) {
    let kept = Kept {
        at,
        report: report.clone(),
    };
    if let Ok(text) = serde_json::to_string(&kept) {
        let _ = std::fs::create_dir_all(root);
        let _ = std::fs::write(cache_file(root), text);
    }
}

/// The accounts of the last report under `root` if it was taken at most
/// `max_age` seconds before `now`, else nothing: an old number about a
/// limit window is worse than no number.
fn cached_in(root: &Path, max_age: u64, now: u64) -> Option<Vec<AccountUsage>> {
    let text = std::fs::read_to_string(cache_file(root)).ok()?;
    let kept: Kept = serde_json::from_str(&text).ok()?;
    (now.saturating_sub(kept.at) <= max_age).then_some(kept.report.accounts)
}

/// What the accounts of this machine had used when they were last asked,
/// if that is at most `max_age` seconds ago.
pub fn cached(max_age: u64) -> Option<Vec<AccountUsage>> {
    let store = Store::here().ok()?;
    cached_in(&store.root, max_age, crate::persist::now())
}

/// The numbers for the account `tool`:`name` among `accounts`, also when
/// they were asked of another account of the same subscription.
pub fn numbers_for<'a>(
    accounts: &'a [AccountUsage],
    tool: &str,
    name: &str,
) -> Option<&'a AccountUsage> {
    accounts
        .iter()
        .find(|a| a.tool == tool && a.names.iter().any(|n| n == name))
}

/// Whether a window is one of the weekly ones (`week`, `week opus`,
/// `week sonnet`) rather than the five hours.
fn weekly(window: &Window) -> bool {
    window.label.starts_with("week")
}

/// The window a choice between accounts is made on: the fullest weekly
/// one, else the fullest window there is. The week is what is scarce — it
/// comes back in days, the five hours in hours — so it is what gets named
/// when imkr says how free an account is.
pub fn deciding(usage: &AccountUsage) -> Option<&Window> {
    let fullest = |weeks: bool| {
        usage
            .windows
            .iter()
            .filter(|w| weekly(w) == weeks)
            .max_by(|a, b| a.used.total_cmp(&b.used))
    };
    fullest(true).or_else(|| fullest(false))
}

/// How full an account is, for picking the freest: its week first, its
/// five hours second.
///
/// The week decides because it is the scarce one. An account that has
/// *hit* a limit is no candidate at all — `Store::used_up` has it noted
/// until it resets — so the five hours here only say how soon an account
/// might stop, and that stop is over within five hours while a full week
/// lasts days. They break a tie, nothing more. `None` for an account
/// whose windows are unknown.
pub fn fullness(usage: &AccountUsage) -> Option<(f64, f64)> {
    let week = deciding(usage)?.used;
    let hours = usage
        .windows
        .iter()
        .filter(|w| !weekly(w))
        .map(|w| w.used)
        .fold(f64::NEG_INFINITY, f64::max);
    Some((week, if hours.is_finite() { hours } else { 0.0 }))
}

/// Whether any window of `usage` — the week or the five hours — has
/// reached `at` percent: the threshold for moving an agent before its
/// account runs out (`Config::account_switch_at`).
pub fn reaches(usage: &AccountUsage, at: f64) -> bool {
    usage.windows.iter().any(|w| w.used >= at)
}

/// The fullest window of `usage`, for a message that says why an account
/// is left: at a threshold that is not always the week.
pub fn fullest(usage: &AccountUsage) -> Option<&Window> {
    usage
        .windows
        .iter()
        .max_by(|a, b| a.used.total_cmp(&b.used))
}

/// A window as a message names it: `88 % week`.
pub fn window_label(window: &Window) -> String {
    format!("{:.0} % {}", window.used, window.label)
}

fn usage_of(store: &Store, account: &Account, default: bool, now: u64) -> AccountUsage {
    let mut usage = AccountUsage {
        tool: account.tool.clone(),
        name: crate::account::shown(store, account),
        names: vec![account.name.clone()],
        default,
        plan: None,
        windows: Vec::new(),
        note: None,
    };
    if let Some(url) = &account.url {
        usage.note = Some(match crate::account::provider_name(url).as_str() {
            "Ollama" => "local, no limit".into(),
            provider => format!("{provider}: its limits are not read"),
        });
        return usage;
    }
    if !store.logged_in(account) {
        usage.note = Some(format!(
            "not logged in: imkr account login {}:{}",
            account.tool, account.name
        ));
        return usage;
    }
    let dir = store
        .dir_of(account)
        .unwrap_or_else(|| store.usual_dir(&account.tool));
    let found = if account.tool.as_str() == "codex" {
        codex_limits(&store.usual_dir("codex").join("sessions")).map(|(windows, at)| {
            usage.note = Some(format!(
                "as of the last Codex run, {}",
                crate::protocol::chrono_like(at).unwrap_or_default()
            ));
            (None, windows)
        })
    } else {
        // The plan is in the login, also when the windows are not known.
        usage.plan = claude_plan(&dir);
        // An old key is renewed by Claude Code, see `login::renew`.
        crate::login::renew(store, account, |login, now| {
            !crate::account::login_spent(login, now) && crate::login::key_expired(login, now)
        });
        claude_limits(&dir, now).map(|(plan, windows)| (plan.or(usage.plan.clone()), windows))
    };
    match found {
        Ok((plan, windows)) => {
            usage.plan = plan;
            usage.windows = windows;
        }
        Err(e) => usage.note = Some(format!("{e:#}")),
    }
    usage
}

/// The plan of the Claude login in `dir`, e.g. `Max 20x`.
fn claude_plan(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(".credentials.json")).ok()?;
    let login: serde_json::Value = serde_json::from_str(&text).ok()?;
    let oauth = &login["claudeAiOauth"];
    let plan = plan_name(
        oauth["subscriptionType"].as_str()?,
        oauth["rateLimitTier"].as_str().unwrap_or_default(),
    );
    Some(plan).filter(|p| !p.is_empty())
}

/// The plan and windows of the Claude login in `dir`, asked of Anthropic
/// as Claude Code does for `/usage`. Never refreshes the login: that would
/// replace the keys Claude Code holds for this account.
fn claude_limits(dir: &Path, now: u64) -> Result<(Option<String>, Vec<Window>)> {
    let text =
        std::fs::read_to_string(dir.join(".credentials.json")).context("no Claude login here")?;
    let login: serde_json::Value = serde_json::from_str(&text)?;
    let oauth = &login["claudeAiOauth"];
    let plan = plan_name(
        oauth["subscriptionType"].as_str().unwrap_or_default(),
        oauth["rateLimitTier"].as_str().unwrap_or_default(),
    );
    let expires = oauth["expiresAt"].as_u64().unwrap_or(0) / 1000;
    if expires <= now {
        // Only the access key of some hours is old; the login lasts weeks
        // and Claude Code fetches a new key with it on its next start here.
        let login = oauth["refreshTokenExpiresAt"].as_u64().unwrap_or(0) / 1000;
        if login > 0 && login <= now {
            bail!("logged out: imkr account login");
        }
        // Not renewed: Claude runs in it right now, or it did not answer.
        let since = crate::protocol::chrono_like(expires).unwrap_or_default();
        bail!("no fresh key since {since}: numbers once Claude runs in it again");
    }
    let token = oauth["accessToken"].as_str().context("no access token")?;
    // The key goes on stdin, never on the command line where ps shows it.
    let mut curl = Command::new("curl")
        .args(["-sS", "-m", "10", "-H", "@-"])
        .arg("https://api.anthropic.com/api/oauth/usage")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("curl is needed to ask Anthropic")?;
    if let Some(mut stdin) = curl.stdin.take() {
        write!(
            stdin,
            "Authorization: Bearer {token}\nanthropic-beta: oauth-2025-04-20\nUser-Agent: imkr\n"
        )?;
    }
    let out = curl.wait_with_output()?;
    if !out.status.success() {
        bail!("Anthropic did not answer");
    }
    let answer: serde_json::Value =
        serde_json::from_slice(&out.stdout).context("Anthropic answered no usage")?;
    if answer.get("five_hour").is_none() {
        bail!("Anthropic answered no usage");
    }
    Ok((
        Some(plan).filter(|p| !p.is_empty()),
        claude_windows(&answer),
    ))
}

/// The windows in Anthropic's answer that have a value.
fn claude_windows(answer: &serde_json::Value) -> Vec<Window> {
    [
        ("five_hour", "5h"),
        ("seven_day", "week"),
        ("seven_day_opus", "week opus"),
        ("seven_day_sonnet", "week sonnet"),
    ]
    .into_iter()
    .filter_map(|(key, label)| {
        let window = answer.get(key)?;
        Some(Window {
            label: label.into(),
            used: window["utilization"].as_f64()?,
            resets_at: window["resets_at"].as_str().and_then(parse_time),
        })
    })
    .collect()
}

/// `max` with `default_claude_max_20x` is `Max 20x`.
fn plan_name(kind: &str, tier: &str) -> String {
    let mut name = kind.to_owned();
    if let Some(first) = name.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    match tier.rsplit('_').next() {
        Some(times) if times.ends_with('x') && times[..times.len() - 1].parse::<u32>().is_ok() => {
            format!("{name} {times}")
        }
        _ => name,
    }
}

/// `2026-10-16T19:00:00.180696+00:00` as seconds since 1970.
fn parse_time(text: &str) -> Option<u64> {
    let date = text.get(0..19)?;
    let num = |range: std::ops::Range<usize>| date.get(range)?.parse::<i32>().ok();
    // SAFETY: timegm only reads the `tm` it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = num(0..4)? - 1900;
    tm.tm_mon = num(5..7)? - 1;
    tm.tm_mday = num(8..10)?;
    tm.tm_hour = num(11..13)?;
    tm.tm_min = num(14..16)?;
    tm.tm_sec = num(17..19)?;
    // SAFETY: timegm only reads and normalises the `tm` it is given.
    let utc = unsafe { libc::timegm(&raw mut tm) };
    // The offset after the seconds, `+02:00`; `Z` and `+00:00` are none.
    let rest = &text[19..];
    let offset = rest
        .find(['+', '-'])
        .and_then(|at| {
            let sign = if rest[at..].starts_with('-') { -1 } else { 1 };
            let hours: i64 = rest.get(at + 1..at + 3)?.parse().ok()?;
            let minutes: i64 = rest.get(at + 4..at + 6)?.parse().ok()?;
            Some(sign * (hours * 3600 + minutes * 60))
        })
        .unwrap_or(0);
    u64::try_from(utc - offset).ok()
}

/// The newest rate limits Codex wrote into its session logs, and when:
/// it notes them with every answer.
fn codex_limits(sessions: &Path) -> Result<(Vec<Window>, u64)> {
    for file in newest_files(sessions, 8) {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for line in text.lines().rev() {
            if !line.contains("\"rate_limits\"") {
                continue;
            }
            let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let limits = &event["payload"]["rate_limits"];
            let windows: Vec<Window> = ["primary", "secondary"]
                .into_iter()
                .filter_map(|key| {
                    let window = limits.get(key).filter(|w| !w.is_null())?;
                    let minutes = window["window_minutes"].as_u64().unwrap_or(0);
                    Some(Window {
                        label: match minutes {
                            300 => "5h".into(),
                            10080 => "week".into(),
                            m if m % 1440 == 0 && m > 0 => format!("{} days", m / 1440),
                            m => format!("{}h", m / 60),
                        },
                        used: window["used_percent"].as_f64()?,
                        resets_at: window["resets_at"].as_u64(),
                    })
                })
                .collect();
            if windows.is_empty() {
                continue;
            }
            let at = event["timestamp"]
                .as_str()
                .and_then(parse_time)
                .unwrap_or(0);
            return Ok((windows, at));
        }
    }
    bail!("Codex has noted no limits yet")
}

/// Tokens of Claude's transcripts within `span` before `now`: fresh input,
/// cache writes and output, not cache reads (those would dwarf the rest).
/// A message stands once per content block in a transcript: counted once.
fn claude_tokens(projects: &Path, now: u64, span: u64) -> u64 {
    let mut seen = std::collections::HashSet::new();
    let mut total = 0;
    for file in files_since(projects, now.saturating_sub(span)) {
        let Ok(file) = std::fs::File::open(&file) else {
            continue;
        };
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            if !line.contains("\"usage\"") {
                continue;
            }
            let Ok(entry) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            let at = entry["timestamp"]
                .as_str()
                .and_then(parse_time)
                .unwrap_or(0);
            if at + span < now {
                continue;
            }
            let message = &entry["message"];
            if let Some(id) = message["id"].as_str()
                && !seen.insert(id.to_owned())
            {
                continue;
            }
            let usage = &message["usage"];
            let n = |key: &str| usage[key].as_u64().unwrap_or(0);
            total += n("input_tokens") + n("cache_creation_input_tokens") + n("output_tokens");
        }
    }
    total
}

/// Tokens of Codex's sessions within `span` before `now`: input without
/// the cached part, and output.
fn codex_tokens(sessions: &Path, now: u64, span: u64) -> u64 {
    let mut total = 0;
    for file in files_since(sessions, now.saturating_sub(span)) {
        let Ok(file) = std::fs::File::open(&file) else {
            continue;
        };
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            if !line.contains("\"token_count\"") {
                continue;
            }
            let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            let at = event["timestamp"]
                .as_str()
                .and_then(parse_time)
                .unwrap_or(0);
            if at + span < now {
                continue;
            }
            let last = &event["payload"]["info"]["last_token_usage"];
            let n = |key: &str| last[key].as_u64().unwrap_or(0);
            total +=
                n("input_tokens").saturating_sub(n("cached_input_tokens")) + n("output_tokens");
        }
    }
    total
}

/// The `.jsonl` files below `dir` changed since `since`.
fn files_since(dir: &Path, since: u64) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                todo.push(path);
            } else if path.extension().is_some_and(|e| e == "jsonl") && modified(&meta) >= since {
                found.push(path);
            }
        }
    }
    found
}

/// The `count` `.jsonl` files below `dir` changed last, newest first.
fn newest_files(dir: &Path, count: usize) -> Vec<PathBuf> {
    let mut files: Vec<(u64, PathBuf)> = files_since(dir, 0)
        .into_iter()
        .filter_map(|path| Some((modified(&std::fs::metadata(&path).ok()?), path)))
        .collect();
    files.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    files
        .into_iter()
        .take(count)
        .map(|(_, path)| path)
        .collect()
}

fn modified(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// When a window resets, in local time with the hour: `today 21:00`,
/// `tomorrow 05:00`, `22.10. 05:00`.
pub fn reset_label(at: u64, now: u64) -> String {
    let local = |secs: u64| {
        let t: libc::time_t = secs.cast_signed();
        // SAFETY: localtime_r only writes the `tm` it is given.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: localtime_r only writes the `tm` it is given.
        unsafe { libc::localtime_r(&raw const t, &raw mut tm) };
        tm
    };
    let (then, today, tomorrow) = (local(at), local(now), local(now + DAY));
    let same = |a: &libc::tm, b: &libc::tm| a.tm_year == b.tm_year && a.tm_yday == b.tm_yday;
    let time = format!("{:02}:{:02}", then.tm_hour, then.tm_min);
    if same(&then, &today) {
        format!("today {time}")
    } else if same(&then, &tomorrow) {
        format!("tomorrow {time}")
    } else {
        format!("{:02}.{:02}. {time}", then.tm_mday, then.tm_mon + 1)
    }
}

/// `1234567` as `1.2 M`.
#[expect(
    clippy::cast_precision_loss,
    reason = "shown to one decimal, the lost digits never show"
)]
pub fn short_count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.0} k", n as f64 / 1e3),
        _ => format!("{:.1} M", n as f64 / 1e6),
    }
}

/// The report as `imkr account usage` prints it, with colours when
/// `colour`: a bar per window, yellow from 80 %, red from 95 %.
pub fn print(report: &Report, colour: bool) -> String {
    let paint = |code: &str, text: &str| {
        if colour {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    };
    let width = report
        .accounts
        .iter()
        .map(|a| a.name.chars().count() + if a.default { 11 } else { 0 })
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for tool in crate::account::TOOLS {
        let accounts: Vec<&AccountUsage> =
            report.accounts.iter().filter(|a| a.tool == *tool).collect();
        if accounts.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&paint(
            "1",
            if *tool == "codex" { "Codex" } else { "Claude" },
        ));
        out.push('\n');
        for (n, account) in accounts.into_iter().enumerate() {
            // A blank line between accounts, so each stands on its own.
            if n > 0 {
                out.push('\n');
            }
            let name = if account.default {
                format!("{} (standard)", account.name)
            } else {
                account.name.clone()
            };
            let plan = account.plan.clone().unwrap_or_default();
            let lead = format!("  {name:<width$}  {plan:<8}");
            if account.windows.is_empty() {
                let note = account.note.as_deref().unwrap_or("nothing known");
                let _ = writeln!(out, "{lead}  {}", paint("2", note));
                continue;
            }
            for (i, window) in account.windows.iter().enumerate() {
                let lead = if i == 0 {
                    lead.clone()
                } else {
                    " ".repeat(lead.chars().count())
                };
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a percentage; `as` turns a negative into 0, `min` caps it at 10"
                )]
                let filled = ((window.used / 10.0).round() as usize).min(10);
                let bar = format!("{}{}", "█".repeat(filled), "░".repeat(10 - filled));
                let code = match window.used {
                    u if u >= 95.0 => "31",
                    u if u >= 80.0 => "33",
                    _ => "32",
                };
                let resets = window
                    .resets_at
                    .map(|at| reset_label(at, crate::persist::now()))
                    .map_or_default(|at| format!("  resets {at}"));
                let _ = writeln!(
                    out,
                    "{lead}  {:<11} {} {:>3.0} %{}",
                    window.label,
                    paint(code, &bar),
                    window.used,
                    paint("2", &resets)
                );
            }
            if let Some(note) = &account.note {
                let pad = " ".repeat(lead.chars().count() + 2);
                let _ = writeln!(out, "{pad}{}", paint("2", note));
            }
        }
    }
    out.push('\n');
    out.push_str(&paint("1", "Tokens"));
    out.push_str(&paint(
        "2",
        " (all accounts of an agent share their transcripts; without cache reads)",
    ));
    out.push('\n');
    for tokens in &report.tokens {
        let tool = if tokens.tool == "codex" {
            "Codex"
        } else {
            "Claude"
        };
        let _ = writeln!(
            out,
            "  {tool:<8} 5h {:>8}   7 days {:>8}",
            short_count(tokens.last_5h),
            short_count(tokens.last_7d)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_and_times_are_read() {
        assert_eq!(plan_name("max", "default_claude_max_20x"), "Max 20x");
        assert_eq!(plan_name("pro", "default_claude_pro"), "Pro");
        assert_eq!(
            parse_time("2026-10-16T19:00:00.180696+00:00"),
            Some(1_792_177_200)
        );
        assert_eq!(parse_time("2026-10-16T21:00:00+02:00"), Some(1_792_177_200));
        assert_eq!(parse_time("2026-10-16T19:00:00Z"), Some(1_792_177_200));
        assert_eq!(short_count(950), "950");
        assert_eq!(short_count(31_200), "31 k");
        assert_eq!(short_count(18_400_000), "18.4 M");
        let now = 1_792_177_200;
        assert!(reset_label(now, now).starts_with("today "));
        assert!(reset_label(now + DAY, now).starts_with("tomorrow "));
        let later = reset_label(now + 5 * DAY, now);
        assert!(later.contains('.') && later.contains(':'), "{later}");
    }

    #[test]
    fn claude_windows_are_those_with_a_value() {
        let answer = serde_json::json!({
            "five_hour": {"utilization": 12.0, "resets_at": "2026-10-16T19:00:00+00:00"},
            "seven_day": {"utilization": 39.0, "resets_at": null},
            "seven_day_opus": null,
        });
        let windows = claude_windows(&answer);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "5h");
        assert_eq!(windows[0].resets_at, Some(1_792_177_200));
        assert_eq!(windows[1].used, 39.0);
    }

    /// Keeping and reading the numbers again, and which window binds.
    #[test]
    fn kept_numbers_age_and_the_fullest_window_binds() {
        let root = crate::testdir::root().join(format!("imkr-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let window = |label: &str, used: f64| Window {
            label: label.into(),
            used,
            resets_at: None,
        };
        let account = |names: &[&str], windows: Vec<Window>| AccountUsage {
            tool: "claude".into(),
            name: names[0].into(),
            names: names.iter().map(|n| (*n).to_owned()).collect(),
            default: false,
            plan: None,
            windows,
            note: None,
        };
        let report = Report {
            accounts: vec![
                account(
                    &["bob", "twin"],
                    vec![window("5h", 4.0), window("week", 88.0)],
                ),
                account(
                    &["department"],
                    vec![window("5h", 61.0), window("week", 12.0)],
                ),
                account(&["router"], Vec::new()),
            ],
            tokens: Vec::new(),
        };
        let now = 1_792_177_200;
        keep_in(&root, &report, now);
        // Within the span the numbers come back, past it nothing: an old
        // number about a limit window is worse than none.
        let read = cached_in(&root, FRESH, now + FRESH).expect("still fresh");
        assert_eq!(read.len(), 3);
        assert!(cached_in(&root, FRESH, now + FRESH + 1).is_none());
        // The second name of a subscription finds the same numbers.
        let numbers = read;
        let found = |name: &str| numbers_for(&numbers, "claude", name).expect(name);
        let said = |name: &str| deciding(found(name)).map(window_label);
        assert_eq!(said("bob").as_deref(), Some("88 % week"));
        assert_eq!(said("twin").as_deref(), Some("88 % week"));
        // Fuller in the five hours, far freer in the week: the week is
        // what a choice goes by, and what gets named. The five hours
        // stand second, for a tie.
        assert_eq!(said("department").as_deref(), Some("12 % week"));
        assert_eq!(fullness(found("department")), Some((12.0, 61.0)));
        assert_eq!(fullness(found("bob")), Some((88.0, 4.0)));
        assert_eq!(said("router"), None);
        assert_eq!(fullness(found("router")), None);
        // Only one window: it is the one that decides, week or not.
        let lone = account(&["lone"], vec![window("5h", 30.0)]);
        assert_eq!(
            deciding(&lone).map(window_label).as_deref(),
            Some("30 % 5h")
        );
        assert_eq!(fullness(&lone), Some((30.0, 30.0)));
        assert!(numbers_for(&numbers, "codex", "bob").is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn codex_limits_and_tokens_come_from_its_logs() {
        let dir = crate::testdir::root().join(format!("imkr-codex-{}", std::process::id()));
        let day = dir.join("2026/10/16");
        std::fs::create_dir_all(&day).unwrap();
        let now = 1_792_177_200;
        let line = |at: &str, input: u64, cached: u64, output: u64| {
            serde_json::json!({
                "timestamp": at,
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {"last_token_usage": {
                        "input_tokens": input, "cached_input_tokens": cached,
                        "output_tokens": output
                    }},
                    "rate_limits": {
                        "primary": {"used_percent": 7.0, "window_minutes": 300, "resets_at": now + 100},
                        "secondary": {"used_percent": 41.0, "window_minutes": 10080, "resets_at": now + 900},
                    }
                }
            })
            .to_string()
        };
        let text = [
            line("2026-10-16T18:00:00Z", 1000, 400, 50),
            line("2026-10-10T18:00:00Z", 5000, 0, 0),
        ]
        .join("\n");
        std::fs::write(day.join("rollout-a.jsonl"), text).unwrap();
        let (windows, at) = codex_limits(&dir).unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!((windows[0].label.as_str(), windows[0].used), ("5h", 7.0));
        assert_eq!((windows[1].label.as_str(), windows[1].used), ("week", 41.0));
        assert_eq!(
            at,
            parse_time("2026-10-10T18:00:00Z").unwrap(),
            "the last line"
        );
        // 1000 - 400 cached + 50 output within 5 hours; the older line only in 7 days.
        assert_eq!(codex_tokens(&dir, now, 5 * HOUR), 650);
        assert_eq!(codex_tokens(&dir, now, 7 * DAY), 5650);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
