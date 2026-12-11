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
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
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

/// One event in the spool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Spooled {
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

/// Appends `event` to the spool in `dir` for the live connections and
/// gives its id. Servers of several sessions write it, so under a lock.
pub fn spool(dir: &Path, event: &crate::push::Event) -> Result<u64> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join("live-events.lock"))
        .context("the live events' lock")?;
    // SAFETY: flock on a descriptor we own; released when `lock` closes.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        bail!("cannot lock the live events");
    }
    let mut events = load(dir);
    let last = events.last().map_or(0, |e| e.id);
    let id = (last + 1).max(now_ms());
    let mut event = event.clone();
    event.id = Some(id);
    events.push(Spooled {
        id,
        at: crate::remote::now(),
        kind: event.kind.clone(),
        device: event.for_device(),
    });
    let from = events.len().saturating_sub(KEEP);
    let mut text = String::new();
    for e in &events[from..] {
        text.push_str(&serde_json::to_string(e)?);
        text.push('\n');
    }
    crate::remote::write_private(&spool_path(dir), text.as_bytes())?;
    Ok(id)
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
                let look = || {
                    WATCHED
                        .lock_ok()
                        .iter()
                        .map(|f| {
                            std::fs::metadata(f)
                                .ok()
                                .map(|m| (m.len(), m.modified().ok()))
                        })
                        .collect::<Vec<_>>()
                };
                let mut was = look();
                loop {
                    std::thread::sleep(WATCH_EVERY);
                    let is = look();
                    if is != was {
                        was = is;
                        CHANGES.bump();
                    }
                }
            });
    });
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
        let dir = std::env::temp_dir().join(format!("imkr-live-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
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

    #[test]
    fn a_lost_spool_starts_above_the_ids_given_before() {
        let dir = scratch("lost");
        let before = spool(&dir, &blocked(1)).unwrap();
        std::fs::remove_file(spool_path(&dir)).unwrap();
        std::thread::sleep(Duration::from_millis(2));
        assert!(spool(&dir, &blocked(2)).unwrap() > before);
    }
}
