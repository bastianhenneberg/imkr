//! What builds where, for `imkr builds`: which heavy runs go on which build
//! machine, what waits for a slot, how long each is expected to take and how
//! the last ones ended.
//!
//! imkr starts and queues nothing. The build tool writes what it does to
//! `$XDG_STATE_HOME/bau` (`~/.local/state/bau`) on the machine a run is
//! started from, one file per run (`runs/<id>.json`) and one per build
//! machine (`machines/<name>.json`), each replaced as a whole. imkr reads
//! them there, and `imkr ls --json` carries them on its first entry to the
//! user's other machines, which ask for that list every few seconds anyway:
//! no connection of its own, on any side.
//!
//! Whether a run still goes is only ever checked where it was started: a
//! process id says nothing on another machine, so it does not travel; what
//! was found (`State::Lost`) does.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};

/// How many runs are taken from a machine: those that go or wait, and the
/// last that ended. What travels every few seconds stays small.
const LIVE_KEPT: usize = 40;
const ENDED_KEPT: usize = 12;

/// What a run of unknown length counts for in the queue, as the build tool
/// has it.
const UNKNOWN_TAKES: u64 = 30 * 60;

/// A load measured longer ago says nothing about now.
const LOAD_COUNTS: u64 = 10 * 60;

/// A run whose process is gone without a word is listed this long.
const LOST_SHOWN: u64 = 24 * 60 * 60;

/// How long a text of the build tool may be.
const TEXT_MAX: usize = 60;

/// How much of a line the sidebar has room for, about.
const SIDEBAR: usize = 24;

/// How often the popup looks.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// What one machine knows of builds, as `imkr ls --json` carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Builds {
    #[serde(default)]
    pub machines: Vec<Machine>,
    #[serde(default)]
    pub runs: Vec<Run>,
    /// Files that could not be read as either.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unread: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A machine that builds, with its slots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub name: String,
    /// Its name in the status line, e.g. `cm`.
    #[serde(default, deserialize_with = "or_default")]
    pub short: String,
    /// How many runs go at once; 0 when unknown.
    #[serde(default, deserialize_with = "or_default")]
    pub slots: u32,
    #[serde(default, deserialize_with = "or_default")]
    pub cpus: u32,
    /// The one-minute load, and when it was measured.
    #[serde(default, deserialize_with = "whole")]
    pub load: Option<u32>,
    #[serde(default)]
    pub load_at: Option<u64>,
    /// Whether the tool got through to it; `None` when it did not try.
    #[serde(default)]
    pub reachable: Option<bool>,
}

/// A field the tool may write as null, which means unknown like a missing one.
fn or_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
    from: D,
) -> std::result::Result<T, D::Error> {
    Ok(Option::deserialize(from)?.unwrap_or_default())
}

/// A load as the tool writes it (`3.4`), in whole numbers.
fn whole<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<Option<u32>, D::Error> {
    Ok(Option::<f64>::deserialize(from)?.and_then(rounded))
}

fn rounded(load: f64) -> Option<u32> {
    format!("{load:.0}").parse().ok()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Running,
    Done,
    /// Its process ended without a word, found where it was started.
    Lost,
    /// A state of a newer build tool.
    #[default]
    #[serde(other)]
    Unknown,
}

/// A run of the build tool. Times are seconds since 1970, `expected` is a
/// duration in seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub machine: String,
    pub state: State,
    #[serde(default)]
    pub slot: Option<u32>,
    #[serde(default, deserialize_with = "or_default")]
    pub project: String,
    #[serde(default, deserialize_with = "or_default")]
    pub name: String,
    /// `like-ci`, `release`, `features` …
    #[serde(default, deserialize_with = "or_default")]
    pub kind: String,
    /// The pane it was started from, as an address.
    #[serde(default, deserialize_with = "or_default")]
    pub by: String,
    /// Its process on the machine it was started on, and when that started
    /// (`platform::started_at`), as a pid is given out again. Neither
    /// leaves that machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_start: Option<u64>,
    #[serde(default, deserialize_with = "or_default")]
    pub queued_at: u64,
    #[serde(default)]
    pub started_at: Option<u64>,
    #[serde(default)]
    pub expected: Option<u64>,
    /// Where it is, as far as its output tells, e.g. `Rust 4/6`.
    #[serde(default)]
    pub step: Option<String>,
    /// On this machine only because the one meant for it was out of reach.
    #[serde(default, deserialize_with = "or_default")]
    pub fallback: bool,
    #[serde(default)]
    pub ended_at: Option<u64>,
    #[serde(default)]
    pub exit: Option<i32>,
}

