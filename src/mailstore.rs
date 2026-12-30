//! The mail of a session that has not arrived yet, on disk: what
//! `imkr msg` accepted survives a server that is killed (#761).
//!
//! One file per session id in the folder `mail` next to the state files,
//! written by the session's server alone. It is no part of the layout
//! (`persist::Saved`): layouts travel to other machines in hives, and the
//! mail would be delivered there as well.
//!
//! It holds against a crash of the server, not against a power cut: the
//! file is replaced whole, but not forced to the disk.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::protocol::{Mail, Ping};

/// The newest format this imkr reads and writes.
const VERSION: u8 = 1;

/// No file larger than this is read: the mail of a session is a few
/// messages, and each came in one frame at most.
const MAX_FILE: u64 = 4 * crate::protocol::MAX_FRAME as u64;

/// How far a message had come when it was written down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    /// In the mailbox, nobody has it.
    Waiting,
    /// Fetched by its agent's hook, the agent not heard of since.
    Handed,
    /// Typed into the input line, not taken yet.
    Typed,
}

impl Stage {
    /// Why a message goes again after the server died at this stage.
    pub fn why_again(self) -> &'static str {
        match self {
            Stage::Waiting => "imkr's server stopped before it arrived",
            Stage::Handed | Stage::Typed => {
                "imkr's server stopped before its agent showed it had it"
            }
        }
    }
}

/// A message that has not arrived yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptMail {
    #[serde(flatten)]
    pub mail: Mail,
    /// What the message log shows of it.
    pub note: String,
    pub stage: Stage,
}

/// The mail of one session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    version: u8,
    /// The number of the newest note in the log: counting goes on from
    /// there, or a number would come to mean another message.
    pub seq: u64,
    pub mail: Vec<KeptMail>,
    /// Bees that stopped and stand on the board of a keeper here that has
    /// not been told of them.
    #[serde(default)]
    pub pings: Vec<Ping>,
}

impl Kept {
    /// Without mail and pings there is no file, and so no number in it that
    /// could change.
    pub fn new(seq: u64, mail: Vec<KeptMail>, pings: Vec<Ping>) -> Kept {
        let mut kept = Kept {
            version: VERSION,
            seq: 0,
            mail,
            pings,
        };
        if !kept.is_empty() {
            kept.seq = seq;
        }
        kept
    }

    fn is_empty(&self) -> bool {
        self.mail.is_empty() && self.pings.is_empty()
    }
}

/// The file of session `id`, next to the state file `state`. None for an id
/// that is no plain word, which could point out of the folder.
fn file(state: &Path, id: &str) -> Option<PathBuf> {
    let dir = state.parent()?.join("mail");
    crate::protocol::valid_session_name(id).then(|| dir.join(format!("{id}.json")))
}

/// Keeps `kept` as the mail of session `id`, for this account alone; when
/// it is empty the file goes.
pub fn write(state: &Path, id: &str, kept: &Kept) -> Result<()> {
    let path = file(state, id).with_context(|| format!("{id:?} is no session id"))?;
    if kept.is_empty() {
        return remove(&path);
    }
    let text = serde_json::to_string(kept)?;
    // What could not be read again would only look kept.
    anyhow::ensure!(
        text.len() as u64 <= MAX_FILE,
        "{} bytes are too many",
        text.len()
    );
    if let Some(dir) = path.parent() {
        crate::platform::private_dir(dir)?;
    }
    crate::persist::write(&path, &text)
}

/// The mail kept for session `id`, `None` if there is none. A file that
/// cannot be read is set aside, so that the next one does not overwrite it,
/// and is an error.
pub fn read(state: &Path, id: &str) -> Result<Option<Kept>> {
    let Some(path) = file(state, id).filter(|path| path.exists()) else {
        return Ok(None);
    };
    parse(&path).map(Some).map_err(|e| {
        let aside = free_aside(&path);
        match fs::rename(&path, &aside) {
            Ok(()) => e.context(format!("kept as {}", aside.display())),
            Err(_) => e.context(format!("cannot read {}", path.display())),
        }
    })
}

/// Where the unreadable file at `path` goes: beside those set aside before.
fn free_aside(path: &Path) -> PathBuf {
    let more = (2..).map(|n| path.with_extension(format!("broken-{n}")));
    std::iter::once(path.with_extension("broken"))
        .chain(more)
        .find(|aside| !aside.exists())
        .unwrap_or_else(|| path.with_extension("broken"))
}

fn parse(path: &Path) -> Result<Kept> {
    let size = fs::metadata(path)?.len();
    anyhow::ensure!(size <= MAX_FILE, "{size} bytes are too many");
    let kept: Kept = serde_json::from_str(&fs::read_to_string(path)?)?;
    anyhow::ensure!(kept.version == VERSION, "it is from another imkr version");
    Ok(kept)
}

