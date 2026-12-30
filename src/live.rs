//! The apps' live connection: a paired phone keeps `GET /api/events` open
//! on `imkr remote` and gets each notification the moment it happens, with
//! no push distributor on the phone.
//!
//! The events are the ones `push::send` sends to `UnifiedPush`, decided at
//! the same place (`App::push`), and the same bytes (`Event::for_device`).
//! The server that sees an event and `imkr remote` are different processes,
//! so `push::send` appends the event to a spool file in the state dir
//! (`spool`) and every live connection reads it from there.
//!
//! Each spooled event has an id that only grows: the larger of the last id
//! plus one and the time in milliseconds. It survives restarts of the
//! server, of `imkr remote` and the loss of the file. A phone that comes
//! back says the last id it got (`Last-Event-ID`) and gets what came after,
//! once. The same id goes to its `UnifiedPush` endpoint, so a phone with
//! both shows each event once.
//!
//! The answer is Server-Sent Events: `event: ready` with the id the phone
//! is at, then `event: notice` with the event, and a comment line every
//! `HEARTBEAT`, by which both ends see that the other is gone.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::locks::Recover;

/// How many events the spool keeps for phones that were away.
const KEEP: usize = 64;
/// How old an event may be and still reach a phone that comes back: the
/// `TTL` a push server gets (`push::post_to_device`).
const REPLAY_FOR: Duration = Duration::from_hours(24);
/// How often a quiet connection says it is still there. `NetBird` keeps
/// its tunnel open by itself (`WireGuard` keepalive every 25 s), and inside
/// it nothing drops an idle connection, so this only has to show a dead
/// end soon enough: the app gives up after `HEARTBEAT` × 2.5 of silence.
/// A minute wakes the phone's radio rarely.
pub const HEARTBEAT: Duration = Duration::from_secs(60);
/// How often the spool and the devices are looked at for changes.
const WATCH_EVERY: Duration = Duration::from_millis(500);
/// How often a quiet connection looks whether the phone is still there
/// (`serve`'s `go_on`): without a write, so the radio stays asleep.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// One event in the spool, and as a machine hands it to the one a phone
/// is paired with (`tell_events`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spooled {
    id: u64,
    /// Seconds since 1970.
    at: u64,
    kind: String,
    /// `Event::for_device`, its id included.
    device: serde_json::Value,
}

