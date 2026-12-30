//! What every session shows of the others: the sessions here, those on the
//! other machines, the machines of the VPN. One server of the machine asks,
//! the one holding `places.lock` in the runtime directory; it writes what it
//! found to `places.json` there, and every server reads that file when it
//! changed. Before, every server asked everything itself: with N sessions
//! N·(N−1) pane lists every two seconds, N ssh calls to every host every
//! five and N `tailscale status` a minute, the same answers N times.
//!
//! The one that asks is whoever got the lock first. The others wait for it,
//! each in a thread that blocks on the lock: when that server ends, one of
//! them asks from then on, nothing polls to find out.
//!
//! One that hangs without ending keeps the lock: then nothing it found
//! must stand as if new. It touches `places.beat` after every round of
//! the sessions here; once that is older than `LOCAL_STALE`, every server
//! lists them itself again, as before. Hosts not asked for `HOSTS_STALE`
//! say so (`protocol::NO_NEWS`) instead of what they had.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::persist;
use crate::protocol;
use crate::seen::Contents;

/// Every other machine with its sessions, or why they could not be listed.
pub type HostSessions = Vec<(
    String,
    std::result::Result<Vec<protocol::SessionInfo>, String>,
)>;

/// How long the sessions here count without a new round of the one
/// asking (every second), and the hosts (every five, ssh may take a few).
pub const LOCAL_STALE: Duration = Duration::from_secs(5);
pub const HOSTS_STALE: Duration = Duration::from_secs(30);

/// What the one asking found, as `places.json` holds it. `None`: not asked
/// yet.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// Every session here, the asking one's too.
    pub local: Option<Vec<protocol::SessionInfo>>,
    /// Every host with its sessions, or why they could not be listed.
    pub hosts: Option<HostSessions>,
    /// Machines of the Tailscale network that are online.
    pub tailnet: Option<Vec<String>>,
    /// Machines of the register that are not hosts here yet.
    pub unreached: Option<Vec<String>>,
    /// When the hosts were asked last, seconds since 1970.
    #[serde(default)]
    pub hosts_at: u64,
}

impl Found {
    /// What still counts `now` (seconds since 1970): the sessions here
    /// only while the one asking keeps up (`local_fresh`), each host as
    /// asked only within `HOSTS_STALE`, else that there is no news.
    #[must_use]
    pub fn counting(mut self, local_fresh: bool, now: u64) -> Self {
        if !local_fresh {
            self.local = None;
        }
        if self.hosts_stale(now) {
            self.hosts = self.hosts.map(|hosts| {
                hosts
                    .into_iter()
                    .map(|(host, _)| (host, Err(protocol::NO_NEWS.to_owned())))
                    .collect()
            });
        }
        self
    }

    /// Whether the hosts were asked longer than `HOSTS_STALE` before `now`.
    pub fn hosts_stale(&self, now: u64) -> bool {
        self.hosts.is_some() && now.saturating_sub(self.hosts_at) > HOSTS_STALE.as_secs()
    }
}

/// Where the machine's watcher keeps its lock and what it found.
#[derive(Clone)]
pub struct Feed {
    lock: PathBuf,
    file: PathBuf,
    beat: PathBuf,
}

impl Feed {
    /// The feed of the sessions in this runtime directory.
    pub fn here() -> anyhow::Result<Self> {
        Ok(Self::at(&protocol::runtime_dir()?))
    }

    pub fn at(dir: &Path) -> Self {
        Self {
            lock: dir.join("places.lock"),
            file: dir.join("places.json"),
            beat: dir.join("places.beat"),
        }
    }

    /// The lock, if no other server holds it. What the file holds then is
    /// left over from a server that ended (all of them, else one of them
    /// would hold the lock and have it): gone before anyone reads it.
    pub fn try_lead(&self) -> Option<File> {
        let lock = crate::platform::lock_file(&self.lock, false).ok()??;
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_file(&self.beat);
        Some(lock)
    }