impl Run {
    fn live(&self) -> bool {
        matches!(self.state, State::Waiting | State::Running)
    }

    /// When it last did something, as far as is known.
    fn last_at(&self) -> u64 {
        self.ended_at.or(self.started_at).unwrap_or(self.queued_at)
    }

    /// What it is, for a row: project, kind, name and the session it was
    /// started from, each only where it says something new.
    fn what(&self) -> String {
        let session = self
            .by
            .split_once(':')
            .map_or(self.by.as_str(), |(_, rest)| rest);
        let session = session.split('/').next().unwrap_or_default();
        let mut said: Vec<&str> = Vec::new();
        for part in [&self.project, &self.kind, &self.name, session] {
            if !part.is_empty() && !said.contains(&part) {
                said.push(part);
            }
        }
        let mut what = said.join(" · ");
        if self.fallback {
            what.push_str(" · fallback");
        }
        what
    }
}

/// Where the build tool of this machine writes.
fn dir() -> Result<PathBuf> {
    Ok(crate::persist::state_dir()?.with_file_name("bau"))
}

/// Every `*.json` in `dir` read as a `T`, and how many could not be.
fn read_all<T: DeserializeOwned>(dir: &Path) -> (Vec<T>, usize) {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    let mut unread = 0;
    let read = paths
        .into_iter()
        .filter_map(|path| match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text)
                .inspect_err(|_| unread += 1)
                .ok(),
            // Taken away meanwhile: the tool clears old runs.
            Err(_) => None,
        })
        .collect();
    (read, unread)
}

/// What the build tool wrote to `dir`, as of `now`; `None` where there is
/// none. A run that should go but whose process `alive` (pid, its start)
/// does not find is lost.
fn load(dir: &Path, now: u64, alive: impl Fn(u32, Option<u64>) -> bool) -> Option<Builds> {
    if !dir.is_dir() {
        return None;
    }
    let (machines, bad_machines) = read_all::<Machine>(&dir.join("machines"));
    let (mut runs, bad_runs) = read_all::<Run>(&dir.join("runs"));
    for run in &mut runs {
        if run.live() && run.pid.is_some_and(|pid| !alive(pid, run.pid_start)) {
            run.state = State::Lost;
        }
        run.pid = None;
        run.pid_start = None;
    }
    let mut builds = Builds {
        machines,
        runs,
        unread: bad_machines + bad_runs,
    };
    builds.tidy(now);
    Some(builds)
}

/// What the build tool of this machine wrote, with the load of this machine
/// as it is now.
pub fn here() -> Option<Builds> {
    let now = crate::feed::unix_now();
    let mut builds = load(&dir().ok()?, now, |pid, start| {
        crate::platform::parent_and_name(pid).is_some()
            && match (start, crate::platform::started_at(pid)) {
                (Some(noted), Some(found)) => noted == found,
                _ => true,
            }
    })?;
    let own = crate::protocol::machine_name();
    if let Some(machine) = builds.machines.iter_mut().find(|m| m.name == own)
        && let Some(load) = crate::platform::load().and_then(rounded)
    {
        machine.load = Some(load);
        machine.load_at = Some(now);
    }
    Some(builds)
}

/// For `imkr ls --json`: this machine's builds on the first session listed.
pub fn tell(sessions: &mut [crate::protocol::SessionInfo]) {
    if let Some(first) = sessions.first_mut() {
        first.builds = here();
    }
}

/// `text` on one line without control characters, shortened: it comes from
/// a file, maybe of another machine, and goes to a terminal.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(TEXT_MAX)
        .collect()
}

impl Builds {
    /// Cleans every text and keeps the runs worth showing, in order: those
    /// that go by slot, those that wait as the tool takes them (the time
    /// they joined plus what they are expected to take), the ended ones
    /// newest first.
    fn tidy(&mut self, now: u64) {
        for m in &mut self.machines {
            m.name = plain(&m.name);
            m.short = plain(&m.short);
        }
        self.machines.sort_by(|a, b| a.name.cmp(&b.name));
        for r in &mut self.runs {
            for text in [
                &mut r.id,
                &mut r.machine,
                &mut r.project,
                &mut r.name,
                &mut r.kind,
                &mut r.by,
            ] {
                *text = plain(text);
            }
            r.step = r.step.as_deref().map(plain).filter(|s| !s.is_empty());
        }
        let (mut live, mut ended): (Vec<Run>, Vec<Run>) = std::mem::take(&mut self.runs)
            .into_iter()
            .partition(Run::live);
        live.sort_by_key(|r| match r.state {
            State::Running => (0, u64::from(r.slot.unwrap_or(u32::MAX))),
            _ => (
                1,
                r.queued_at
                    .saturating_add(r.expected.unwrap_or(UNKNOWN_TAKES)),
            ),
        });
        live.truncate(LIVE_KEPT);
        ended.retain(|r| match r.state {
            State::Done => true,
            State::Lost => now.saturating_sub(r.last_at()) < LOST_SHOWN,
            _ => false,
        });
        ended.sort_by_key(|r| std::cmp::Reverse(r.last_at()));
        ended.truncate(ENDED_KEPT);
        live.append(&mut ended);
        self.runs = live;
    }