fn spool_path(dir: &Path) -> PathBuf {
    dir.join("live-events.jsonl")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn load(dir: &Path) -> Vec<Spooled> {
    std::fs::read_to_string(spool_path(dir))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// Holds the spool's lock until dropped: servers of several sessions
/// write the spool and the relay's marks.
fn locked(dir: &Path) -> Result<std::fs::File> {
    crate::platform::lock_file(&dir.join("live-events.lock"), true)
        .context("cannot lock the live events")?
        .context("a waiting lock is always taken")
}

/// Adds an event of `kind` that happened `at` to `events`, with the next
/// id, which `device` gets too; gives the id.
fn append(events: &mut Vec<Spooled>, kind: &str, at: u64, mut device: serde_json::Value) -> u64 {
    let last = events.last().map_or(0, |e| e.id);
    let id = (last + 1).max(now_ms());
    device["id"] = id.into();
    events.push(Spooled {
        id,
        at,
        kind: kind.to_owned(),
        device,
    });
    id
}

/// Writes the newest `KEEP` of `events` as the spool.
fn save(dir: &Path, events: &[Spooled]) -> Result<()> {
    let from = events.len().saturating_sub(KEEP);
    let mut text = String::new();
    for e in &events[from..] {
        text.push_str(&serde_json::to_string(e)?);
        text.push('\n');
    }
    crate::remote::write_private(&spool_path(dir), text.as_bytes())
}

/// Appends `event` to the spool in `dir` for the live connections and
/// gives its id. Servers of several sessions write it, so under a lock.
pub fn spool(dir: &Path, event: &crate::push::Event) -> Result<u64> {
    let _lock = locked(dir)?;
    let mut events = load(dir);
    let id = append(
        &mut events,
        &event.kind,
        crate::remote::now(),
        event.for_device(),
    );
    save(dir, &events)?;
    Ok(id)
}

// --- Events of other machines ---
//
// A phone is paired with one machine. The others' agents reach it through
// that one: it lists their sessions every few seconds anyway, through ssh
// (`client::remote_sessions_asking`), and their events ride along on the
// same answer. The machine asked spools its events as if a phone were
// paired with it, and hands those after the id the paired machine names
// (`EVENTS_ENV`) on the first session it lists (`tell_events`). The paired
// machine spools them anew, with the host they came from, and pushes them
// to its devices (`relay`). How far it got with each machine is kept in
// the state dir, under the spool's lock: several servers ask the same
// machine, and each event goes out once, also after a restart or a
// machine that was away. One seen the first time gives nothing old.

/// Set on `imkr ls --json` by a machine a phone is paired with: the id of
/// the last event of this machine it took.
pub const EVENTS_ENV: &str = "IMKR_EVENTS_AFTER";

/// Touched when a paired machine asks for the events here: while it is
/// recent, this machine spools them without a phone of its own.
fn asked_path(dir: &Path) -> PathBuf {
    dir.join("live-asked")
}

/// How far the events of each other machine were taken, by host.
fn taken_path(dir: &Path) -> PathBuf {
    dir.join("live-taken.json")
}

fn load_taken(dir: &Path) -> std::collections::BTreeMap<String, u64> {
    std::fs::read_to_string(taken_path(dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Whether events go into the spool here: a phone is paired here, or a
/// machine with one asked for them within `REPLAY_FOR`.
pub fn wanted() -> bool {
    crate::remote::any_device() || crate::persist::state_dir().is_ok_and(|dir| asked_lately(&dir))
}

fn asked_lately(dir: &Path) -> bool {
    std::fs::metadata(asked_path(dir))
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < REPLAY_FOR))
}

/// For `imkr ls --json`: the id of the newest event here on the first
/// session, by which the asking machine sees that it may ask for them;
/// with `EVENTS_ENV` also the events after the id it names, the ones it
/// relayed itself left out.
pub fn tell_events(sessions: &mut [crate::protocol::SessionInfo]) {
    if let Ok(dir) = crate::persist::state_dir() {
        tell_events_in(&dir, sessions, std::env::var(EVENTS_ENV).ok().as_deref());
    }
}

fn tell_events_in(dir: &Path, sessions: &mut [crate::protocol::SessionInfo], after: Option<&str>) {
    let Some(first) = sessions.first_mut() else {
        return;
    };
    let events = load(dir);
    first.events_at = Some(events.last().map_or(0, |e| e.id));
    let Some(after) = after else {
        return;
    };
    // Touched at most once a minute: every server there asks every 5 s.
    let stale = std::fs::metadata(asked_path(dir))
        .and_then(|m| m.modified())
        .map_or(true, |at| {
            at.elapsed().is_ok_and(|age| age > Duration::from_secs(60))
        });
    if stale && let Err(e) = crate::remote::write_private(&asked_path(dir), b"") {
        eprintln!("cannot note the relay's ask: {e:#}");
    }
    let Ok(after) = after.parse::<u64>() else {
        return;
    };
    let oldest = crate::remote::now().saturating_sub(REPLAY_FOR.as_secs());
    first.events = events
        .into_iter()
        .filter(|e| e.id > after && e.at >= oldest && e.device.get("host").is_none())
        .collect();
}

/// The `EVENTS_ENV` value to ask `host` with: the id taken from it last.
/// Nothing while no phone is paired here, and nothing for a machine that
/// never said it has events (an older imkr, whose gate would refuse it).
pub fn asking_after(host: &str) -> Option<String> {
    if !crate::remote::any_device() {
        return None;
    }
    let dir = crate::persist::state_dir().ok()?;
    load_taken(&dir).get(host).map(u64::to_string)
}

/// `host` did not answer an ask with `EVENTS_ENV`, saying `message`. A
/// gate of an older imkr refuses the variable: asked as before from now
/// on, until it says again that it has events. Any other failure (the
/// machine is away) keeps the mark, so what came meanwhile still arrives.
pub fn refused(host: &str, message: &str) {
    if let Ok(dir) = crate::persist::state_dir() {
        refused_in(&dir, host, message);
    }
}

fn refused_in(dir: &Path, host: &str, message: &str) {
    if !message.contains(crate::pairing::GATE_REFUSES) {
        return;
    }
    let Ok(_lock) = locked(dir) else {
        return;
    };
    let mut taken = load_taken(dir);
    if taken.remove(host).is_some()
        && let Ok(text) = serde_json::to_vec(&taken)
    {
        let _ = crate::remote::write_private(&taken_path(dir), &text);
    }
}

/// Takes the events `host` listed on its first session into the spool here
/// and pushes them to the devices, in the background. Only with a phone
/// paired here; the events leave the sessions either way, which go on to
/// the phone's state and the sidebar.
pub fn relay(host: &str, sessions: &mut [crate::protocol::SessionInfo]) {
    let Some((at, events)) = take_events(sessions) else {
        return;
    };
    if !crate::remote::any_device() {
        return;
    }
    let Ok(dir) = crate::persist::state_dir() else {
        return;
    };
    let new = match relay_in(&dir, host, at, events) {
        Ok(new) => new,
        Err(e) => {
            eprintln!("events of {host}: {e:#}");
            return;
        }
    };
    if new.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for event in new {
            for device in crate::remote::push_targets(&event.kind) {
                if let Err(e) = crate::push::post_notice(&device, &event.device, &event.kind) {
                    eprintln!("push to {}: {e:#}", crate::push::host_of(&device.endpoint));
                }
            }
        }
    });
}

/// Takes the newest id and the events out of the first of `sessions`,
/// which go on to the phone's state and the sidebar without them.
fn take_events(sessions: &mut [crate::protocol::SessionInfo]) -> Option<(u64, Vec<Spooled>)> {
    let first = sessions.first_mut()?;
    let events = std::mem::take(&mut first.events);
    Some((first.events_at.take()?, events))
}

/// `relay` in `dir`: spools the `events` of `host` it has not taken yet,
/// notes `at` as taken if it is further, and gives what it spooled.
fn relay_in(dir: &Path, host: &str, at: u64, mut events: Vec<Spooled>) -> Result<Vec<Spooled>> {
    let _lock = locked(dir)?;
    let mut taken = load_taken(dir);
    let new = match taken.get(host) {
        // Met for the first time: from now on, nothing that waits there.
        None => Vec::new(),
        Some(&from) => {
            events.retain(|e| e.id > from && e.id <= at);
            events.sort_by_key(|e| e.id);
            events
        }
    };
    let mut spooled = Vec::new();
    if !new.is_empty() {
        let mut all = load(dir);
        for event in new {
            let mut device = event.device;
            device["host"] = host.into();
            let id = append(&mut all, &event.kind, event.at, device);
            if let Some(last) = all.last().filter(|e| e.id == id) {
                spooled.push(last.clone());
            }
        }
        save(dir, &all)?;
    }
    // Only forward: of two servers asking at once, the answer given first
    // may arrive last. A machine's ids grow with its clock, so one that
    // lost its spool still starts above the mark.
    let mark = taken.get(host).map_or(at, |&from| from.max(at));
    if taken.get(host) != Some(&mark) {
        taken.insert(host.to_owned(), mark);
        crate::remote::write_private(&taken_path(dir), &serde_json::to_vec(&taken)?)?;
    }
    Ok(spooled)
}

/// Changes to the spool or the devices, and new connections: every live
/// connection waits on it.
struct Changes {
    count: Mutex<u64>,
    changed: Condvar,
}

static CHANGES: Changes = Changes {
    count: Mutex::new(0),
    changed: Condvar::new(),
};

impl Changes {
    fn bump(&self) {
        *self.count.lock_ok() += 1;
        self.changed.notify_all();
    }

    fn now(&self) -> u64 {
        *self.count.lock_ok()
    }

    /// Waits until the count is past `seen`, at most `up_to`.
    fn wait(&self, seen: u64, up_to: Duration) {
        let count = self.count.lock_ok();
        let _ = self
            .changed
            .wait_timeout_while(count, up_to, |c| *c == seen);
    }
}

/// The files whose changes wake the live connections.
static WATCHED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Watches `files` too, and starts the thread that tells live connections
/// when a watched file changes, once.
fn watch(files: [PathBuf; 2]) {
    {
        let mut watched = WATCHED.lock_ok();
        for file in files {
            if !watched.contains(&file) {
                watched.push(file);
            }
        }
    }
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("remote-live".into())
            .spawn(|| {
                let mut seen = Vec::new();
                any_changed(&WATCHED.lock_ok(), &mut seen);
                loop {
                    std::thread::sleep(WATCH_EVERY);
                    if any_changed(&WATCHED.lock_ok(), &mut seen) {
                        CHANGES.bump();
                    }
                }
            });
    });
}