    /// The lock, once the server holding it ended.
    pub fn wait_to_lead(&self) -> Option<File> {
        crate::platform::lock_file(&self.lock, true).ok()?
    }

    /// Writes `found` if it is not what was written `last`: a reader
    /// reads the file only when it changed.
    pub fn publish(&self, found: &Found, last: &mut String) {
        let Ok(text) = serde_json::to_string(found) else {
            return;
        };
        if text != *last && persist::write(&self.file, &text).is_ok() {
            *last = text;
        }
    }

    /// Says that the sessions here were listed just now.
    pub fn beat(&self) {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.beat);
        if let Ok(file) = file {
            let _ = file.set_modified(SystemTime::now());
        }
    }

    /// Whether the sessions here were listed within `LOCAL_STALE`.
    pub fn local_fresh(&self) -> bool {
        std::fs::metadata(&self.beat)
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().unwrap_or_default() <= LOCAL_STALE)
    }

    /// What the file holds while a server keeps it up to date: none holds
    /// the lock once the last one ended, and what it left is old.
    pub fn current(&self) -> Option<Found> {
        if crate::platform::lock_file(&self.lock, false)
            .ok()?
            .is_some()
        {
            return None;
        }
        Some(
            self.changed(&mut Contents::default())?
                .counting(self.local_fresh(), unix_now()),
        )
    }

    /// What the file holds, if that changed since it was last `seen`.
    pub fn changed(&self, seen: &mut Contents) -> Option<Found> {
        serde_json::from_slice(&seen.changed(&self.file)?).ok()
    }
}

/// Seconds since 1970.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What the machine's watcher found last, `None` while no server runs
/// here: for whoever wants the sessions here and elsewhere without asking
/// each one (`imkr remote`). Without the sessions here while the one
/// asking hangs, and with no news of the hosts.
pub fn latest() -> Option<Found> {
    Feed::here().ok()?.current()
}