    /// What several machines know, as one: each build machine once, with
    /// the load measured last, each run once.
    fn join(sources: Vec<Builds>, now: u64) -> Builds {
        let mut all = Builds::default();
        let mut seen = HashSet::new();
        for source in sources {
            all.unread += source.unread;
            for machine in source.machines {
                match all.machines.iter_mut().find(|m| m.name == machine.name) {
                    Some(known) if known.load_at >= machine.load_at => {}
                    Some(known) => *known = machine,
                    None => all.machines.push(machine),
                }
            }
            for run in source.runs {
                if seen.insert(run.id.clone()) {
                    all.runs.push(run);
                }
            }
        }
        // A machine only a run names still has a line.
        for run in all.runs.iter().filter(|r| r.live()) {
            if !all.machines.iter().any(|m| m.name == run.machine) {
                all.machines.push(Machine {
                    name: run.machine.clone(),
                    ..Machine::default()
                });
            }
        }
        all.tidy(now);
        all
    }

    fn running<'a>(&'a self, machine: &'a str) -> impl Iterator<Item = &'a Run> {
        self.runs
            .iter()
            .filter(move |r| r.state == State::Running && r.machine == machine)
    }

    fn waiting(&self) -> impl Iterator<Item = &Run> {
        self.runs.iter().filter(|r| r.state == State::Waiting)
    }

    /// The machine with the most load for its processors, with that load.
    fn busiest(&self, now: u64) -> Option<(&Machine, u32)> {
        self.machines
            .iter()
            .filter_map(|m| Some((m, m.fresh_load(now)?)))
            .max_by_key(|(m, load)| u64::from(*load) * 1000 / u64::from(m.cpus.max(1)))
    }

    /// The lines for the sidebar and the bar: the first says it all, as the
    /// bar shows only that one; where the sidebar would cut it, a second one
    /// has its end. None without a build machine.
    fn status(&self, now: u64) -> Vec<String> {
        if self.machines.is_empty() {
            return Vec::new();
        }
        let slots: Vec<String> = self
            .machines
            .iter()
            .map(|m| format!("{} {}", m.label(), m.stands(self.running(&m.name).count())))
            .collect();
        let mut rest = Vec::new();
        let waiting = self.waiting().count();
        if waiting > 0 {
            rest.push(format!("{waiting} waiting"));
        }
        if let Some((machine, load)) = self.busiest(now) {
            rest.push(format!("load {load} {}", machine.label()));
        }
        let first = [slots, rest.clone()].concat().join(" · ");
        if first.chars().count() <= SIDEBAR || rest.is_empty() {
            return vec![first];
        }
        vec![first, rest.join(" · ")]
    }

