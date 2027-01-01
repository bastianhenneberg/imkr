//! Checkpoints: the state of an agent's repository after each of its
//! turns, as commits on refs of their own (`refs/imkr/checkpoints/…`).
//! Taking one changes nothing the user sees: not the branch, not the
//! index, not a file.
//!
//! Going back to one changes files, and nothing else. What a restore must
//! never do is lose work in silence, see `Restore`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, Result, bail, ensure};

/// Where the checkpoints of one agent go.
pub const REFS: &str = "refs/imkr/checkpoints";

/// Where the state before each restore goes, one ref per restore.
const BEFORE_REFS: &str = "refs/imkr/before-restore";

/// How many checkpoints of an agent, and restores, `list` shows.
const SHOWN: usize = 20;

/// The line of a checkpoint's message with the commit its agent's first one
/// was taken on: there the chain of checkpoints ends.
const BASE: &str = "Imkr-Base";

/// What each checkpoint's subject begins with, and says after the agent.
const SUBJECT: &str = "imkr: ";
const TURN_DONE: &str = ", turn done at ";

/// The subject of the checkpoint after a turn of `who` that ended at
/// `time`: what tells imkr's commits from those they were taken on.
pub fn subject(who: &str, time: &str) -> String {
    format!("{SUBJECT}{who}{TURN_DONE}{time}")
}

/// git in `dir`, not where a git that called imkr (a hook) points to.
fn command(dir: &Path, index: Option<&Path>) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir);
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        command.env_remove(var);
    }
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    command
}

/// What git wrote, byte for byte: names of files need not be UTF-8.
fn git_bytes(dir: &Path, index: Option<&Path>, args: &[&OsStr]) -> Result<Vec<u8>> {
    let mut git = command(dir, index);
    git.args(args);
    // A checkpoint needs an author: imkr, where git knows of no one.
    if args.first() == Some(&OsStr::new("commit-tree")) {
        let known = command(dir, None)
            .args(["config", "user.email"])
            .output()
            .is_ok_and(|o| o.status.success());
        if !known {
            for var in ["GIT_AUTHOR", "GIT_COMMITTER"] {
                git.env(format!("{var}_NAME"), "imkr");
                git.env(format!("{var}_EMAIL"), "imkr@localhost");
            }
        }
    }
    let output = git.output().context("could not run git")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(output.stdout)
}

fn git(dir: &Path, index: Option<&Path>, args: &[&str]) -> Result<String> {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    let out = git_bytes(dir, index, &args)?;
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

/// The top directory of the checkout `dir` is in.
pub fn top_of(dir: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git(
        dir,
        None,
        &["rev-parse", "--show-toplevel"],
    )?))
}

/// A throwaway index next to the user's, which stays as it is. Gone when
/// dropped.
struct Index(PathBuf);

impl Index {
    /// An empty one. Each has its own name: the server takes checkpoints
    /// of several agents at once, in the same repository too.
    fn new(git_dir: &Path) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("imkr-checkpoint-{}-{n}.index", std::process::id());
        Self(git_dir.join(name))
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn git_dir_of(top: &Path) -> Result<PathBuf> {
    let dir = git(top, None, &["rev-parse", "--absolute-git-dir"])?;
    Ok(PathBuf::from(dir))
}

/// Copies an index with its time. git reads a file again that is not older
/// than the index, as it may have changed in the same second; a copy that
/// is newer would have it trust such a file, and miss the change.
fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    let time = std::fs::metadata(from)?.modified()?;
    std::fs::copy(from, to)?;
    let copy = std::fs::File::options().write(true).open(to)?;
    copy.set_modified(time)
}

/// Writes the state of every file in the checkout `top`, new ones too, as
/// a tree into the repository. Ignored files are not part of it.
fn tree_now(top: &Path) -> Result<String> {
    let git_dir = git_dir_of(top)?;
    let index = Index::new(&git_dir);
    // From a copy of the user's index, which knows which files did not
    // change since, so only changed ones are read again.
    if copy_index(&git_dir.join("index"), &index.0).is_err() {
        git(top, Some(&index.0), &["read-tree", "HEAD"])?;
    }
    git(top, Some(&index.0), &["add", "--all", "--", "."])?;
    git(top, Some(&index.0), &["write-tree"])
}

fn tree_of(top: &Path, commit: &str) -> Result<String> {
    git(top, None, &["rev-parse", &format!("{commit}^{{tree}}")])
}