#[cfg(test)]
mod tests {
    use super::{Contents, Feed, Found};
    use crate::protocol::SessionInfo;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    fn world(name: &str) -> std::path::PathBuf {
        let dir = crate::testdir::root().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    /// One server of the machine asks; another takes over once it ended,
    /// and what the one before left is gone before anyone reads it.
    #[test]
    fn one_server_asks_for_the_machine() {
        let dir = world("feed-lead");
        std::fs::write(dir.join("places.json"), "{}").unwrap();
        let feed = Feed::at(&dir);
        let first = feed.try_lead().expect("nobody holds the lock");
        assert!(!dir.join("places.json").exists(), "left over from before");
        assert!(feed.try_lead().is_none(), "two ask");
        let (tx, rx) = std::sync::mpsc::channel();
        let waiting = feed.clone();
        std::thread::spawn(move || tx.send(waiting.wait_to_lead().is_some()));
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "leads too"
        );
        drop(first);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    /// Others read the feed only while a server keeps it: what the last
    /// one left is old.
    ///
    /// The lock belongs to the open file, and a child forked in this
    /// process keeps a copy of it until its exec closes it (`O_CLOEXEC`):
    /// another test that spawns while the lock is dropped holds it on for
    /// that moment (#1861). So a child is held in that moment here on
    /// purpose, every run, and "left over" is asked until its exec is
    /// through.
    #[test]
    fn the_feed_counts_while_a_server_keeps_it() {
        let feed = Feed::at(&world("feed-current"));
        let lock = feed.try_lead().unwrap();
        let found = Found {
            tailnet: Some(vec!["laptop".into()]),
            ..Found::default()
        };
        feed.publish(&found, &mut String::new());
        assert!(feed.current() == Some(found));
        let forked = fork_held(Duration::from_millis(50));
        drop(lock);
        let deadline = Instant::now() + Duration::from_secs(10);
        while feed.current().is_some() {
            assert!(Instant::now() < deadline, "left over counts");
            std::thread::sleep(Duration::from_millis(5));
        }
        forked.join().unwrap();
    }

    /// A child that waits `held` between fork and exec, a copy of every
    /// open file of this process meanwhile; returns once it is forked.
    fn fork_held(held: Duration) -> std::thread::JoinHandle<()> {
        use std::os::unix::process::CommandExt;
        let (read, write) = std::io::pipe().unwrap();
        let child = std::thread::spawn(move || {
            let mut cmd = std::process::Command::new("true");
            let micros = u32::try_from(held.as_micros()).unwrap_or(u32::MAX);
            let fd = write.as_raw_fd();
            // SAFETY: write and usleep are async-signal-safe; nothing
            // else runs between fork and exec.
            unsafe {
                cmd.pre_exec(move || {
                    libc::write(fd, b"f".as_ptr().cast(), 1);
                    libc::usleep(micros);
                    Ok(())
                });
            }
            assert!(cmd.status().unwrap().success());
            drop(write);
        });
        let mut byte = [0u8; 1];
        (&read).read_exact(&mut byte).unwrap();
        child
    }

    /// The feed is written when what was found changed, and read when the
    /// file did.
    #[test]
    fn the_feed_is_read_once_per_change() {
        let feed = Feed::at(&world("feed-read"));
        let (mut last, mut seen) = (String::new(), Contents::default());
        assert!(feed.changed(&mut seen).is_none());
        let mut found = Found {
            local: Some(vec![SessionInfo {
                name: "api".into(),
                ..SessionInfo::default()
            }]),
            ..Found::default()
        };
        feed.publish(&found, &mut last);
        assert!(feed.changed(&mut seen) == Some(found.clone()));
        assert!(feed.changed(&mut seen).is_none());
        feed.publish(&found, &mut last);
        assert!(feed.changed(&mut seen).is_none(), "written again unchanged");
        found.tailnet = Some(vec!["laptop".into()]);
        feed.publish(&found, &mut last);
        assert!(feed.changed(&mut seen) == Some(found));
    }

    /// Written twice within one tick of the kernel's clock, the second time
    /// as long as the first: read again all the same.
    #[test]
    fn a_feed_written_again_in_the_same_tick_is_read() {
        let feed = Feed::at(&world("feed-tick"));
        let found = |name: &str| Found {
            tailnet: Some(vec![name.into()]),
            ..Found::default()
        };
        feed.publish(&found("laptop"), &mut String::new());
        let mut seen = Contents::default();
        assert!(feed.changed(&mut seen) == Some(found("laptop")));
        let text = serde_json::to_string(&found("tablet")).unwrap();
        crate::seen::rewrite_unnoticed(&feed.file, &text);
        assert!(feed.changed(&mut seen) == Some(found("tablet")));
    }

    /// A watcher that hangs: the sessions here stop counting once it has
    /// not listed them for `LOCAL_STALE`, the hosts say there is no news
    /// once not asked for `HOSTS_STALE`.
    #[test]
    fn what_a_hanging_watcher_found_stops_counting() {
        let feed = Feed::at(&world("feed-stale"));
        assert!(!feed.local_fresh(), "never listed");
        feed.beat();
        assert!(feed.local_fresh());
        let old = std::time::SystemTime::now() - super::LOCAL_STALE - Duration::from_secs(1);
        std::fs::File::options()
            .write(true)
            .open(&feed.beat)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(!feed.local_fresh());

        let now = super::unix_now();
        let found = Found {
            local: Some(vec![SessionInfo::default()]),
            hosts: Some(vec![("far".into(), Ok(vec![SessionInfo::default()]))]),
            hosts_at: now - 10,
            ..Found::default()
        };
        assert!(found.clone().counting(true, now) == found);
        assert!(found.clone().counting(false, now).local.is_none());
        let late = now + super::HOSTS_STALE.as_secs();
        assert_eq!(
            found.counting(true, late).hosts,
            Some(vec![(
                "far".into(),
                Err(crate::protocol::NO_NEWS.to_owned())
            )])
        );
    }
}