    /// The rows of the popup, at most `width` wide.
    fn rows(&self, now: u64, width: usize) -> Vec<Row> {
        let mut rows = Vec::new();
        for m in &self.machines {
            let running: Vec<&Run> = self.running(&m.name).collect();
            let mut head = format!("{}  {}", m.name, m.taken(running.len()));
            if let Some(load) = m.fresh_load(now) {
                let _ = write!(head, "  load {load}");
                if m.cpus > 0 {
                    let _ = write!(head, " on {} cores", m.cpus);
                }
                let age = now.saturating_sub(m.load_at.unwrap_or(now));
                if age >= 60 {
                    let _ = write!(head, ", {} ago", span(age));
                }
            }
            let tone = if m.reachable == Some(false) {
                head.push_str("  out of reach");
                Tone::Bad
            } else {
                Tone::Head
            };
            rows.push(Row::new(tone, head));
            for run in &running {
                let slot = run.slot.map_or_else(|| "·".to_owned(), |s| s.to_string());
                let gone = now.saturating_sub(run.started_at.unwrap_or(now));
                let (tone, time) = match run.expected {
                    Some(all) if gone > all => (
                        Tone::Late,
                        format!(
                            "{} of ~{}, {} over",
                            span(gone),
                            span(all),
                            span(gone - all)
                        ),
                    ),
                    Some(all) => (
                        Tone::Plain,
                        format!(
                            "{} of ~{}, {} left",
                            span(gone),
                            span(all),
                            span(all - gone)
                        ),
                    ),
                    None => (Tone::Plain, format!("for {}", span(gone))),
                };
                let step = run
                    .step
                    .as_ref()
                    .map_or_else(String::new, |step| format!(" · {step}"));
                rows.push(Row::new(
                    tone,
                    format!(
                        "  {slot} {} {time}{step} · {}",
                        bar(gone, run.expected),
                        run.what()
                    ),
                ));
            }
            // Slots nobody has, by number.
            let slots = if m.reachable == Some(false) {
                0
            } else {
                m.slots
            };
            for slot in 1..=slots {
                if running.iter().all(|r| r.slot != Some(slot)) && running.len() < m.slots as usize
                {
                    rows.push(Row::new(Tone::Quiet, format!("  {slot} free")));
                }
            }
        }
        let waiting: Vec<&Run> = self.waiting().collect();
        if !waiting.is_empty() {
            rows.push(Row::new(Tone::Plain, String::new()));
            rows.push(Row::new(Tone::Head, format!("Waiting  {}", waiting.len())));
        }
        for run in waiting {
            let mut row = format!(
                "  {} for {}",
                run.machine,
                span(now.saturating_sub(run.queued_at))
            );
            if let Some(expected) = run.expected {
                let _ = write!(row, ", takes ~{}", span(expected));
            }
            let _ = write!(row, " · {}", run.what());
            rows.push(Row::new(Tone::Plain, row));
        }
        let ended: Vec<&Run> = self.runs.iter().filter(|r| !r.live()).collect();
        if !ended.is_empty() {
            rows.push(Row::new(Tone::Plain, String::new()));
            rows.push(Row::new(Tone::Head, "Finished".into()));
        }
        for run in ended {
            rows.push(run.ended_row());
        }
        if self.unread > 0 {
            rows.push(Row::new(Tone::Plain, String::new()));
            rows.push(Row::new(
                Tone::Late,
                format!("{} files of the build tool could not be read", self.unread),
            ));
        }
        for row in &mut rows {
            if row.text.chars().count() > width {
                row.text = row.text.chars().take(width.saturating_sub(1)).collect();
                row.text.push('…');
            }
        }
        rows
    }
}

impl Machine {
    fn label(&self) -> &str {
        if self.short.is_empty() {
            &self.name
        } else {
            &self.short
        }
    }

    /// `running` of its slots, `1/2`; without known slots just the number.
    fn taken(&self, running: usize) -> String {
        match self.slots {
            0 => running.to_string(),
            slots => format!("{running}/{slots}"),
        }
    }

    /// `taken` for the status line, or that the machine is off.
    fn stands(&self, running: usize) -> String {
        if self.reachable == Some(false) {
            "off".to_owned()
        } else {
            self.taken(running)
        }
    }

    fn fresh_load(&self, now: u64) -> Option<u32> {
        self.load
            .filter(|_| now.saturating_sub(self.load_at.unwrap_or(0)) <= LOAD_COUNTS)
    }
}

impl Run {
    /// How it ended: `✓ 12:55 kiserver 18m of ~20m · project · like-ci`.
    fn ended_row(&self) -> Row {
        let (tone, mark, end) = match (self.state, self.exit) {
            (State::Lost, _) => (Tone::Late, '?', " stopped without a result".to_owned()),
            (_, Some(0)) => (Tone::Good, '✓', String::new()),
            (_, Some(code)) => (Tone::Bad, '✗', format!(" exit {code}")),
            (_, None) => (Tone::Late, '?', " no result".to_owned()),
        };
        let mut row = format!("  {mark}");
        if let Some(at) = crate::protocol::chrono_like(self.last_at()) {
            let _ = write!(row, " {at}");
        }
        let _ = write!(row, " {}{end}", self.machine);
        if let (Some(start), Some(end)) = (self.started_at, self.ended_at) {
            let _ = write!(row, " {}", span(end.saturating_sub(start)));
            if let Some(expected) = self.expected {
                let _ = write!(row, " of ~{}", span(expected));
            }
        }
        let _ = write!(row, " · {}", self.what());
        Row::new(tone, row)
    }
}