/// Takes a checkpoint of the repository `dir` is in, as `name` (e.g.
/// `api-3`), with `message`: a commit of every file there, new ones too,
/// following the last checkpoint of that name, or the current commit for
/// the first. `None` when nothing changed since the last one.
pub fn take(dir: &Path, name: &str, message: &str) -> Result<Option<String>> {
    let top = top_of(dir)?;
    let head = git(&top, None, &["rev-parse", "--verify", "HEAD"])?;
    let tree = tree_now(&top)?;
    let reference = format!("{REFS}/{name}");
    let parent = git(
        &top,
        None,
        &["rev-parse", "--verify", "--quiet", &reference],
    )
    .ok();
    if tree == tree_of(&top, parent.as_deref().unwrap_or("HEAD"))? {
        return Ok(None);
    }
    let base = match &parent {
        Some(parent) => base_of(&top, parent)?,
        None => head.clone(),
    };
    let parent = parent.unwrap_or(head);
    let mut args = vec!["commit-tree", &tree, "-p", &parent, "-m", message];
    let base = format!("{BASE}: {base}");
    // One of an imkr before this has none, nor have those that follow it.
    if !base.ends_with(": ") {
        args.extend(["-m", &base]);
    }
    let commit = git(&top, None, &args)?;
    git(&top, None, &["update-ref", &reference, &commit])?;
    Ok(Some(commit))
}

/// The commit the chain of `checkpoint` began on, empty if it says none.
fn base_of(top: &Path, checkpoint: &str) -> Result<String> {
    let format = format!("--format=%(trailers:key={BASE},valueonly)");
    git(top, None, &["log", "-1", &format, checkpoint, "--"])
}

/// One checkpoint of an agent, or the state before a restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    /// Whose, `<session>-<pane>`, or the name of the state before a restore.
    pub name: String,
    /// Counted from the agent's oldest, 1: it never changes. 0 for a state
    /// before a restore, which has a name of its own.
    pub number: usize,
    pub commit: String,
    /// When it was taken, as `31.12. 14:05`.
    at: String,
    subject: String,
}

impl Checkpoint {
    /// How a command line names it.
    pub fn label(&self) -> String {
        match self.number {
            0 => self.name.clone(),
            n => format!("{}:{n}", self.name),
        }
    }
}

/// The names of the refs under `prefix`, without it.
fn names(dir: &Path, prefix: &str) -> Result<Vec<String>> {
    let refs = git(dir, None, &["for-each-ref", "--format=%(refname)", prefix])?;
    let name = |r: &str| Some(r.strip_prefix(prefix)?.strip_prefix('/')?.to_owned());
    Ok(refs.lines().filter_map(name).collect())
}