/// Whether one of `files` changed since it was last `seen`, by its place in
/// the list, which only grows; a new one did.
fn any_changed(files: &[PathBuf], seen: &mut Vec<crate::seen::Seen>) -> bool {
    seen.resize_with(files.len(), Default::default);
    let mut any = false;
    for (file, seen) in files.iter().zip(seen) {
        // Every one is looked at, also behind the first that changed.
        any |= seen.changed(file);
    }
    any
}

/// The live connection each device has: a newer one ends the older, which
/// may be one the phone left without closing (it lost the network).
/// By the devices file and the device's name.
static STREAMS: Mutex<Option<HashMap<(PathBuf, String), u64>>> = Mutex::new(None);

/// What a live connection asks for.
pub struct Asked<'a> {
    /// The device, by its name.
    pub device: &'a str,
    /// The kinds it wants; `test` always reaches it.
    pub on: Vec<String>,
    /// The last id it got, from an earlier connection.
    pub after: Option<u64>,
}

impl Asked<'_> {
    fn wants(&self, kind: &str) -> bool {
        kind == "test" || self.on.iter().any(|k| k == kind)
    }
}

/// Serves one live connection on `out` until a newer connection of the
/// same device takes over, or `go_on` says to end: the phone went, or the
/// device is no longer paired. `devices` is the devices file, watched for
/// that.
pub fn serve(
    out: &mut impl Write,
    dir: &Path,
    devices: &Path,
    asked: &Asked,
    go_on: impl Fn() -> bool,
) -> std::io::Result<()> {
    watch([spool_path(dir), devices.to_path_buf()]);
    let key = (devices.to_path_buf(), asked.device.to_owned());
    let mine = {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        STREAMS
            .lock_ok()
            .get_or_insert_with(HashMap::new)
            .insert(key.clone(), next);
        next
    };
    CHANGES.bump();
    let current = || {
        STREAMS
            .lock_ok()
            .as_ref()
            .and_then(|s| s.get(&key).copied())
            == Some(mine)
    };
    let result = stream(out, dir, asked, || current() && go_on());
    let mut streams = STREAMS.lock_ok();
    if let Some(streams) = streams.as_mut()
        && streams.get(&key) == Some(&mine)
    {
        streams.remove(&key);
    }
    result
}