/// `45s`, `12m`, `1h05m`.
fn span(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        _ => format!("{}h{:02}m", secs / 3600, secs % 3600 / 60),
    }
}

/// How far a run is that has gone for `gone` of `expected` seconds.
fn bar(gone: u64, expected: Option<u64>) -> String {
    const WIDTH: u64 = 10;
    let full = match expected {
        Some(all) if all > 0 => (gone.saturating_mul(WIDTH) / all).min(WIDTH),
        Some(_) => WIDTH,
        None => 0,
    };
    (0..WIDTH)
        .map(|i| if i < full { '█' } else { '░' })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Head,
    Plain,
    Quiet,
    Good,
    Bad,
    Late,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    tone: Tone,
    text: String,
}

impl Row {
    fn new(tone: Tone, text: String) -> Self {
        Self { tone, text }
    }

    /// The row in the terminal's own colours.
    fn drawn(&self) -> String {
        let code = match self.tone {
            Tone::Head => "1",
            Tone::Plain => return self.text.clone(),
            Tone::Quiet => "2",
            Tone::Good => "32",
            Tone::Bad => "31",
            Tone::Late => "33",
        };
        format!("\x1b[{code}m{}\x1b[0m", self.text)
    }
}

/// What this machine knows and what its watcher last heard of the others,
/// and the machines that did not answer, each with why.
#[derive(Debug, Default, Serialize)]
struct Seen {
    #[serde(flatten)]
    builds: Builds,
    silent: Vec<(String, String)>,
}

fn seen(own: Option<Builds>, hosts: crate::feed::HostSessions, now: u64) -> Seen {
    let mut silent = Vec::new();
    let mut sources: Vec<Builds> = own.into_iter().collect();
    for (host, sessions) in hosts {
        match sessions {
            Ok(sessions) => sources.extend(sessions.into_iter().find_map(|s| s.builds)),
            Err(why) => silent.push((host, crate::protocol::short_problem(&why))),
        }
    }
    Seen {
        builds: Builds::join(sources, now),
        silent,
    }
}

fn look(now: u64) -> Seen {
    let hosts = crate::feed::latest().and_then(|found| found.hosts);
    seen(here(), hosts.unwrap_or_default(), now)
}

impl Seen {
    fn rows(&self, now: u64, width: usize) -> Vec<Row> {
        let rows = self.builds.rows(now, width);
        if !rows.is_empty() {
            return rows;
        }
        let mut rows = vec![Row::new(Tone::Plain, "no builds known here".into())];
        for (host, why) in &self.silent {
            rows.push(Row::new(Tone::Quiet, format!("  {host}: {why}")));
        }
        rows
    }
}

/// `imkr builds [--status | --json | --follow]`.
pub fn cli(args: &[String]) -> Result<()> {
    let now = crate::feed::unix_now();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {
            let width = crossterm::terminal::size().map_or(100, |(w, _)| usize::from(w));
            for row in look(now).rows(now, width) {
                println!("{}", row.text);
            }
        }
        // Nothing to say is no line, and no failure: the plugin runs on
        // machines that know of no builds too.
        ["--status"] => {
            for line in look(now).builds.status(now) {
                println!("{line}");
            }
        }
        ["--json"] => println!("{}", serde_json::to_string(&look(now))?),
        ["--follow"] => follow(),
        _ => bail!("usage: imkr builds [--status | --json | --follow]"),
    }
    Ok(())
}

/// The screen of the popup: the rows from `top` on that fit, and how many
/// more there are.
fn screen(rows: &[Row], top: usize, height: usize) -> String {
    let below = rows.len().saturating_sub(top + height);
    let shown = if below > 0 {
        height.saturating_sub(1)
    } else {
        height
    };
    let mut lines: Vec<String> = rows.iter().skip(top).take(shown).map(Row::drawn).collect();
    if below > 0 {
        lines.push(format!("\x1b[2m↓ {} more · j/k\x1b[0m", below + 1));
    }
    format!("\x1b[H\x1b[2J{}", lines.join("\r\n"))
}

