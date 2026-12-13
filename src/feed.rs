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

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::persist;
use crate::protocol;

/// Every other machine with its sessions, or why they could not be listed.
pub type HostSessions = Vec<(
    String,
    std::result::Result<Vec<protocol::SessionInfo>, String>,
)>;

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
}

/// Where the machine's watcher keeps its lock and what it found.
#[derive(Clone)]
pub struct Feed {
    lock: PathBuf,
    file: PathBuf,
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
        }
    }

    /// The lock, if no other server holds it. What the file holds then is
    /// left over from a server that ended (all of them, else one of them
    /// would hold the lock and have it): gone before anyone reads it.
    pub fn try_lead(&self) -> Option<File> {
        let lock = crate::platform::lock_file(&self.lock, false).ok()??;
        let _ = std::fs::remove_file(&self.file);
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

    /// What the file holds while a server keeps it up to date: none holds
    /// the lock once the last one ended, and what it left is old.
    pub fn current(&self) -> Option<Found> {
        if crate::platform::lock_file(&self.lock, false)
            .ok()?
            .is_some()
        {
            return None;
        }
        self.changed(&mut None)
    }

    /// What the file holds, if it changed since `seen` (its time and size
    /// when last read).
    pub fn changed(&self, seen: &mut Option<(SystemTime, u64)>) -> Option<Found> {
        let meta = std::fs::metadata(&self.file).ok()?;
        let stamp = (meta.modified().ok()?, meta.len());
        if *seen == Some(stamp) {
            return None;
        }
        let found = serde_json::from_slice(&std::fs::read(&self.file).ok()?).ok()?;
        *seen = Some(stamp);
        Some(found)
    }
}

/// What the machine's watcher found last, `None` while no server runs
/// here: for whoever wants the sessions here and elsewhere without asking
/// each one (`imkr remote`).
pub fn latest() -> Option<Found> {
    Feed::here().ok()?.current()
}

#[cfg(test)]
mod tests {
    use super::{Feed, Found};
    use crate::protocol::SessionInfo;
    use std::time::Duration;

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
        drop(lock);
        assert!(feed.current().is_none(), "left over counts");
    }

    /// The feed is written when what was found changed, and read when the
    /// file did.
    #[test]
    fn the_feed_is_read_once_per_change() {
        let feed = Feed::at(&world("feed-read"));
        let (mut last, mut seen) = (String::new(), None);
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
}