/// The checkpoints of the agent `name`, newest first. They follow each
/// other down to the commit the first was taken on: there git is stopped,
/// instead of reading the whole history. Its subject alone does not tell
/// it: a repository may come with commits that look like imkr's.
fn chain(dir: &Path, name: &str) -> Result<Vec<Checkpoint>> {
    let base = base_of(dir, &format!("{REFS}/{name}"))?;
    let mut child = command(dir, None)
        .args(["log", "--first-parent", "--format=%H%x00%cd%x00%s"])
        .args([
            "--date=format:%d.%m. %H:%M",
            &format!("{REFS}/{name}"),
            "--",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run git")?;
    let mut found = Vec::new();
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).split(b'\n') {
            let line = line?;
            let line = String::from_utf8_lossy(&line);
            let mut parts = line.splitn(3, '\0').map(str::to_owned);
            let (Some(commit), Some(at), Some(subject)) =
                (parts.next(), parts.next(), parts.next())
            else {
                break;
            };
            let imkrs = subject.starts_with(SUBJECT) && subject.contains(TURN_DONE);
            if commit == base || !imkrs {
                break;
            }
            found.push(Checkpoint {
                name: name.to_owned(),
                number: 0,
                commit,
                at,
                subject,
            });
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let count = found.len();
    for (i, checkpoint) in found.iter_mut().enumerate() {
        checkpoint.number = count - i;
    }
    Ok(found)
}

/// The states before the restores in the repository `dir` is in, newest
/// first.
fn befores(dir: &Path) -> Result<Vec<Checkpoint>> {
    let refs = git(
        dir,
        None,
        &[
            "for-each-ref",
            "--sort=-version:refname",
            "--format=%(refname:lstrip=3)%00%(objectname)%00%(committerdate:format:%d.%m. %H:%M)%00%(subject)",
            BEFORE_REFS,
        ],
    )?;
    let before = |line: &str| {
        let mut parts = line.splitn(4, '\0').map(str::to_owned);
        Some(Checkpoint {
            name: parts.next()?,
            number: 0,
            commit: parts.next()?,
            at: parts.next()?,
            subject: parts.next()?,
        })
    };
    Ok(refs.lines().filter_map(before).collect())
}

/// The checkpoints of the repository `dir` is in, newest first per agent,
/// as lines for the terminal.
pub fn list(dir: &Path) -> Result<String> {
    let mut out = String::new();
    let mut section = |title: &str, all: &[Checkpoint], label: &dyn Fn(&Checkpoint) -> String| {
        let _ = writeln!(out, "{}", crate::plain::row(title));
        for c in all.iter().take(SHOWN) {
            let row = format!("  {:>4}  {}  {}", label(c), c.at, c.subject);
            let _ = writeln!(out, "{}", crate::plain::row(&row));
        }
        if let Some(older) = all.len().checked_sub(SHOWN).filter(|n| *n > 0) {
            let _ = writeln!(out, "  and {older} older");
        }
    };
    for name in names(dir, REFS)? {
        section(&name, &chain(dir, &name)?, &|c| c.number.to_string());
    }
    let before = befores(dir)?;
    if !before.is_empty() {
        section("before a restore", &before, &Checkpoint::label);
    }
    if out.is_empty() {
        return Ok("no checkpoints in this repository yet".into());
    }
    out.push_str(
        "\nimkr checkpoints diff N                 what changed since checkpoint N\n\
         imkr checkpoints restore N [-- PATH]    bring the files back as they were then\n\
         With several agents: NAME:N.\n",
    );
    Ok(out)
}

/// The checkpoint `wanted` names: `4` where only one agent has some,
/// `api-3:4`, or the name of a state before a restore. Only what imkr took
/// itself: any other commit is git's to go back to.
pub fn find(dir: &Path, wanted: &str) -> Result<Checkpoint> {
    if let Some(before) = befores(dir)?.into_iter().find(|b| b.name == wanted) {
        return Ok(before);
    }
    let all = names(dir, REFS)?;
    let (name, number) = match wanted.rsplit_once(':') {
        Some((name, number)) => (Some(name), number),
        None => (None, wanted),
    };
    let number: usize = number
        .parse()
        .ok()
        .with_context(|| format!("{wanted} is no checkpoint: `imkr checkpoints` lists them"))?;
    let name = match (name, all.as_slice()) {
        (Some(name), _) if all.iter().any(|n| n == name) => name,
        (Some(name), _) => bail!("no checkpoints of {name}: `imkr checkpoints` lists them"),
        (None, [only]) => only,
        (None, []) => bail!("no checkpoints in this repository yet"),
        (None, several) => bail!(
            "several agents have checkpoints here, say whose: {}",
            several
                .iter()
                .map(|n| format!("{n}:{number}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    chain(dir, name)?
        .into_iter()
        .find(|c| c.number == number)
        .with_context(|| format!("{name} has no checkpoint {number}"))
}

/// Shows what changed in the files since `checkpoint`, new ones included,
/// with the user's own pager and colours.
pub fn diff(dir: &Path, checkpoint: &Checkpoint, paths: &[String]) -> Result<()> {
    let now = tree_now(&top_of(dir)?)?;
    let status = command(dir, None)
        .args(["diff", &checkpoint.commit, &now, "--"])
        .args(paths)
        .status()
        .context("could not run git")?;
    ensure!(status.success(), "git diff failed");
    Ok(())
}

/// A restore that was looked at and not done yet: the files of a checkout
/// as they are (`now`) and as they will be (`then`).
///
/// It loses nothing in silence, because
/// - `now` is kept as a commit before the first file is written, and
///   nothing is written when that fails;
/// - git moves the files from `now` to `then` and refuses, before it
///   writes any, when one is not as in `now`;
/// - what git does not look after is looked at here: ignored files, and
///   repositories inside this one.
#[derive(Debug)]
pub struct Restore {
    top: PathBuf,
    label: String,
    now: String,
    then: String,
    /// What changes, one line per file, for the user to read.
    pub changes: Vec<String>,
}

impl Restore {
    /// Looks at what bringing back `checkpoint` in the checkout of `dir`
    /// would do, only for `paths` (seen from `dir`) unless empty. `Err`
    /// when it cannot be done without losing something.
    pub fn plan(dir: &Path, checkpoint: &Checkpoint, paths: &[String]) -> Result<Self> {
        let top = top_of(dir)?;
        refuse_half_done(&top)?;
        let now = tree_now(&top)?;
        let then = if paths.is_empty() {
            tree_of(&top, &checkpoint.commit)?
        } else {
            let index = Index::new(&git_dir_of(&top)?);
            git(&top, Some(&index.0), &["read-tree", &now])?;
            let source = format!("--source={}", checkpoint.commit);
            let mut args = vec!["restore", "--staged", &source, "--"];
            args.extend(paths.iter().map(String::as_str));
            git(dir, Some(&index.0), &args)?;
            git(&top, Some(&index.0), &["write-tree"])?
        };
        refuse_to_overwrite(&top, &now, &then)?;
        let changes = git(
            &top,
            None,
            &[
                "diff-tree",
                "-r",
                "--no-renames",
                "--name-status",
                &now,
                &then,
            ],
        )?;
        let changes = changes
            .lines()
            .filter_map(|line| {
                let (kind, path) = line.split_once('\t')?;
                Some(match kind {
                    "A" => format!("brings back  {path}"),
                    "D" => format!("removes      {path}"),
                    _ => format!("changes      {path}"),
                })
            })
            .collect();
        Ok(Self {
            top,
            label: checkpoint.label(),
            now,
            then,
            changes,
        })
    }

    /// Does it. Returns the name under which the state before is kept:
    /// restoring that undoes this.
    pub fn run(&self) -> Result<String> {
        refuse_half_done(&self.top)?;
        ensure!(
            tree_now(&self.top)? == self.now,
            "the files changed in the meantime: nothing was touched, look again"
        );
        let kept = self.keep()?;
        let index = Index::new(&git_dir_of(&self.top)?);
        // Read from the tree, not copied from the user's: a file marked
        // there as unchanged or skipped is looked at like any other.
        git(&self.top, Some(&index.0), &["read-tree", &self.now])?;
        // Fails when a file differs, and so does the next step.
        let _ = git(
            &self.top,
            Some(&index.0),
            &["update-index", "-q", "--refresh"],
        );
        refuse_to_overwrite(&self.top, &self.now, &self.then)?;
        git(
            &self.top,
            Some(&index.0),
            &[
                "read-tree",
                "-m",
                "-u",
                "--no-recurse-submodules",
                &self.now,
                &self.then,
            ],
        )
        .with_context(|| {
            format!("git did not bring all files back; those from before are in {kept}")
        })?;
        Ok(kept)
    }

    /// Keeps the files as they are, as a commit under a name not used yet.
    fn keep(&self) -> Result<String> {
        let message = format!("{SUBJECT}before restoring {}", self.label);
        let commit = git(
            &self.top,
            None,
            &["commit-tree", &self.now, "-p", "HEAD", "-m", &message],
        )?;
        let taken: HashSet<String> = names(&self.top, BEFORE_REFS)?.into_iter().collect();
        let name = (1..=taken.len() + 1)
            .map(|n| format!("before-{n:03}"))
            .find(|name| !taken.contains(name))
            .context("no name left")?;
        // Only made, never moved: of two restores at once one fails here.
        let reference = format!("{BEFORE_REFS}/{name}");
        let none = "0".repeat(commit.len());
        git(&self.top, None, &["update-ref", &reference, &commit, &none])
            .context("could not keep the files as they are, so nothing was touched")?;
        Ok(name)
    }
}

/// A merge or rebase in between has its state in the index and in files of
/// its own, which a restore would pull the files away from.
fn refuse_half_done(top: &Path) -> Result<()> {
    let git_dir = git_dir_of(top)?;
    for (file, what) in [
        ("MERGE_HEAD", "a merge"),
        ("CHERRY_PICK_HEAD", "a cherry-pick"),
        ("REVERT_HEAD", "a revert"),
        ("rebase-merge", "a rebase"),
        ("rebase-apply", "a rebase"),
    ] {
        ensure!(
            !git_dir.join(file).exists(),
            "{what} is not finished here: finish or abort it first"
        );
    }
    ensure!(
        git(top, None, &["ls-files", "--unmerged"])?.is_empty(),
        "there are conflicts here that are not solved yet"
    );
    Ok(())
}

/// A path that differs between two trees.
struct Changed {
    path: Vec<u8>,
    /// New in the second one.
    new: bool,
    /// The first holds a repository here, the second something else.
    was_repository: bool,
}

/// How git writes an entry that is a commit of another repository.
const REPOSITORY: &[u8] = b"160000";

fn changed(top: &Path, now: &str, then: &str) -> Result<Vec<Changed>> {
    let out = git_bytes(
        top,
        None,
        &["diff-tree", "-r", "-z", "--raw", "--no-renames", now, then].map(OsStr::new),
    )?;
    // `:MODE MODE ID ID KIND`, then the path, each ended by a zero.
    let mut parts = out.split(|b| *b == 0);
    let mut found = Vec::new();
    while let (Some(what), Some(path)) = (parts.next(), parts.next()) {
        let fields: Vec<&[u8]> = what.split(|b| *b == b' ').collect();
        let [was, is, _, _, kind] = fields.as_slice() else {
            bail!("git diff-tree answered in an unknown form");
        };
        found.push(Changed {
            path: path.to_vec(),
            new: *kind == b"A",
            // Gone is fine: git leaves a folder that is not empty.
            was_repository: was.strip_prefix(b":") == Some(REPOSITORY)
                && *is != REPOSITORY
                && *kind != b"D",
        });
    }
    Ok(found)
}

/// Refuses when going from the tree `now` to `then` would write where
/// something is that `now` does not hold, and git would overwrite without
/// a word: an ignored file, or the files of a repository inside this one,
/// of which `now` has only the commit id.
fn refuse_to_overwrite(top: &Path, now: &str, then: &str) -> Result<()> {
    let changed = changed(top, now, then)?;
    let listed = git_bytes(top, None, &["ls-tree", "-r", "-z", now].map(OsStr::new))?;
    // `MODE KIND ID<tab>PATH`, true for a repository.
    let held: HashMap<&[u8], bool> = listed
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let tab = entry.iter().position(|b| *b == b'\t')?;
            Some((&entry[tab + 1..], entry.starts_with(REPOSITORY)))
        })
        .collect();
    let in_use = |path: &Path| {
        std::fs::read_dir(top.join(path)).is_ok_and(|mut files| files.next().is_some())
    };
    let mut inside: Vec<String> = Vec::new();
    for entry in &changed {
        let path = Path::new(OsStr::from_bytes(&entry.path));
        // The folder itself, or one a file is to be written into.
        let repository = path.ancestors().find(|at| {
            let held = held.get(at.as_os_str().as_bytes());
            held == Some(&true) && (entry.was_repository || *at != path) && in_use(at)
        });
        if let Some(at) = repository {
            let at = crate::plain::visible(&at.to_string_lossy());
            if !inside.contains(&at) {
                inside.push(at);
            }
        }
    }
    ensure!(
        inside.is_empty(),
        "these folders are a git repository of their own: {}. Their files are in no \
         checkpoint and would be removed. Move them away first. Nothing was touched",
        inside.join(", ")
    );
    let mut in_the_way: Vec<String> = Vec::new();
    for entry in changed.iter().filter(|entry| entry.new) {
        let path = Path::new(OsStr::from_bytes(&entry.path));
        // The file itself, or a file or link where its folder has to be.
        let blocks = path.ancestors().find(|at| {
            !at.as_os_str().is_empty()
                && !held.contains_key(at.as_os_str().as_bytes())
                && top
                    .join(at)
                    .symlink_metadata()
                    .is_ok_and(|found| *at == path || !found.is_dir())
        });
        if let Some(at) = blocks {
            let at = crate::plain::visible(&at.to_string_lossy());
            if !in_the_way.contains(&at) {
                in_the_way.push(at);
            }
        }
    }
    ensure!(
        in_the_way.is_empty(),
        "these files are ignored by git, so they are in no checkpoint, and would be \
         overwritten: {}. Move them away first. Nothing was touched",
        in_the_way.join(", ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A repository with `a.txt` and an ignored `secret.env`.
    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str) -> Self {
            let dir = crate::testdir::root().join(format!("checkpoint-{name}"));
            fs::create_dir_all(&dir).unwrap();
            let repo = Self(dir);
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.name", "t"]);
            repo.git(&["config", "user.email", "t@t"]);
            repo.write("a.txt", "one\n");
            repo.write(".gitignore", "secret.env\nout\n");
            repo.git(&["add", "."]);
            repo.git(&["commit", "-qm", "start"]);
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.0, None, args).unwrap()
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// `None` when there is no such file.
        fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.0.join(path)).ok()
        }

        fn turn(&self, name: &str) {
            let message = subject("api › claude", "14:05");
            take(&self.0, name, &message).unwrap().expect("one taken");
        }

        fn plan(&self, wanted: &str, paths: &[&str]) -> Result<Restore> {
            let paths: Vec<String> = paths.iter().map(ToString::to_string).collect();
            Restore::plan(&self.0, &find(&self.0, wanted)?, &paths)
        }

        fn restore(&self, wanted: &str) -> Result<String> {
            self.plan(wanted, &[])?.run()
        }

        fn befores(&self) -> usize {
            befores(&self.0).unwrap().len()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn takes_checkpoints_without_touching_index_or_branch() {
        let repo = Repo::new("take");
        // Nothing changed yet: no checkpoint.
        assert_eq!(take(&repo.0, "api-1", "turn").unwrap(), None);
        repo.write("a.txt", "two\n");
        repo.write("new.txt", "fresh\n");
        let status = repo.git(&["status", "--porcelain"]);
        let branch = repo.git(&["symbolic-ref", "HEAD"]);
        let first = take(&repo.0, "api-1", "turn 1")
            .unwrap()
            .expect("a checkpoint");
        // The user's index and branch are as before.
        assert_eq!(repo.git(&["status", "--porcelain"]), status);
        assert_eq!(repo.git(&["symbolic-ref", "HEAD"]), branch);
        assert_eq!(repo.git(&["show", &format!("{first}:new.txt")]), "fresh");
        // Again without changes: none; with one: it follows the first.
        assert_eq!(take(&repo.0, "api-1", "turn 2").unwrap(), None);
        repo.write("a.txt", "three\n");
        let second = take(&repo.0, "api-1", "turn 3").unwrap().unwrap();
        assert_eq!(repo.git(&["rev-parse", &format!("{second}^")]), first);
        let left = fs::read_dir(repo.0.join(".git")).unwrap().flatten();
        let left: Vec<_> = left
            .filter(|f| f.file_name().to_string_lossy().starts_with("imkr-"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// Written in the second of the last git command, as long as before:
    /// only the time of the index says that git has to read it again.
    #[test]
    fn a_change_in_the_second_of_the_index_is_not_missed() {
        let repo = Repo::new("racy");
        // The other time of a file, which a test cannot set.
        repo.git(&["config", "core.trustctime", "false"]);
        let second = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let set = |path: &str| {
            let file = fs::File::options().write(true).open(repo.0.join(path));
            file.unwrap().set_modified(second).unwrap();
        };
        set("a.txt");
        repo.git(&["update-index", "--refresh"]);
        repo.write("a.txt", "two\n");
        set("a.txt");
        set(".git/index");
        repo.turn("api-1");
        let taken = find(&repo.0, "1").unwrap().commit;
        assert_eq!(repo.git(&["show", &format!("{taken}:a.txt")]), "two");
    }

    #[test]
    fn a_number_stays_with_its_checkpoint() {
        let repo = Repo::new("numbers");
        for n in 1..=3 {
            repo.write("a.txt", &format!("turn {n}\n"));
            repo.turn("api-1");
        }
        let second = find(&repo.0, "2").unwrap();
        assert_eq!(
            repo.git(&["show", &format!("{}:a.txt", second.commit)]),
            "turn 2"
        );
        // The user commits, makes a branch of a checkpoint, goes on.
        repo.git(&["commit", "-qam", "mine"]);
        repo.git(&["branch", "kept", &second.commit]);
        for n in 4..=SHOWN + 3 {
            repo.write("a.txt", &format!("turn {n}\n"));
            repo.turn("api-1");
        }
        assert_eq!(find(&repo.0, "2").unwrap(), second);
        assert_eq!(find(&repo.0, "api-1:2").unwrap(), second);
        let list = list(&repo.0).unwrap();
        assert!(list.contains("    23  "), "{list}");
        assert!(list.contains("and 3 older"), "{list}");
        // With a second agent the number alone is not enough.
        repo.write("a.txt", "other\n");
        repo.turn("web-1");
        let error = find(&repo.0, "2").unwrap_err().to_string();
        assert!(error.contains("api-1:2, web-1:2"), "{error}");
        assert_eq!(find(&repo.0, "api-1:2").unwrap(), second);
    }

    /// A restore goes only to what imkr took itself.
    #[test]
    fn nothing_but_a_checkpoint_is_found() {
        let repo = Repo::new("refs");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        let commit = find(&repo.0, "1").unwrap().commit;
        for other in [
            "0", "2", "HEAD", "main", "api-1:0", "main:1", "--all", "", ":1",
        ] {
            assert!(find(&repo.0, other).is_err(), "{other}");
        }
        assert!(find(&repo.0, &commit).is_err());
    }

    #[test]
    fn a_restore_brings_all_files_back_and_can_be_undone() {
        let repo = Repo::new("restore");
        repo.write("a.txt", "two\n");
        repo.write("gone/later.txt", "x\n");
        repo.turn("api-1");
        fs::remove_dir_all(repo.0.join("gone")).unwrap();
        repo.write("a.txt", "three\n");
        repo.write("new.txt", "never committed\n");
        repo.write("staged.txt", "staged\n");
        repo.git(&["add", "staged.txt"]);
        let status = repo.git(&["status", "--porcelain"]);
        let staged = repo.git(&["diff", "--cached"]);
        let head = repo.git(&["rev-parse", "HEAD"]);

        let plan = repo.plan("1", &[]).unwrap();
        assert_eq!(
            plan.changes,
            [
                "changes      a.txt",
                "brings back  gone/later.txt",
                "removes      new.txt",
                "removes      staged.txt",
            ]
        );
        // Looking changes nothing.
        assert_eq!(repo.git(&["status", "--porcelain"]), status);
        assert_eq!(repo.befores(), 0);

        let before = plan.run().unwrap();
        assert_eq!(repo.read("a.txt").as_deref(), Some("two\n"));
        assert_eq!(repo.read("gone/later.txt").as_deref(), Some("x\n"));
        assert_eq!(repo.read("new.txt"), None);
        assert_eq!(repo.read("staged.txt"), None);
        assert_eq!(repo.git(&["diff", "--cached"]), staged);
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
        assert!(list(&repo.0).unwrap().contains(&before));

        repo.restore(&before).unwrap();
        assert_eq!(repo.read("new.txt").as_deref(), Some("never committed\n"));
        assert_eq!(repo.read("gone/later.txt"), None);
        assert_eq!(repo.git(&["status", "--porcelain"]), status);
        // Both states before are kept, under names of their own.
        assert_eq!(repo.befores(), 2);
    }

    #[test]
    fn a_restore_of_one_path_leaves_the_others() {
        let repo = Repo::new("path");
        repo.write("a.txt", "two\n");
        repo.write("dir/b.txt", "two\n");
        repo.turn("api-1");
        repo.write("a.txt", "three\n");
        repo.write("dir/b.txt", "three\n");
        repo.write("dir/c.txt", "new\n");
        repo.plan("1", &["dir"]).unwrap().run().unwrap();
        assert_eq!(repo.read("dir/b.txt").as_deref(), Some("two\n"));
        assert_eq!(repo.read("dir/c.txt"), None);
        assert_eq!(repo.read("a.txt").as_deref(), Some("three\n"));
        assert!(repo.plan("1", &["no-such-file"]).is_err());
    }

    /// git overwrites an ignored file without a word, and it is in no
    /// checkpoint: found here, or lost.
    #[test]
    fn an_ignored_file_is_never_overwritten() {
        let repo = Repo::new("ignored");
        repo.write("secret.env", "old\n");
        repo.git(&["add", "-f", "secret.env"]);
        repo.write("out/made.txt", "old\n");
        repo.git(&["add", "-f", "out/made.txt"]);
        repo.turn("api-1");
        // Ignored from now on, and with something else in them.
        repo.git(&["rm", "-q", "--cached", "secret.env", "out/made.txt"]);
        repo.write("secret.env", "my only key\n");
        let error = format!("{:#}", repo.restore("1").unwrap_err());
        assert!(
            error.contains("secret.env, out/made.txt")
                || error.contains("out/made.txt, secret.env"),
            "{error}"
        );
        assert_eq!(repo.read("secret.env").as_deref(), Some("my only key\n"));
        // An ignored file where the folder has to be.
        fs::remove_dir_all(repo.0.join("out")).unwrap();
        fs::remove_file(repo.0.join("secret.env")).unwrap();
        repo.write("out", "a file now\n");
        let error = format!("{:#}", repo.restore("1").unwrap_err());
        assert!(error.contains("overwritten: out."), "{error}");
        assert_eq!(repo.read("out").as_deref(), Some("a file now\n"));
        // Out of the way, it goes.
        fs::remove_file(repo.0.join("out")).unwrap();
        repo.restore("1").unwrap();
        assert_eq!(repo.read("secret.env").as_deref(), Some("old\n"));
    }

    /// Of a repository inside this one a checkpoint holds the commit id,
    /// not the files, and git removes its folder without a look when a file
    /// or link takes its place.
    #[test]
    fn a_repository_inside_is_never_removed() {
        for kind in ["file", "link", "folder"] {
            let repo = Repo::new(&format!("inside-{kind}"));
            let lib = repo.0.join("lib");
            match kind {
                "file" => repo.write("lib", "a file\n"),
                "link" => std::os::unix::fs::symlink("a.txt", &lib).unwrap(),
                _ => repo.write("lib/old.txt", "old\n"),
            }
            repo.turn("api-1");
            if kind == "folder" {
                fs::remove_dir_all(&lib).unwrap();
            } else {
                fs::remove_file(&lib).unwrap();
            }
            repo.write("lib/work.txt", "committed there\n");
            let inner = |args: &[&str]| git(&lib, None, args).unwrap();
            inner(&["init", "-q"]);
            inner(&["add", "."]);
            let id = ["-c", "user.name=t", "-c", "user.email=t@t"];
            inner(&[&id[..], &["commit", "-qm", "inner"]].concat());
            repo.write("lib/notes.txt", "never committed\n");
            let error = format!("{:#}", repo.restore("1").unwrap_err());
            assert!(
                error.contains("repository of their own: lib."),
                "{kind}: {error}"
            );
            assert_eq!(
                repo.read("lib/notes.txt").as_deref(),
                Some("never committed\n")
            );
            assert_eq!(inner(&["log", "--format=%s"]), "inner");
        }
    }

    /// Commits of the repository that look like imkr's, e.g. in a clone.
    #[test]
    fn a_commit_that_looks_like_a_checkpoint_is_none() {
        let repo = Repo::new("looks-like");
        repo.write("a.txt", "not imkr's\n");
        repo.git(&["commit", "-qam", &subject("api › claude", "13:00")]);
        for n in 1..=2 {
            repo.write("a.txt", &format!("turn {n}\n"));
            repo.turn("api-1");
        }
        let first = find(&repo.0, "1").unwrap().commit;
        assert_eq!(repo.git(&["show", &format!("{first}:a.txt")]), "turn 1");
        assert!(find(&repo.0, "3").is_err());
    }

    /// Written between the look and the restore: kept.
    #[test]
    fn what_was_written_in_the_meantime_is_kept() {
        let repo = Repo::new("meantime");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        repo.write("a.txt", "three\n");
        let plan = repo.plan("1", &[]).unwrap();
        repo.write("a.txt", "just typed\n");
        let error = plan.run().unwrap_err().to_string();
        assert!(error.contains("in the meantime"), "{error}");
        assert_eq!(repo.read("a.txt").as_deref(), Some("just typed\n"));
        assert_eq!(repo.befores(), 0);
    }

    /// git does not look at a file marked as unchanged, so it is in no
    /// checkpoint as it is now: refused, not overwritten.
    #[test]
    fn a_file_git_was_told_not_to_look_at_is_kept() {
        for flag in ["--assume-unchanged", "--skip-worktree"] {
            let repo = Repo::new(&format!("marked{flag}"));
            repo.write("a.txt", "two\n");
            repo.turn("api-1");
            repo.write("a.txt", "one\n");
            repo.git(&["update-index", flag, "a.txt"]);
            repo.write("a.txt", "local settings\n");
            assert!(repo.restore("1").is_err(), "{flag}");
            assert_eq!(
                repo.read("a.txt").as_deref(),
                Some("local settings\n"),
                "{flag}"
            );
        }
    }

    #[test]
    fn nothing_is_touched_when_the_state_before_cannot_be_kept() {
        let repo = Repo::new("keep");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        repo.write("a.txt", "three\n");
        // A file where the refs have to go.
        repo.write(".git/refs/imkr/before-restore", "");
        let error = format!("{:#}", repo.restore("1").unwrap_err());
        assert!(error.contains("nothing was touched"), "{error}");
        assert_eq!(repo.read("a.txt").as_deref(), Some("three\n"));
    }

    #[test]
    fn a_merge_in_between_is_left_alone() {
        let repo = Repo::new("merge");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        repo.git(&["checkout", "-q", "-b", "side"]);
        repo.git(&["commit", "-qam", "side"]);
        repo.git(&["checkout", "-q", "main"]);
        repo.write("a.txt", "mine\n");
        repo.git(&["commit", "-qam", "mine"]);
        assert!(git(&repo.0, None, &["merge", "-q", "side"]).is_err());
        let half = repo.read("a.txt");
        let error = repo.restore("1").unwrap_err().to_string();
        assert!(error.contains("a merge is not finished"), "{error}");
        // Conflicts without a merge, as `git stash pop` leaves them.
        fs::remove_file(repo.0.join(".git/MERGE_HEAD")).unwrap();
        let error = repo.restore("1").unwrap_err().to_string();
        assert!(error.contains("conflicts"), "{error}");
        assert_eq!(repo.read("a.txt"), half);
    }

    /// Two agents of one repository end their turns at once.
    #[test]
    fn checkpoints_at_the_same_time_do_not_mix() {
        let repo = Repo::new("at-once");
        repo.write("a.txt", "two\n");
        std::thread::scope(|all| {
            for n in 0..6 {
                let repo = &repo;
                all.spawn(move || repo.turn(&format!("api-{n}")));
            }
        });
        for n in 0..6 {
            let taken = find(&repo.0, &format!("api-{n}:1")).unwrap();
            assert_eq!(
                repo.git(&["show", &format!("{}:a.txt", taken.commit)]),
                "two"
            );
        }
    }
}
