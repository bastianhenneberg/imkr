//! Whether a file changed since it was last looked at: one `stat` per look,
//! and no change missed (#2051).
//!
//! The time of the last change alone does not tell. The kernel takes it
//! from a clock that moves on once per tick (1 to 10 ms, before Linux 6.13
//! for every write): two writes within a tick leave the same time, and
//! 946 of 1000 back to back did. Nothing else `stat` says settles it: a
//! file replaced twice within a tick had the same inode, times and size as
//! at first in 850 of 1000 rounds on ext4, which gives a freed inode number
//! out again at once.
//!
//! So a [`Stamp`] only counts once its tick is over, as git does it for its
//! index: taken within [`SETTLES`] of the file's last change, another write
//! could still leave the same one, and the next look takes the file for
//! changed. That costs one more read per change, and nothing while a file
//! rests. It holds where the file system's clock is this machine's and
//! finer than `SETTLES`: the local ones imkr keeps its files on.
//!
//! What the file holds must be read after the look, never before: a write
//! in between then shows at the next one.

use std::fs::Metadata;
use std::hash::{Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// How long after a file's last change another one may still leave the same
/// stamp: ten of the longest ticks.
const SETTLES: Duration = Duration::from_millis(100);

/// What tells one state of a file from the next. The time of the inode's
/// change is among it, which nobody can set back as they can the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stamp {
    file: (u64, u64),
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    pub fn of(meta: &Metadata) -> Self {
        Self {
            file: (meta.dev(), meta.ino()),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    /// Whether any later change leaves another stamp than this one, taken
    /// at `now`. One from the future (the clock was set back) does not
    /// count either.
    pub fn settled(&self, now: SystemTime) -> bool {
        let (Ok(secs), Ok(nanos)) = (u64::try_from(self.changed.0), u32::try_from(self.changed.1))
        else {
            // Before 1970: no clock of today gives that again.
            return true;
        };
        now.duration_since(SystemTime::UNIX_EPOCH + Duration::new(secs, nanos))
            .is_ok_and(|age| age > SETTLES)
    }
}

/// A file as last looked at, or that it was not there. Empty before the
/// first look, and while its stamp does not count yet.
#[derive(Debug, Default)]
pub struct Seen(Option<Option<Stamp>>);

impl Seen {
    /// Whether the file at `path` may have changed since the last look: at
    /// the first one, when it did, and once more after a change, as long as
    /// its stamp does not count. For whoever reads it again without harm;
    /// `Contents` says it once per change.
    pub fn changed(&mut self, path: &Path) -> bool {
        // Before the stamp, so it can only look younger than it is.
        let now = SystemTime::now();
        let stamp = std::fs::metadata(path).ok().map(|meta| Stamp::of(&meta));
        let same = self.0 == Some(stamp);
        self.0 = stamp.is_none_or(|s| s.settled(now)).then_some(stamp);
        !same
    }
}

/// What a small file held when last looked at.
#[derive(Debug, Default)]
pub struct Contents {
    seen: Seen,
    /// The hash of it; `None` when there was nothing to read.
    held: Option<u64>,
}

impl Contents {
    /// What the file at `path` holds if that is something else than at the
    /// last look, empty once it is gone; `None` when it is the same.
    pub fn changed(&mut self, path: &Path) -> Option<Vec<u8>> {
        if !self.seen.changed(path) {
            return None;
        }
        let read = std::fs::read(path);
        if read.is_err() {
            // Not there, or it could not be read just now: tried again.
            self.seen = Seen::default();
        }
        let held = read.as_ref().ok().map(|bytes| {
            let mut hasher = std::hash::DefaultHasher::new();
            bytes.hash(&mut hasher);
            hasher.finish()
        });
        if held == self.held {
            return None;
        }
        self.held = held;
        Some(read.unwrap_or_default())
    }
}

/// Writes `text` over the file at `path`, in place and with the time of
/// change it had: what two writes within one tick leave, on any kernel.
/// `text` as long as what was there makes the size the same as well.
#[cfg(test)]
pub fn rewrite_unnoticed(path: &Path, text: &str) {
    use std::io::Write;
    let was = std::fs::metadata(path).unwrap().modified().unwrap();
    let mut file = std::fs::File::options()
        .write(true)
        .truncate(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
    file.set_modified(was).unwrap();
}

#[cfg(test)]
mod tests {
    use super::{Contents, SETTLES, Seen, Stamp, rewrite_unnoticed};
    use std::time::{Duration, Instant, SystemTime};

    fn file(name: &str, text: &str) -> std::path::PathBuf {
        let dir = crate::testdir::root().join("seen");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Two writes that leave the same time and size are two changes.
    #[test]
    fn a_rewrite_with_the_same_time_and_size_is_seen() {
        let path = file("rewrite", "one");
        let before = std::fs::metadata(&path).unwrap();
        let (mut seen, mut contents) = (Seen::default(), Contents::default());
        assert!(seen.changed(&path), "the first look");
        assert_eq!(contents.changed(&path).as_deref(), Some(&b"one"[..]));
        rewrite_unnoticed(&path, "two");
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(
            (before.modified().unwrap(), before.len()),
            (after.modified().unwrap(), after.len()),
            "the test's own premise"
        );
        assert!(seen.changed(&path));
        assert_eq!(contents.changed(&path).as_deref(), Some(&b"two"[..]));
        assert_eq!(contents.changed(&path), None, "said once");
        std::fs::remove_file(&path).unwrap();
        assert!(seen.changed(&path));
        assert_eq!(contents.changed(&path).as_deref(), Some(&b""[..]), "gone");
        assert_eq!(contents.changed(&path), None, "still gone");
    }

    /// Replaced twice between two looks, as fast as it goes, many times
    /// over: where the clock is coarse and inode numbers come back at once
    /// (Linux 6.8 on ext4) the stamps are mostly the same.
    #[test]
    fn files_replaced_within_one_tick_are_seen() {
        let path = file("replaced", "start");
        let tmp = path.with_extension("tmp");
        let mut contents = Contents::default();
        contents.changed(&path);
        for round in 0..300 {
            for text in [format!("a{round:03}"), format!("b{round:03}")] {
                std::fs::write(&tmp, text).unwrap();
                std::fs::rename(&tmp, &path).unwrap();
            }
            let held = contents.changed(&path);
            assert_eq!(held, Some(format!("b{round:03}").into_bytes()));
        }
    }

    /// A stamp counts once the file's last change is long enough ago, and
    /// not while that lies ahead: the clock was set back.
    #[test]
    fn a_stamp_counts_once_its_tick_is_over() {
        let at = SystemTime::UNIX_EPOCH + Duration::new(1_800_000_000, 5);
        let stamp = Stamp {
            file: (1, 2),
            len: 3,
            modified: (0, 0),
            changed: (1_800_000_000, 5),
        };
        assert!(!stamp.settled(at));
        assert!(!stamp.settled(at + SETTLES));
        assert!(stamp.settled(at + SETTLES + Duration::from_nanos(1)));
        assert!(!stamp.settled(at - Duration::from_secs(60)));
    }

    /// A file at rest is not read again: one `stat` per look.
    #[test]
    fn a_file_at_rest_is_not_read_again() {
        let path = file("rest", "one");
        let mut seen = Seen::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while seen.changed(&path) {
            assert!(Instant::now() < deadline, "never settles");
            std::thread::sleep(Duration::from_millis(5));
        }
        for _ in 0..100 {
            assert!(!seen.changed(&path));
        }
    }
}