/// Drops all mail of session `id`, also what was set aside as unreadable
/// or left half written: it holds the messages' text as well.
pub fn forget(state: &Path, id: &str) -> Result<()> {
    let Some(path) = file(state, id) else {
        return Ok(());
    };
    let files = match path.parent().map(fs::read_dir) {
        Some(Ok(files)) => files,
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => return Ok(()),
    };
    for found in files {
        let found = found?.path();
        if found.file_stem() == path.file_stem() {
            remove(&found)?;
        }
    }
    Ok(())
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A state file's path in a folder of the test's own.
    fn state(name: &str) -> PathBuf {
        let dir = crate::testdir::root().join(format!("mailstore-{name}"));
        fs::create_dir_all(&dir).unwrap();
        dir.join("work.json")
    }

    fn one_message() -> Kept {
        let mail = Mail {
            seq: 3,
            pane: 1,
            from: "claude@here:keeper/0".into(),
            text: "[imkr message] go on".into(),
            at: 1_700_000_000,
        };
        Kept::new(
            7,
            vec![KeptMail {
                mail,
                note: "go on".into(),
                stage: Stage::Waiting,
            }],
            Vec::new(),
        )
    }

    #[test]
    fn mail_comes_back_as_written_and_is_the_users_alone() {
        let state = state("round-trip");
        write(&state, "aaaa", &one_message()).unwrap();
        assert_eq!(read(&state, "aaaa").unwrap(), Some(one_message()));
        assert_eq!(read(&state, "bbbb").unwrap(), None, "a namesake's mail");
        let path = file(&state, "aaaa").unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    #[test]
    fn with_nothing_outstanding_there_is_no_file() {
        let state = state("empty");
        write(&state, "aaaa", &one_message()).unwrap();
        write(&state, "aaaa", &Kept::new(9, Vec::new(), Vec::new())).unwrap();
        assert!(!file(&state, "aaaa").unwrap().exists());
        // Again with none there: nothing to complain about.
        write(&state, "aaaa", &Kept::new(9, Vec::new(), Vec::new())).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_set_aside_not_lost() {
        let state = state("broken");
        write(&state, "aaaa", &one_message()).unwrap();
        let path = file(&state, "aaaa").unwrap();
        fs::write(&path, "{half").unwrap();
        let error = format!("{:#}", read(&state, "aaaa").unwrap_err());
        assert!(error.contains("aaaa.broken"), "{error}");
        assert_eq!(
            fs::read_to_string(path.with_extension("broken")).unwrap(),
            "{half"
        );
        assert_eq!(read(&state, "aaaa").unwrap(), None);
    }

    #[test]
    fn a_file_too_large_or_of_another_version_is_set_aside() {
        let state = state("refused");
        let path = file(&state, "aaaa").unwrap();
        write(&state, "aaaa", &one_message()).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_FILE + 1)
            .unwrap();
        let error = format!("{:#}", read(&state, "aaaa").unwrap_err());
        assert!(error.contains("too many"), "{error}");
        assert!(path.with_extension("broken").exists() && !path.exists());

        let mut newer = one_message();
        newer.version = VERSION + 1;
        write(&state, "aaaa", &newer).unwrap();
        let error = format!("{:#}", read(&state, "aaaa").unwrap_err());
        assert!(error.contains("another imkr version"), "{error}");
        assert!(path.with_extension("broken").exists() && !path.exists());
    }

    #[test]
    fn forgetting_leaves_nothing_of_the_mail() {
        let state = state("forget-all");
        write(&state, "aaaa", &one_message()).unwrap();
        let path = file(&state, "aaaa").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, &text[..text.len() - 1]).unwrap();
        read(&state, "aaaa").unwrap_err();
        // imkr was killed while writing.
        fs::write(path.with_extension("tmp"), &text).unwrap();
        write(&state, "bbbb", &one_message()).unwrap();
        forget(&state, "aaaa").unwrap();
        let left: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["bbbb.json"]);
    }

    #[test]
    fn a_second_broken_file_does_not_replace_the_first() {
        let state = state("broken-twice");
        for half in ["{first", "{second"] {
            write(&state, "aaaa", &one_message()).unwrap();
            fs::write(file(&state, "aaaa").unwrap(), half).unwrap();
            read(&state, "aaaa").unwrap_err();
        }
        let dir = file(&state, "aaaa").unwrap();
        let kept = fs::read_dir(dir.parent().unwrap()).unwrap().count();
        assert_eq!(kept, 2);
    }

    /// Written, it would only look kept: `read` refuses it.
    #[test]
    fn what_could_not_be_read_again_is_not_written() {
        let state = state("too-much");
        write(&state, "aaaa", &one_message()).unwrap();
        let mut kept = one_message();
        kept.mail[0].mail.text = "x".repeat(usize::try_from(MAX_FILE).unwrap());
        assert!(write(&state, "aaaa", &kept).is_err());
        assert_eq!(read(&state, "aaaa").unwrap(), Some(one_message()));
    }

    #[test]
    fn an_id_that_is_no_word_reaches_no_file() {
        let state = state("bad-id");
        for id in ["../escape", "a/b", "", ".."] {
            assert!(write(&state, id, &one_message()).is_err(), "{id:?}");
            assert_eq!(read(&state, id).unwrap(), None, "{id:?}");
        }
    }
}
