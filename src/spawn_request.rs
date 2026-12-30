//! `imkr spawn --request-id ID`: a call that is made again, as its answer
//! got lost, brings back the bee it started instead of a second one (#763).
//!
//! One file per id in the folder `spawn-requests` of the state directory,
//! on the machine called and on the bee's: whichever connection broke, the
//! repeated call finds what the first one did.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::keeper::Spawned;

/// How long a request is remembered.
const KEPT: Duration = Duration::from_hours(7 * 24);

/// The longest id.
const MAX_ID: usize = 64;

/// What is written down of a request.
#[derive(Serialize, Deserialize)]
struct Record {
    /// The session it starts.
    name: String,
    /// What it started, once it has.
    #[serde(default)]
    spawned: Option<Spawned>,
}

/// A request held by this process: another call with its id waits until
/// this is dropped.
pub struct Claim {
    path: PathBuf,
    name: String,
    before: Option<Record>,
    _lock: fs::File,
}

impl Claim {
    /// Claims request `id` for a bee `name`, with its record in the state
    /// directory `state`; waits for a call that is at it.
    ///
    /// # Errors
    ///
    /// When `id` cannot be one, or stands for a bee of another name.
    pub fn take(state: &Path, id: &str, name: &str) -> Result<Claim> {
        if !valid(id) {
            bail!("{id:?} is no request id: up to {MAX_ID} letters, digits, - and _");
        }
        let dir = state.join("spawn-requests");
        crate::platform::private_dir(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        forget_old(&dir);
        let path = dir.join(format!("{id}.json"));
        let lock = path.with_extension("lock");
        let lock = crate::platform::lock_file(&lock, true)?
            .with_context(|| format!("cannot lock {}", lock.display()))?;
        let before = read(&path)?;
        if let Some(before) = before.as_ref().filter(|before| before.name != name) {
            bail!(
                "request {id} was for the bee {}, not {name}: a new bee needs a new id",
                before.name
            );
        }
        Ok(Claim {
            path,
            name: name.to_owned(),
            before,
            _lock: lock,
        })
    }

    /// What an earlier call with this id started.
    pub fn spawned(&self) -> Option<&Spawned> {
        self.before.as_ref()?.spawned.as_ref()
    }

    /// Whether an earlier call began and did not get to its end.
    pub fn broke_off(&self) -> bool {
        self.before.as_ref().is_some_and(|r| r.spawned.is_none())
    }

    /// Writes down that the bee is being started.
    pub fn begin(&self) -> Result<()> {
        self.write(None)
    }

    /// Writes down what was started.
    pub fn finish(&self, spawned: &Spawned) -> Result<()> {
        self.write(Some(spawned.clone()))
    }

    fn write(&self, spawned: Option<Spawned>) -> Result<()> {
        let record = Record {
            name: self.name.clone(),
            spawned,
        };
        crate::persist::write(&self.path, &serde_json::to_string(&record)?)
            .with_context(|| format!("cannot write {}", self.path.display()))
    }
}

/// Whether `id` can be a request's: it names a file.
fn valid(id: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    !id.is_empty() && id.len() <= MAX_ID && id.chars().all(word)
}

/// The record at `path`, `None` when there is none.
fn read(path: &Path) -> Result<Option<Record>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    serde_json::from_str(&text)
        .with_context(|| format!("cannot read {}", path.display()))
        .map(Some)
}

/// Deletes the records older than `KEPT` and their locks. One that is held
/// was written just now, so none of those goes.
fn forget_old(dir: &Path) {
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        let age = file
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.elapsed().ok());
        let path = file.path();
        let record = path.extension().is_some_and(|end| end == "json");
        if record && age.is_some_and(|age| age > KEPT) {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_file(path.with_extension("lock"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keeper::{Bee, Start};

    fn state(name: &str) -> PathBuf {
        let dir = crate::testdir::root().join(format!("spawn-request-{name}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn spawned(name: &str) -> Spawned {
        Spawned {
            bee: Bee {
                name: name.into(),
                address: format!("box:{name}/0"),
                host: None,
                dir: None,
                worktree: false,
                task: Some(7),
                brief: "/b.md".into(),
                at: 1,
            },
            start: Start::Began,
            chosen: Some("claude starts in work".into()),
        }
    }

    #[test]
    fn a_request_made_again_brings_back_its_bee() {
        let state = state("again");
        let first = Claim::take(&state, "r-1", "api").unwrap();
        assert!(first.spawned().is_none() && !first.broke_off());
        first.begin().unwrap();
        first.finish(&spawned("api")).unwrap();
        drop(first);
        let again = Claim::take(&state, "r-1", "api").unwrap();
        assert_eq!(again.spawned(), Some(&spawned("api")));
        drop(again);
        // The id is one bee's.
        let other = Claim::take(&state, "r-1", "web").err().unwrap();
        assert!(other.to_string().contains("for the bee api"), "{other}");
        assert!(
            Claim::take(&state, "r-2", "web")
                .unwrap()
                .spawned()
                .is_none()
        );
    }

    #[test]
    fn a_request_that_broke_off_is_known_to_have_begun() {
        let state = state("broke-off");
        Claim::take(&state, "r", "api").unwrap().begin().unwrap();
        let again = Claim::take(&state, "r", "api").unwrap();
        assert!(again.broke_off() && again.spawned().is_none());
    }

    #[test]
    fn a_second_call_waits_for_the_first() {
        let state = state("twice");
        let first = Claim::take(&state, "r", "api").unwrap();
        let second = std::thread::spawn({
            let state = state.clone();
            move || Claim::take(&state, "r", "api").unwrap().spawned().cloned()
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!second.is_finished());
        first.finish(&spawned("api")).unwrap();
        drop(first);
        assert_eq!(second.join().unwrap(), Some(spawned("api")));
    }

    #[test]
    fn an_id_reaches_no_other_file() {
        let state = state("ids");
        for id in ["", "../bees", "a/b", "a.b", "ä", &"x".repeat(65)] {
            assert!(Claim::take(&state, id, "api").is_err(), "{id:?}");
        }
        assert!(!state.join("spawn-requests").exists());
        assert!(Claim::take(&state, &"x".repeat(64), "api").is_ok());
    }

    /// A second bee is worse than an error: what cannot be read may name one.
    #[test]
    fn a_record_that_cannot_be_read_starts_nothing() {
        let state = state("unreadable");
        Claim::take(&state, "r", "api").unwrap().begin().unwrap();
        let path = state.join("spawn-requests/r.json");
        fs::write(&path, "{half").unwrap();
        let error = Claim::take(&state, "r", "api").err().unwrap();
        assert!(format!("{error:#}").contains("r.json"), "{error:#}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "{half");
    }

    #[test]
    fn a_request_is_forgotten_after_a_week() {
        let state = state("old");
        for id in ["old", "new"] {
            Claim::take(&state, id, "api").unwrap().begin().unwrap();
        }
        let old = state.join("spawn-requests/old.json");
        let long_ago = std::time::SystemTime::now() - KEPT - Duration::from_mins(1);
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        assert!(Claim::take(&state, "new", "api").unwrap().broke_off());
        assert!(!old.exists() && !old.with_extension("lock").exists());
    }
}