/// Shows the builds until `q` or Esc, drawn again when they change.
fn follow() {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
    let raw = crossterm::terminal::enable_raw_mode().is_ok();
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "\x1b[?25l");
    let mut top = 0usize;
    let mut shown = String::new();
    loop {
        let (width, height) = crossterm::terminal::size().unwrap_or((100, 30));
        let (width, height) = (usize::from(width), usize::from(height).max(2));
        let now = crate::feed::unix_now();
        let rows = look(now).rows(now, width);
        top = top.min(rows.len().saturating_sub(height));
        let screen = screen(&rows, top, height);
        if screen != shown {
            if write!(out, "{screen}").and_then(|()| out.flush()).is_err() {
                break;
            }
            shown = screen;
        }
        if !raw {
            std::thread::sleep(LOOK_EVERY);
            continue;
        }
        if !crossterm::event::poll(LOOK_EVERY).unwrap_or(false) {
            continue;
        }
        let Ok(Event::Key(key)) = crossterm::event::read() else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => break,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            KeyCode::Down | KeyCode::Char('j') => top += 1,
            KeyCode::Up | KeyCode::Char('k') => top = top.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => top += height - 1,
            KeyCode::PageUp => top = top.saturating_sub(height - 1),
            KeyCode::Home | KeyCode::Char('g') => top = 0,
            KeyCode::End | KeyCode::Char('G') => top = rows.len(),
            _ => {}
        }
    }
    let _ = write!(out, "\x1b[?25h");
    if raw {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SessionInfo;

    const NOW: u64 = 1_798_632_000;

    /// A world of the build tool: `(file, content)` under `name`.
    fn world(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = crate::testdir::root().join("builds").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["runs", "machines"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        for (file, text) in files {
            std::fs::write(dir.join(file), text).unwrap();
        }
        dir
    }

    fn machine(name: &str, short: &str, slots: u32, cpus: u32, load: u32) -> Machine {
        Machine {
            name: name.into(),
            short: short.into(),
            slots,
            cpus,
            load: Some(load),
            load_at: Some(NOW),
            reachable: None,
        }
    }

    fn run(id: &str, machine: &str, state: State) -> Run {
        Run {
            id: id.into(),
            machine: machine.into(),
            state,
            project: "manager".into(),
            kind: "like-ci".into(),
            queued_at: NOW - 900,
            ..Run::default()
        }
    }

    fn running(id: &str, machine: &str, slot: u32, gone: u64, expected: u64) -> Run {
        Run {
            slot: Some(slot),
            started_at: Some(NOW - gone),
            expected: Some(expected),
            ..run(id, machine, State::Running)
        }
    }

    fn sample() -> Builds {
        let mut builds = Builds {
            machines: vec![
                machine("macmachine", "mac", 1, 10, 2),
                machine("codingmachine", "cm", 1, 16, 34),
                machine("kiserver", "ki", 2, 12, 6),
            ],
            runs: vec![
                run("w1", "kiserver", State::Waiting),
                running("r1", "codingmachine", 1, 720, 1200),
                running("r2", "kiserver", 2, 1500, 1200),
                running("r3", "kiserver", 1, 60, 1200),
                run("w2", "kiserver", State::Waiting),
                run("w3", "macmachine", State::Waiting),
            ],
            unread: 0,
        };
        builds.tidy(NOW);
        builds
    }

    fn texts(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn reads_what_the_tool_wrote_and_counts_what_it_cannot() {
        let dir = world(
            "reads",
            &[
                (
                    "machines/kiserver.json",
                    r#"{"version":1,"name":"kiserver","short":"ki","slots":2,"cpus":12,"load":3.6,"load_at":1798632000,"new":true}"#,
                ),
                (
                    "runs/a.json",
                    r#"{"version":1,"id":"a","machine":"kiserver","slot":null,"state":"waiting","project":"x","queued_at":5,"started_at":null,"expected":null,"ended_at":null,"exit":null}"#,
                ),
                ("runs/half.json", r#"{"id":"b","mach"#),
                ("runs/c.json.new", "being written"),
            ],
        );
        let builds = load(&dir, NOW, |_, _| true).unwrap();
        assert_eq!(builds.machines[0].load, Some(4));
        assert_eq!(builds.runs.len(), 1);
        assert_eq!(builds.runs[0].state, State::Waiting);
        assert_eq!(builds.unread, 1);
        assert_eq!(load(&dir.join("nowhere"), NOW, |_, _| true), None);
    }

    /// The tool writes null for what it does not know yet, such as the cores
    /// of a machine nothing ran on so far.
    #[test]
    fn null_is_unknown_and_costs_no_file() {
        let dir = world(
            "null",
            &[
                (
                    "machines/kiserver.json",
                    r#"{"version":1,"name":"kiserver","short":"ki","slots":2,"cpus":null,"jobs":6,"reachable":null,"load":null,"load_at":null}"#,
                ),
                (
                    "machines/bare.json",
                    r#"{"name":"bare","short":null,"slots":null,"cpus":null}"#,
                ),
                (
                    "runs/a.json",
                    r#"{"id":"a","machine":"kiserver","state":"waiting","slot":null,"project":null,"name":null,"kind":null,"by":null,"pid":null,"pid_start":null,"queued_at":null,"step":null,"fallback":null}"#,
                ),
            ],
        );
        let builds = load(&dir, NOW, |_, _| true).unwrap();
        assert_eq!(builds.unread, 0);
        assert_eq!(builds.machines.len(), 2);
        assert_eq!(builds.runs.len(), 1);
        assert_eq!(builds.status(NOW)[0], "bare 0 · ki 0/2 · 1 waiting");
    }

    /// A killed run writes no end. Only the machine it was started on can
    /// tell: what travels has no pid, but the finding.
    #[test]
    fn a_run_whose_process_is_gone_is_lost_and_its_pid_stays_here() {
        let going = r#"{"id":"a","machine":"ki","state":"running","pid":7,"pid_start":99,"queued_at":1798631000}"#;
        let killed =
            r#"{"id":"b","machine":"ki","state":"running","pid":8,"queued_at":1798631000}"#;
        let ended =
            r#"{"id":"c","machine":"ki","state":"done","pid":9,"exit":0,"ended_at":1798631500}"#;
        let dir = world(
            "lost",
            &[
                ("runs/a.json", going),
                ("runs/b.json", killed),
                ("runs/c.json", ended),
            ],
        );
        let builds = load(&dir, NOW, |pid, start| pid == 7 && start == Some(99)).unwrap();
        let state = |id: &str| builds.runs.iter().find(|r| r.id == id).unwrap().state;
        assert_eq!(state("a"), State::Running);
        assert_eq!(state("b"), State::Lost);
        assert_eq!(state("c"), State::Done);
        let sent = serde_json::to_string(&builds).unwrap();
        assert!(!sent.contains("pid"), "{sent}");
        assert!(sent.contains(r#""state":"lost""#), "{sent}");
    }

    #[test]
    fn the_status_line_says_it_all_and_its_end_again_for_the_sidebar() {
        assert_eq!(
            sample().status(NOW),
            [
                "cm 1/1 · ki 2/2 · mac 0/1 · 3 waiting · load 34 cm",
                "3 waiting · load 34 cm"
            ]
        );
        // One machine fits the sidebar: said once.
        let mut one = sample();
        one.machines.truncate(1);
        one.runs.clear();
        assert_eq!(one.status(NOW), ["cm 0/1 · load 34 cm"]);
        // A load from long ago is not the load now.
        assert_eq!(one.status(NOW + LOAD_COUNTS + 1), ["cm 0/1"]);
    }

    #[test]
    fn without_a_build_machine_the_status_says_nothing() {
        let nothing = seen(None, Vec::new(), NOW);
        assert_eq!(nothing.builds.status(NOW), Vec::<String>::new());
        assert_eq!(texts(&nothing.rows(NOW, 80)), ["no builds known here"]);
    }

    /// Two machines start runs on the same one: it is there once, with the
    /// load measured last, and a run both tell of counts once.
    #[test]
    fn what_two_machines_know_becomes_one_list() {
        let mut old = sample();
        old.machines.retain(|m| m.name == "kiserver");
        old.machines[0].load = Some(1);
        old.machines[0].load_at = Some(NOW - 300);
        old.runs = vec![
            running("r3", "kiserver", 1, 60, 1200),
            running("r9", "elsewhere", 1, 60, 1200),
        ];
        for sources in [vec![old.clone(), sample()], vec![sample(), old]] {
            let all = Builds::join(sources, NOW);
            let ki: Vec<_> = all
                .machines
                .iter()
                .filter(|m| m.name == "kiserver")
                .collect();
            assert_eq!(ki.len(), 1);
            assert_eq!(ki[0].load, Some(6));
            assert_eq!(all.runs.iter().filter(|r| r.id == "r3").count(), 1);
            // Named by a run alone, without slots.
            assert!(
                all.status(NOW)[0].contains("elsewhere 1 ·"),
                "{:?}",
                all.status(NOW)
            );
        }
    }

    /// The laptop shows what came along with the coding machine's sessions;
    /// once that one is not heard from, nothing stands as if it were new.
    #[test]
    fn a_machine_not_heard_from_leaves_no_old_builds_behind() {
        let far = SessionInfo {
            builds: Some(sample()),
            ..SessionInfo::default()
        };
        let hosts = vec![("codingmachine".to_owned(), Ok(vec![far]))];
        let found = crate::feed::Found {
            hosts: Some(hosts),
            hosts_at: NOW,
            ..crate::feed::Found::default()
        };
        let at = |now: u64| {
            let hosts = found.clone().counting(true, now).hosts.unwrap();
            seen(None, hosts, now)
        };
        assert_eq!(at(NOW).builds.status(NOW), sample().status(NOW));
        let later = at(NOW + 31);
        assert_eq!(later.builds.status(NOW + 31), Vec::<String>::new());
        assert_eq!(
            texts(&later.rows(NOW + 31, 80)),
            ["no builds known here", "  codingmachine: no news"]
        );
    }

    #[test]
    fn the_popup_shows_slots_what_is_left_what_is_over_and_the_queue() {
        let mut builds = sample();
        builds.runs.push(Run {
            started_at: Some(NOW - 5000),
            ended_at: Some(NOW - 4400),
            exit: Some(101),
            by: "codingmachine:web/0".into(),
            ..run("d1", "kiserver", State::Done)
        });
        let rows = builds.rows(NOW, 100);
        let text = texts(&rows).join("\n");
        for want in [
            "codingmachine  1/1  load 34 on 16 cores\n  1 ██████░░░░ 12m of ~20m, 8m left · manager · like-ci",
            "  1 ░░░░░░░░░░ 1m of ~20m, 19m left · manager · like-ci\n  2 ██████████ 25m of ~20m, 5m over",
            "macmachine  0/1  load 2 on 10 cores\n  1 free",
            "Waiting  3\n  kiserver for 15m · manager · like-ci",
            " kiserver exit 101 10m · manager · like-ci · web",
        ] {
            assert!(text.contains(want), "no {want:?} in\n{text}");
        }
        assert!(
            builds
                .rows(NOW, 30)
                .iter()
                .all(|r| r.text.chars().count() <= 30)
        );
        // More than fits says so, and scrolling reaches the end.
        assert!(screen(&rows, 0, 5).ends_with(&format!("↓ {} more · j/k\x1b[0m", rows.len() - 4)));
        assert!(screen(&rows, rows.len() - 5, 5).contains("exit 101"));
    }

    /// The build machine is off: said in the line and the popup, with the
    /// run that went elsewhere for it.
    #[test]
    fn a_machine_out_of_reach_is_off_and_the_fallback_says_so() {
        let mut builds = sample();
        builds.runs.retain(|r| r.machine == "codingmachine");
        builds.runs[0].fallback = true;
        builds.runs[0].step = Some("Rust 4/6".into());
        let ki = builds
            .machines
            .iter_mut()
            .find(|m| m.short == "ki")
            .unwrap();
        (ki.reachable, ki.load) = (Some(false), None);
        assert_eq!(
            builds.status(NOW)[0],
            "cm 1/1 · ki off · mac 0/1 · load 34 cm"
        );
        let rows = builds.rows(NOW, 100);
        assert!(rows.contains(&Row::new(Tone::Bad, "kiserver  0/2  out of reach".into())));
        let text = texts(&rows).join("\n");
        assert!(
            text.contains("8m left · Rust 4/6 · manager · like-ci · fallback"),
            "{text}"
        );
        assert!(
            !text.contains("kiserver  0/2  out of reach\n  1 free"),
            "{text}"
        );
    }

    #[test]
    fn text_from_a_file_cannot_steer_the_terminal() {
        let mut far = sample();
        far.machines[0].short = "c\x1b[2Jm".into();
        far.runs[0].project = "\x1b]52;c;eA==\x07x\ny".into();
        let all = Builds::join(vec![far], NOW);
        assert!(all.status(NOW)[0].starts_with("c[2Jm 1/1"));
        assert!(
            all.rows(NOW, 200)
                .iter()
                .all(|r| !r.text.chars().any(char::is_control))
        );
    }

    /// An imkr from before lists no `builds`, and skips the field of a new
    /// one like any it does not know.
    #[test]
    fn builds_travel_on_a_session_and_old_entries_have_none() {
        let sent = serde_json::to_string(&SessionInfo {
            builds: Some(sample()),
            ..SessionInfo::default()
        })
        .unwrap();
        let back: SessionInfo = serde_json::from_str(&sent).unwrap();
        assert_eq!(back.builds, Some(sample()));
        let old: SessionInfo =
            serde_json::from_str(r#"{"name":"a","panes":1,"windows":1}"#).unwrap();
        assert_eq!(old.builds, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("builds"));
    }
}