fn stream(
    out: &mut impl Write,
    dir: &Path,
    asked: &Asked,
    go_on: impl Fn() -> bool,
) -> std::io::Result<()> {
    out.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
          Connection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n",
    )?;
    let newest = load(dir).last().map_or(0, |e| e.id);
    let mut at = asked.after.unwrap_or(newest);
    write!(out, "id: {at}\nevent: ready\ndata: {{}}\n\n")?;
    out.flush()?;
    let mut beat = Instant::now();
    loop {
        let seen = CHANGES.now();
        if !go_on() {
            return Ok(());
        }
        let oldest = crate::remote::now().saturating_sub(REPLAY_FOR.as_secs());
        let from = at;
        for event in load(dir).into_iter().filter(|e| e.id > from) {
            at = event.id;
            if event.at >= oldest && asked.wants(&event.kind) {
                write!(
                    out,
                    "id: {}\nevent: notice\ndata: {}\n\n",
                    event.id, event.device
                )?;
                beat = Instant::now();
            }
        }
        if beat.elapsed() >= HEARTBEAT {
            out.write_all(b":\n\n")?;
            beat = Instant::now();
        }
        out.flush()?;
        CHANGES.wait(
            seen,
            HEARTBEAT.saturating_sub(beat.elapsed()).min(LOOK_EVERY),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(pane: u64) -> crate::push::Event {
        crate::push::Event {
            kind: "blocked".into(),
            machine: "workstation".into(),
            session: "php".into(),
            pane,
            agent: "claude".into(),
            text: "needs you".into(),
            screen: "the pane's secret text".into(),
            ..crate::push::Event::default()
        }
    }

    fn scratch(test: &str) -> PathBuf {
        let dir = crate::testdir::root().join(format!("imkr-live-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// A watched file written again within one tick of the kernel's clock
    /// wakes the live connections, whichever of them it is.
    #[test]
    fn a_watched_file_written_again_in_the_same_tick_wakes() {
        let dir = scratch("tick");
        std::fs::create_dir_all(&dir).unwrap();
        let files = [dir.join("one"), dir.join("two")];
        for file in &files {
            std::fs::write(file, "a").unwrap();
        }
        let mut seen = Vec::new();
        assert!(any_changed(&files, &mut seen), "new ones");
        // At rest: what follows is not the look after a change.
        let deadline = Instant::now() + Duration::from_secs(10);
        while any_changed(&files, &mut seen) {
            assert!(Instant::now() < deadline, "never settles");
            std::thread::sleep(Duration::from_millis(5));
        }
        for file in &files {
            crate::seen::rewrite_unnoticed(file, "b");
            assert!(any_changed(&files, &mut seen));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spooled_ids_only_grow_and_the_spool_keeps_the_newest() {
        let dir = scratch("grow");
        let ids: Vec<u64> = (0..KEEP as u64 + 3)
            .map(|pane| spool(&dir, &blocked(pane)).unwrap())
            .collect();
        assert!(ids.windows(2).all(|w| w[0] < w[1]), "{ids:?}");
        let kept = load(&dir);
        assert_eq!(kept.len(), KEEP);
        assert_eq!(kept.last().unwrap().id, *ids.last().unwrap());
        assert_eq!(kept[0].device["pane"], 3);
        // What the phone gets, with the id: nothing of the screen.
        assert_eq!(kept[0].device["id"], ids[3]);
        assert!(!kept[0].device.to_string().contains("secret"));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(spool_path(&dir)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
    }

    /// What machine B lists on its first session for machine A, asked
    /// with `after` as A's mark.
    fn listed_by(b: &Path, after: Option<&str>) -> crate::protocol::SessionInfo {
        let mut sessions = vec![crate::protocol::SessionInfo {
            name: "php".into(),
            ..Default::default()
        }];
        tell_events_in(b, &mut sessions, after);
        sessions.remove(0)
    }

    /// A's relay of what B listed, as `host` "desktop".
    fn relayed(a: &Path, listed: crate::protocol::SessionInfo) -> Vec<Spooled> {
        relay_in(a, "desktop", listed.events_at.unwrap(), listed.events).unwrap()
    }

    #[test]
    fn a_machine_tells_its_newest_event_and_the_ones_after_the_mark() {
        let b = scratch("tell");
        assert_eq!(listed_by(&b, None).events_at, Some(0));
        let first = spool(&b, &blocked(1)).unwrap();
        let second = spool(&b, &blocked(2)).unwrap();
        // Not asked: the newest id, no events, and no spooling on its own.
        let plain = listed_by(&b, None);
        assert_eq!(plain.events_at, Some(second));
        assert_eq!(plain.events, []);
        assert!(!asked_lately(&b));
        // The first ask only says where it is and marks the ask.
        assert_eq!(listed_by(&b, Some("")).events, []);
        assert!(asked_lately(&b));
        let after = listed_by(&b, Some(&first.to_string()));
        assert_eq!(
            after.events.iter().map(|e| e.id).collect::<Vec<_>>(),
            [second]
        );
        assert!(!serde_json::to_string(&after).unwrap().contains("secret"));
        // What it passed on from a third machine stays with it.
        let mut events = load(&b);
        events[1].device["host"] = "laptop".into();
        save(&b, &events).unwrap();
        assert_eq!(listed_by(&b, Some(&first.to_string())).events, []);
        // Older than a phone takes: left out.
        let mut events = load(&b);
        events[0].at = 1;
        save(&b, &events).unwrap();
        assert_eq!(listed_by(&b, Some("0")).events, []);
    }

    #[test]
    fn another_machines_events_reach_the_phone_once() {
        let (a, b) = (scratch("relay-a"), scratch("relay-b"));
        let waiting = spool(&b, &blocked(1)).unwrap();
        // Met the first time: what waits there already rings nowhere,
        // also from an answer that carries it (A lost its marks).
        let listed = listed_by(&b, Some("0"));
        assert_eq!(listed.events.len(), 1);
        assert_eq!(relayed(&a, listed), []);
        assert_eq!(load(&a), []);
        assert_eq!(load_taken(&a)["desktop"], waiting);
        let mut event = blocked(7);
        event.machine = "desktop".into();
        event.window = 2;
        spool(&b, &event).unwrap();
        let mark = load_taken(&a)["desktop"].to_string();
        let new = relayed(&a, listed_by(&b, Some(&mark)));
        assert_eq!(new.len(), 1);
        assert_eq!(load(&a), new);
        // The phone's id is A's, with the host a tap opens: the core
        // reads the same file (`notice.rs`).
        let mut wire: serde_json::Value =
            serde_json::from_str(include_str!("../mobile/core/src/notice_relayed.json")).unwrap();
        wire["id"] = new[0].id.into();
        assert_eq!(new[0].device, wire);
        // A second server of A, or A after a restart, with the answer it
        // got before it heard of the first: nothing twice.
        let again = listed_by(&b, Some(&mark));
        assert_eq!(relayed(&a, again), []);
        assert_eq!(load(&a).len(), 1);
        // B away, then back: what came meanwhile arrives once, in order.
        let mark = load_taken(&a)["desktop"].to_string();
        let ids: Vec<u64> = (0..3).map(|p| spool(&b, &blocked(p)).unwrap()).collect();
        let back = relayed(&a, listed_by(&b, Some(&mark)));
        let panes: Vec<_> = back.iter().map(|e| e.device["pane"].clone()).collect();
        assert_eq!(panes, [0, 1, 2]);
        assert!(back.windows(2).all(|w| w[0].id < w[1].id));
        assert_eq!(load_taken(&a)["desktop"], ids[2]);
        // Two servers of A ask at once; the answer given first arrives
        // last. The mark stays where the newer one put it: the next round
        // gives nothing twice.
        let mark = load_taken(&a)["desktop"].to_string();
        spool(&b, &blocked(3)).unwrap();
        let older = listed_by(&b, Some(&mark));
        spool(&b, &blocked(4)).unwrap();
        let newer = listed_by(&b, Some(&mark));
        assert_eq!(relayed(&a, newer).len(), 2);
        assert_eq!(relayed(&a, older), []);
        let mark = load_taken(&a)["desktop"].to_string();
        assert_eq!(relayed(&a, listed_by(&b, Some(&mark))), []);
        assert_eq!(load(&a).len(), 6);
    }

    #[test]
    fn the_events_leave_the_sessions_they_came_with() {
        let b = scratch("take");
        spool(&b, &blocked(1)).unwrap();
        let mut sessions = vec![listed_by(&b, Some("0"))];
        assert_eq!(sessions[0].events.len(), 1);
        let (at, events) = take_events(&mut sessions).unwrap();
        assert_eq!((at, events.len()), (load(&b)[0].id, 1));
        let left = serde_json::to_string(&sessions).unwrap();
        assert!(!left.contains("events"), "{left}");
        assert_eq!(take_events(&mut sessions), None);
    }

    #[test]
    fn only_an_older_gate_makes_a_machine_asked_as_before() {
        let (a, b) = (scratch("refused-a"), scratch("refused-b"));
        spool(&b, &blocked(1)).unwrap();
        relayed(&a, listed_by(&b, None));
        refused_in(
            &a,
            "desktop",
            "ssh: connect to host desktop port 22: No route to host",
        );
        assert!(
            load_taken(&a).contains_key("desktop"),
            "away is not refused"
        );
        refused_in(
            &a,
            "desktop",
            &format!("imkr: {}", crate::pairing::GATE_REFUSES),
        );
        assert!(!load_taken(&a).contains_key("desktop"));
    }

    #[test]
    fn a_lost_spool_starts_above_the_ids_given_before() {
        let dir = scratch("lost");
        let before = spool(&dir, &blocked(1)).unwrap();
        std::fs::remove_file(spool_path(&dir)).unwrap();
        std::thread::sleep(Duration::from_millis(2));
        assert!(spool(&dir, &blocked(2)).unwrap() > before);
    }
}
