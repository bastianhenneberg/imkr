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
    output_of(&mut git, &[0])
}

/// What `git` wrote, if it ends with one of `well`.
fn output_of(git: &mut Command, well: &[i32]) -> Result<Vec<u8>> {
    let output = git.output().context("could not run git")?;
    if !output
        .status
        .code()
        .is_some_and(|code| well.contains(&code))
    {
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

/// A file or folder of our own in the git directory: an index that is not
/// the user's, a list for git to read. Gone when dropped.
struct Scratch(PathBuf);

impl Scratch {
    /// The path for one, nothing is made yet. Each has its own name: the
    /// server takes checkpoints of several agents at once, in the same
    /// repository too.
    fn new(git_dir: &Path) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(git_dir.join(format!("imkr-checkpoint-{}-{n}", std::process::id())))
    }

    /// `paths` as a file, each ended by a zero.
    fn list<'a>(git_dir: &Path, paths: impl Iterator<Item = &'a [u8]>) -> Result<Self> {
        let list = Self::new(git_dir);
        let paths: Vec<u8> = paths.flat_map(|p| [p, b"\0"].concat()).collect();
        std::fs::write(&list.0, paths).context("could not write in the git directory")?;
        Ok(list)
    }

    fn open(&self) -> Result<std::fs::File> {
        std::fs::File::open(&self.0).context("could not read in the git directory")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if std::fs::remove_file(&self.0).is_err() {
            let _ = std::fs::remove_dir(&self.0);
        }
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

/// An index of our own that is like the user's.
fn index_of(top: &Path) -> Result<Scratch> {
    let git_dir = git_dir_of(top)?;
    let index = Scratch::new(&git_dir);
    // The user's knows which files did not change since, so only changed
    // ones are read again.
    if copy_index(&git_dir.join("index"), &index.0).is_err() {
        git(top, Some(&index.0), &["read-tree", "HEAD"])?;
    }
    Ok(index)
}

/// Writes the state of every file in the checkout `top`, new ones too, as
/// a tree into the repository. Ignored files are not part of it, and nor
/// are the new ones in `left`: of them nothing is written at all.
fn tree_now(top: &Path, left: &HashSet<Vec<u8>>) -> Result<String> {
    let index = index_of(top)?;
    if left.is_empty() {
        git(top, Some(&index.0), &["add", "--all", "--", "."])?;
    } else {
        git(top, Some(&index.0), &["add", "--update", "--", "."])?;
        let new = new_files(top, &index)?;
        let new = new.iter().filter(|path| !left.contains(*path));
        let list = Scratch::list(&git_dir_of(top)?, new.map(|path| bare(path)))?;
        let mut add = command(top, Some(&index.0));
        add.args(["update-index", "--add", "-z", "--stdin"]);
        output_of(add.stdin(list.open()?), &[0])?;
    }
    git(top, Some(&index.0), &["write-tree"])
}

/// The files that are neither in `index` nor ignored. A repository inside
/// this one is a single entry, which ends in a slash.
fn new_files(top: &Path, index: &Scratch) -> Result<Vec<Vec<u8>>> {
    let list = ["ls-files", "--others", "--exclude-standard", "-z"];
    let out = git_bytes(top, Some(&index.0), &list.map(OsStr::new))?;
    Ok(paths_in(&out).map(<[u8]>::to_vec).collect())
}

/// The paths in what git writes with `-z`.
fn paths_in(out: &[u8]) -> impl Iterator<Item = &[u8]> {
    out.split(|b| *b == 0).filter(|path| !path.is_empty())
}

/// A path without the slash `new_files` may end it in.
fn bare(path: &[u8]) -> &[u8] {
    path.strip_suffix(b"/").unwrap_or(path)
}

/// Everything in the tree of `commit`, as git lists it, see `entries`.
fn listing(top: &Path, commit: &str) -> Result<Vec<u8>> {
    git_bytes(top, None, &["ls-tree", "-r", "-z", commit].map(OsStr::new))
}

/// The entries of a `listing`, `MODE KIND ID<tab>PATH`, each with its path.
fn entries(listing: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    paths_in(listing).filter_map(|entry| {
        let tab = entry.iter().position(|b| *b == b'\t')?;
        Some((entry, &entry[tab + 1..]))
    })
}

/// The `.gitignore` files in a `listing`, as entries.
fn rules_in(listing: &[u8]) -> Vec<&[u8]> {
    let rules = entries(listing).filter(|(entry, path)| {
        // git reads none that is a link.
        entry.starts_with(b"100") && path.rsplit(|b| *b == b'/').next() == Some(b".gitignore")
    });
    rules.map(|(entry, _)| entry).collect()
}

/// Puts `new`, entries as in a listing, into `index`.
fn put(top: &Path, index: &Scratch, new: &[&[u8]]) -> Result<()> {
    let list = Scratch::list(&git_dir_of(top)?, new.iter().copied())?;
    let mut put = command(top, Some(&index.0));
    put.args(["update-index", "-z", "--index-info"]);
    output_of(put.stdin(list.open()?), &[0]).map(drop)
}

/// Those of `paths` which the `.gitignore` files `rules` ignore.
fn ignored_by(top: &Path, rules: &[&[u8]], paths: &[Vec<u8>]) -> Result<Vec<Vec<u8>>> {
    if rules.is_empty() || paths.is_empty() {
        return Ok(Vec::new());
    }
    let git_dir = git_dir_of(top)?;
    // git takes a `.gitignore` from the index when it is not in the
    // checkout and marked as left out on purpose. So: an empty checkout,
    // and nothing else in the index. git fails on a path that is inside a
    // repository the index has.
    let index = Scratch::new(&git_dir);
    put(top, &index, rules)?;
    let all = git_bytes(top, Some(&index.0), &["ls-files", "-z"].map(OsStr::new))?;
    let all = Scratch::list(&git_dir, paths_in(&all))?;
    let mut mark = command(top, Some(&index.0));
    mark.args(["update-index", "-z", "--skip-worktree", "--stdin"]);
    output_of(mark.stdin(all.open()?), &[0])?;
    let empty = Scratch::new(&git_dir);
    std::fs::create_dir(&empty.0).context("could not write in the git directory")?;
    let list = Scratch::list(&git_dir, paths.iter().map(Vec::as_slice))?;
    let mut check = command(&empty.0, Some(&index.0));
    check
        .env("GIT_DIR", &git_dir)
        .env("GIT_WORK_TREE", &empty.0);
    check.args(["check-ignore", "-z", "--stdin"]);
    // It ends with 1 when none is ignored.
    let ignored = output_of(check.stdin(list.open()?), &[0, 1])?;
    Ok(paths_in(&ignored).map(<[u8]>::to_vec).collect())
}

/// The files of a checkout as they are, next to a checkpoint.
///
/// A checkpoint says nothing about a file its own `.gitignore` ignored,
/// even if the one there now does not: that it holds none does not mean
/// that there was none. Such files are left where they are, and out of the
/// repository: an `.env`, a folder of packages. So are those that were
/// ignored before an earlier restore, which may have changed the rules.
#[derive(Debug)]
struct Now {
    tree: String,
    left: HashSet<Vec<u8>>,
    /// The commits by whose `.gitignore` they were left out.
    rules: Vec<String>,
}

fn now_beside(top: &Path, checkpoint: &Checkpoint) -> Result<Now> {
    // Itself, and for the state before a restore the commits by which that
    // one left files out, see `Restore::keep`.
    let parents = ["log", "-1", "--format=%P", &checkpoint.commit, "--"];
    let parents = git(top, None, &parents)?;
    let parents = parents.split_whitespace().skip(1).map(str::to_owned);
    let mut by = vec![checkpoint.commit.clone()];
    by.extend(parents);
    let (left, rules) = left_out(top, &checkpoint.commit, by)?;
    Ok(Now {
        tree: tree_now(top, &left)?,
        left,
        rules,
    })
}

/// The new files that are not in `commit` and that the `.gitignore` files
/// of one in `by` ignore, or those of a state before a restore: it may have
/// taken the `.gitignore` away that names a file. Also the commits whose
/// `.gitignore` files did it.
fn left_out(
    top: &Path,
    commit: &str,
    mut by: Vec<String>,
) -> Result<(HashSet<Vec<u8>>, Vec<String>)> {
    let mut new = new_files(top, &index_of(top)?)?;
    let held = listing(top, commit)?;
    let held: HashSet<&[u8]> = entries(&held).map(|(_, path)| path).collect();
    new.retain(|path| !held.contains(bare(path)));
    by.extend(befores(top)?.into_iter().map(|before| before.commit));
    let mut left = HashSet::new();
    let mut rules = Vec::new();
    let mut seen = HashSet::new();
    for commit in by {
        if new.is_empty() {
            break;
        }
        let all = listing(top, &commit)?;
        let its = rules_in(&all);
        if !seen.insert(its.concat()) {
            continue;
        }
        let ignored: HashSet<Vec<u8>> = ignored_by(top, &its, &new)?.into_iter().collect();
        if !ignored.is_empty() {
            new.retain(|path| !ignored.contains(path));
            left.extend(ignored);
            rules.push(commit);
        }
    }
    Ok((left, rules))
}

/// Puts into `index` what the tree `now` has where `commit` has a repository
/// inside this one. Of that one it has the commit id alone, so it cannot
/// bring it back, and says nothing about files that are there since.
fn keep_repositories(top: &Path, index: &Scratch, commit: &str, now: &str) -> Result<()> {
    let held = listing(top, commit)?;
    let repositories = entries(&held).filter(|(entry, _)| entry.starts_with(REPOSITORY));
    let repositories: HashSet<&[u8]> = repositories.map(|(_, path)| path).collect();
    if repositories.is_empty() {
        return Ok(());
    }
    // An entry without a mode takes the path out. Before the others: git
    // has no path next to one below it.
    let out = |path: &&[u8]| [b"0 ", "0".repeat(commit.len()).as_bytes(), b"\t", path].concat();
    let out: Vec<Vec<u8>> = repositories.iter().map(out).collect();
    let mut new: Vec<&[u8]> = out.iter().map(Vec::as_slice).collect();
    let now = listing(top, now)?;
    let inside = |path: &[u8]| {
        let mut folders = Path::new(OsStr::from_bytes(path)).ancestors();
        folders.any(|at| repositories.contains(at.as_os_str().as_bytes()))
    };
    new.extend(
        entries(&now)
            .filter(|(_, path)| inside(path))
            .map(|(entry, _)| entry),
    );
    put(top, index, &new)
}

fn tree_of(top: &Path, commit: &str) -> Result<String> {
    git(top, None, &["rev-parse", &format!("{commit}^{{tree}}")])
}

/// Takes a checkpoint of the repository `dir` is in, as `name` (e.g.
/// `api-3`), with `message`: a commit of every file there, new ones too,
/// following the last checkpoint of that name, or the current commit for
/// the first. `None` when nothing changed since the last one. What was
/// ignored before a restore is left out, unless the last one has it.
pub fn take(dir: &Path, name: &str, message: &str) -> Result<Option<String>> {
    let top = top_of(dir)?;
    let head = git(&top, None, &["rev-parse", "--verify", "HEAD"])?;
    let reference = format!("{REFS}/{name}");
    let parent = git(
        &top,
        None,
        &["rev-parse", "--verify", "--quiet", &reference],
    )
    .ok();
    let last = parent.as_deref().unwrap_or(&head);
    let (left, _) = left_out(&top, last, Vec::new())?;
    let tree = tree_now(&top, &left)?;
    if tree == tree_of(&top, last)? {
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
    let now = now_beside(&top_of(dir)?, checkpoint)?.tree;
    let status = command(dir, None)
        .args([
            "--literal-pathspecs",
            "diff",
            &checkpoint.commit,
            &now,
            "--",
        ])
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
    now: Now,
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
        let now = now_beside(&top, checkpoint)?;
        let index = Scratch::new(&git_dir_of(&top)?);
        if paths.is_empty() {
            git(&top, Some(&index.0), &["read-tree", &checkpoint.commit])?;
        } else {
            git(&top, Some(&index.0), &["read-tree", &now.tree])?;
            let source = format!("--source={}", checkpoint.commit);
            let mut args = vec!["--literal-pathspecs", "restore", "--staged", &source, "--"];
            args.extend(paths.iter().map(String::as_str));
            git(dir, Some(&index.0), &args)?;
        }
        keep_repositories(&top, &index, &checkpoint.commit, &now.tree)?;
        let then = git(&top, Some(&index.0), &["write-tree"])?;
        refuse_to_overwrite(&top, &now.tree, &then)?;
        let changes = changed(&top, &now.tree, &then)?;
        let changes = changes.iter().filter(|entry| entry.file).map(|entry| {
            let what = match entry {
                Changed { new: true, .. } => "brings back",
                Changed { gone: true, .. } => "removes",
                _ => "changes",
            };
            format!("{what:<12} {}", String::from_utf8_lossy(&entry.path))
        });
        let changes = changes.collect();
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
            tree_now(&self.top, &self.now.left)? == self.now.tree,
            "the files changed in the meantime: nothing was touched, look again"
        );
        let kept = self.keep()?;
        let index = Scratch::new(&git_dir_of(&self.top)?);
        // Read from the tree, not copied from the user's: a file marked
        // there as unchanged or skipped is looked at like any other.
        git(&self.top, Some(&index.0), &["read-tree", &self.now.tree])?;
        // Fails when a file differs, and so does the next step.
        let _ = git(
            &self.top,
            Some(&index.0),
            &["update-index", "-q", "--refresh"],
        );
        refuse_to_overwrite(&self.top, &self.now.tree, &self.then)?;
        git(
            &self.top,
            Some(&index.0),
            &[
                "read-tree",
                "-m",
                "-u",
                "--no-recurse-submodules",
                &self.now.tree,
                &self.then,
            ],
        )
        .with_context(|| {
            format!(
                "git did not bring all files back. The files from before: \
                 imkr checkpoints restore {kept}"
            )
        })?;
        let there = self.not_removed()?;
        ensure!(
            there.is_empty(),
            "these files could not be removed and are still there: {}. All others are as in {}. \
             To undo it: imkr checkpoints restore {kept}",
            there.join(", "),
            self.label,
        );
        Ok(kept)
    }

    /// The files that should be gone and are not. git only warns about one
    /// it cannot remove, in a folder that is write-protected; a file it
    /// cannot write is an error.
    fn not_removed(&self) -> Result<Vec<String>> {
        let mut there = Vec::new();
        for entry in changed(&self.top, &self.now.tree, &self.then)? {
            let path = Path::new(OsStr::from_bytes(&entry.path));
            // A file or link that took the place of its folder is another.
            let mut folders = path.ancestors().skip(1);
            let gone = folders.any(|at| self.top.join(at).is_symlink());
            let found = self.top.join(path).symlink_metadata();
            if entry.gone && !gone && found.is_ok_and(|found| !found.is_dir()) {
                there.push(crate::plain::visible(&path.to_string_lossy()));
            }
        }
        Ok(there)
    }

    /// Keeps the files as they are, as a commit under a name not used yet.
    /// The commits by whose rules some are not in it follow HEAD as its
    /// parents: going back to it, those files are left alone again.
    fn keep(&self) -> Result<String> {
        let message = format!("{SUBJECT}before restoring {}", self.label);
        let mut args = vec!["commit-tree", &self.now.tree, "-m", &message, "-p", "HEAD"];
        args.extend(self.now.rules.iter().flat_map(|commit| ["-p", commit]));
        let commit = git(&self.top, None, &args)?;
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
    /// Not in the second one.
    gone: bool,
    /// A file on one side at least. Of a repository inside this one a
    /// checkpoint has the commit id alone: nothing to bring back.
    file: bool,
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
            gone: *kind == b"D",
            file: [was.strip_prefix(b":").unwrap_or(was), is]
                .iter()
                .any(|mode| ![REPOSITORY, b"000000"].contains(mode)),
            // Gone is fine: git leaves a folder that is not empty.
            was_repository: was.strip_prefix(b":") == Some(REPOSITORY)
                && *is != REPOSITORY
                && *kind != b"D",
        });
    }
    Ok(found)
}

/// What is in the way of a new file at `path` and not `held`, so that git
/// would not know it: a file there or where its folder has to be, or one in
/// a folder that is there.
fn blocking(top: &Path, path: &Path, held: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut from_top: Vec<&Path> = path.ancestors().collect();
    from_top.pop();
    for at in from_top.into_iter().rev() {
        // git takes away what it holds, and nothing is below a file. A link
        // is not followed: what it points to is not in this repository.
        if held(at) {
            return None;
        }
        match top.join(at).symlink_metadata() {
            Err(_) => return None,
            Ok(found) if !found.is_dir() => return Some(at.to_owned()),
            Ok(_) if at == path => return not_held_in(top, at, &held),
            Ok(_) => {}
        }
    }
    None
}

/// A file in the folder `at` that is not `held`; the folder itself if it
/// cannot be read.
fn not_held_in(top: &Path, at: &Path, held: &impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let Ok(entries) = std::fs::read_dir(top.join(at)) else {
        return Some(at.to_owned());
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return Some(at.to_owned());
        };
        let path = at.join(entry.file_name());
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if let Some(found) = not_held_in(top, &path, held) {
                return Some(found);
            }
        } else if !held(&path) {
            return Some(path);
        }
    }
    None
}

/// Refuses when going from the tree `now` to `then` would write where
/// something is that `now` does not hold, and git would overwrite without
/// a word: an ignored file, or the files of a repository inside this one,
/// of which `now` has only the commit id.
fn refuse_to_overwrite(top: &Path, now: &str, then: &str) -> Result<()> {
    let changed = changed(top, now, then)?;
    let listed = listing(top, now)?;
    // True for a repository.
    let held: HashMap<&[u8], bool> = entries(&listed)
        .map(|(entry, path)| (path, entry.starts_with(REPOSITORY)))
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
        if let Some(at) = blocking(top, path, |at| held.contains_key(at.as_os_str().as_bytes())) {
            let at = crate::plain::visible(&at.to_string_lossy());
            if !in_the_way.contains(&at) {
                in_the_way.push(at);
            }
        }
    }
    ensure!(
        in_the_way.is_empty(),
        "these files are in no checkpoint and would be overwritten: {}. git ignores them, \
         or they belong to a repository of their own. Move them away first. Nothing was touched",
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

    /// With an older `.gitignore` back, files ignored before look like new
    /// ones. The undo neither removes them nor puts them into the
    /// repository, and nor does doing it all again.
    #[test]
    fn an_undo_leaves_ignored_files_where_they_are() {
        let repo = Repo::new("undo-ignored");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        repo.write(".gitignore", "secret.env\nout\n.env\nnode_modules/\n");
        repo.write(".env", "KEY=1\n");
        repo.write("node_modules/p/i.js", "js\n");
        repo.write("new.txt", "mine\n");
        let status = repo.git(&["status", "--porcelain", "--ignored"]);
        let mut undo = repo.restore("1").unwrap();
        for undone in [true, false, true] {
            undo = repo.restore(&undo).unwrap();
            assert_eq!(repo.read(".env").as_deref(), Some("KEY=1\n"));
            assert_eq!(repo.read("node_modules/p/i.js").as_deref(), Some("js\n"));
            assert_eq!(repo.read("new.txt").is_some(), undone);
        }
        assert_eq!(repo.git(&["status", "--porcelain", "--ignored"]), status);
        let kept = ["log", "--all", "--format=%h", "--", ".env", "node_modules"];
        assert_eq!(repo.git(&kept), "", "ignored files are in the repository");
    }

    /// A checkpoint says nothing about a file it ignored: it stays, also
    /// when the way back goes by rules that do not ignore it.
    #[test]
    fn what_the_checkpoint_ignored_is_left_alone() {
        let repo = Repo::new("left-alone");
        repo.write(".gitignore", "*.log\n");
        repo.write("dir/a.txt", "two\n");
        repo.turn("api-1");
        repo.write(".gitignore", "");
        repo.write("dir/a.txt", "three\n");
        repo.write("dir/new.log", "a log\n");
        repo.write("top.log", "a log\n");
        repo.write("dir/new.txt", "new\n");
        let logs = || (repo.read("dir/new.log"), repo.read("top.log"));
        let both = logs();
        let plan = repo.plan("1", &["dir"]).unwrap();
        assert_eq!(
            plan.changes,
            ["changes      dir/a.txt", "removes      dir/new.txt"]
        );
        // The `.gitignore` of now stays, and ignores no log.
        let before = plan.run().unwrap();
        assert_eq!(logs(), both);
        let undone = repo.restore(&before).unwrap();
        assert_eq!(logs(), both);
        assert_eq!(repo.read("dir/a.txt").as_deref(), Some("three\n"));
        repo.restore(&undone).unwrap();
        assert_eq!(logs(), both);
        assert_eq!(repo.read("dir/new.txt"), None);
    }

    #[test]
    fn a_file_that_became_a_folder_can_be_undone() {
        let repo = Repo::new("folder");
        repo.write("conf/x", "x\n");
        repo.turn("api-1");
        fs::remove_dir_all(repo.0.join("conf")).unwrap();
        repo.write("conf", "a file now\n");
        let before = repo.restore("1").unwrap();
        assert_eq!(repo.read("conf/x").as_deref(), Some("x\n"));
        repo.restore(&before).unwrap();
        assert_eq!(repo.read("conf").as_deref(), Some("a file now\n"));
        // A file in it that is in no checkpoint is what stands in the way.
        repo.restore("1").unwrap();
        repo.write("conf/deep/secret.env", "my only key\n");
        let error = format!("{:#}", repo.restore(&before).unwrap_err());
        assert!(
            error.contains("overwritten: conf/deep/secret.env."),
            "{error}"
        );
        assert_eq!(repo.read("conf/x").as_deref(), Some("x\n"));
    }

    /// The link goes, what it points to is not looked at and stays.
    #[test]
    fn a_folder_that_became_a_link_comes_back() {
        let repo = Repo::new("link");
        let away = Repo::new("link-away");
        away.write("x", "elsewhere\n");
        repo.write("conf/x", "x\n");
        repo.turn("api-1");
        fs::remove_dir_all(repo.0.join("conf")).unwrap();
        std::os::unix::fs::symlink(&away.0, repo.0.join("conf")).unwrap();
        let before = repo.restore("1").unwrap();
        assert_eq!(repo.read("conf/x").as_deref(), Some("x\n"));
        repo.restore(&before).unwrap();
        assert!(repo.0.join("conf").is_symlink());
        assert_eq!(away.read("x").as_deref(), Some("elsewhere\n"));
    }

    /// git only warns about a file it cannot remove, and ends well.
    #[test]
    fn a_file_that_could_not_be_removed_is_said() {
        use std::os::unix::fs::PermissionsExt;
        let repo = Repo::new("removed");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        repo.write("a.txt", "three\n");
        repo.write("locked/new.txt", "x\n");
        let locked = repo.0.join("locked");
        let mode = |m| fs::set_permissions(&locked, fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        // Root writes everywhere.
        let writes = fs::write(locked.join("probe"), "").is_ok();
        let done = (!writes).then(|| repo.restore("1"));
        mode(0o755);
        let Some(done) = done else { return };
        let error = format!("{:#}", done.unwrap_err());
        assert!(error.contains("locked/new.txt"), "{error}");
        assert!(error.contains("restore before-001"), "{error}");
        // It works as said.
        repo.restore("before-001").unwrap();
        assert_eq!(repo.read("a.txt").as_deref(), Some("three\n"));
        assert_eq!(repo.read("locked/new.txt").as_deref(), Some("x\n"));
    }

    /// A file the state before a restore does hold comes back from it, also
    /// when the rules by which that one left others out name it.
    #[test]
    fn a_file_that_is_held_is_not_left_alone() {
        let repo = Repo::new("held");
        repo.write(".gitignore", "*.log\n");
        repo.turn("api-1");
        repo.write(".gitignore", "");
        repo.write("mine.log", "one\n");
        repo.git(&["add", "mine.log"]);
        repo.write("new.log", "a log\n");
        let before = repo.restore("1").unwrap();
        assert_eq!(repo.read("mine.log"), None);
        // Written anew, and known to nobody but that state.
        repo.git(&["rm", "-q", "--cached", "mine.log"]);
        repo.write(".gitignore", "");
        repo.write("mine.log", "two\n");
        repo.restore(&before).unwrap();
        assert_eq!(repo.read("mine.log").as_deref(), Some("one\n"));
        assert_eq!(repo.read("new.log").as_deref(), Some("a log\n"));
    }

    /// What is listed is what happens, by the name the file has.
    #[test]
    fn a_path_is_no_pattern_and_names_are_shown_as_they_are() {
        let repo = Repo::new("names");
        for name in ["[i]", "i", "gr\u{fc}n"] {
            repo.write(name, "two\n");
        }
        repo.turn("api-1");
        for name in ["[i]", "i", "gr\u{fc}n"] {
            repo.write(name, "three\n");
        }
        let plan = |paths: &[&str]| repo.plan("1", paths).unwrap();
        assert_eq!(plan(&["[i]"]).changes, ["changes      [i]"]);
        assert_eq!(plan(&["gr\u{fc}n"]).changes, ["changes      gr\u{fc}n"]);
        // A repository made since stays, so it is not listed.
        repo.write("lib/work.txt", "x\n");
        let inner = |args: &[&str]| git(&repo.0.join("lib"), None, args).unwrap();
        inner(&["init", "-q"]);
        let id = ["-c", "user.name=t", "-c", "user.email=t@t"];
        inner(&[&id[..], &["commit", "-q", "--allow-empty", "-m", "inner"]].concat());
        assert!(plan(&[]).changes.iter().all(|line| !line.contains("lib")));
    }

    /// Its `.git` taken away since, so that its files belong to this one:
    /// a checkpoint from before knows nothing of them, and they stay.
    #[test]
    fn a_repository_inside_that_is_none_any_more_blocks_nothing() {
        let repo = Repo::new("none-any-more");
        repo.write("a.txt", "two\n");
        repository_inside(&repo, "lib");
        repo.turn("api-1");
        fs::remove_dir_all(repo.0.join("lib/.git")).unwrap();
        repo.write("lib/deep/new.txt", "new\n");
        for paths in [&["a.txt"][..], &[]] {
            repo.write("a.txt", "three\n");
            let plan = repo.plan("1", paths).unwrap();
            assert_eq!(plan.changes, ["changes      a.txt"]);
            let before = plan.run().unwrap();
            assert_eq!(repo.read("a.txt").as_deref(), Some("two\n"));
            assert!(repo.read("lib/work.txt").is_some());
            assert!(repo.read("lib/deep/new.txt").is_some());
            repo.restore(&before).unwrap();
            assert_eq!(repo.read("a.txt").as_deref(), Some("three\n"));
        }
        // Gone: no empty folder in its place.
        fs::remove_dir_all(repo.0.join("lib")).unwrap();
        repo.write("a.txt", "three\n");
        repo.restore("1").unwrap();
        assert!(!repo.0.join("lib").exists());
        // Now a file, and committed here.
        repo.write("lib", "a file\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-qm", "lib is a file"]);
        repo.restore("1").unwrap();
        assert_eq!(repo.read("lib").as_deref(), Some("a file\n"));
    }

    /// Two checkpoints older than the `.gitignore`, one after the other: the
    /// second restore is no reason to take the ignored files.
    #[test]
    fn going_back_further_leaves_ignored_files_too() {
        let repo = Repo::new("further");
        for text in ["one\n", "two\n", "three\n"] {
            repo.write("b.txt", text);
            repo.turn("api-1");
        }
        repo.write(".gitignore", "secret.env\nout\n.env\n");
        repo.write(".env", "KEY=1\n");
        let first = repo.restore("3").unwrap();
        // For some files only, which does not change that.
        let plan = repo.plan("2", &["b.txt"]).unwrap();
        assert_eq!(plan.changes, ["changes      b.txt"]);
        plan.run().unwrap();
        let last = repo.restore("1").unwrap();
        for back in [&last, &first] {
            assert_eq!(repo.read(".env").as_deref(), Some("KEY=1\n"));
            repo.restore(back).unwrap();
        }
        assert_eq!(repo.read(".env").as_deref(), Some("KEY=1\n"));
        assert_eq!(repo.git(&["log", "--all", "--format=%h", "--", ".env"]), "");
    }

    /// Each of two earlier restores took rules away that name one of them.
    #[test]
    fn rules_of_several_restores_count_together() {
        let repo = Repo::new("several");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        for (rule, file) in [(".env\n", ".env"), ("pkg/\n", "pkg/big.js")] {
            repo.write(".gitignore", rule);
            repo.write(file, "mine\n");
            repo.restore("1").unwrap();
        }
        repo.write("a.txt", "three\n");
        repo.turn("api-1");
        repo.restore("1").unwrap();
        for file in [".env", "pkg/big.js"] {
            assert_eq!(repo.read(file).as_deref(), Some("mine\n"));
            assert_eq!(repo.git(&["log", "--all", "--format=%h", "--", file]), "");
        }
    }

    /// A turn after a restore that took the `.gitignore` away is no reason
    /// to take the ignored files either.
    #[test]
    fn a_turn_after_going_back_leaves_ignored_files_out() {
        let repo = Repo::new("turn-after");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        repo.write(".gitignore", "*.env\npkg/\n");
        repo.write("sub/.env", "KEY=1\n");
        repo.write("pkg/big.js", "x\n");
        let before = repo.restore("1").unwrap();
        // Its files and folders are new here; only the others are taken.
        repo.write("sub/made.txt", "made\n");
        repo.turn("api-1");
        // The first one of another agent too, which follows HEAD.
        repo.write("sub/more.txt", "more\n");
        repo.turn("api-2");
        for name in ["api-1", "api-2"] {
            let tree = ["ls-tree", "-r", "--name-only", &format!("{REFS}/{name}")];
            let held = repo.git(&tree);
            assert!(held.contains("sub/made.txt"), "{held}");
            assert!(!held.contains(".env") && !held.contains("pkg"), "{held}");
        }
        assert_eq!(
            repo.git(&["log", "--all", "--format=%h", "--", "sub/.env"]),
            ""
        );
        // Nothing else changed: no checkpoint.
        repo.write("sub/.env", "KEY=2\n");
        assert!(take(&repo.0, "api-2", "x").unwrap().is_none());
        repo.restore(&before).unwrap();
        assert_eq!(repo.read("sub/.env").as_deref(), Some("KEY=2\n"));
        assert!(repo.read("pkg/big.js").is_some());
        // Added by hand it is a file like any other.
        repo.git(&["add", "-f", "sub/.env"]);
        repo.turn("api-2");
        let held = repo.git(&["ls-tree", "-r", "--name-only", &format!("{REFS}/api-2")]);
        assert!(held.contains("sub/.env"), "{held}");
    }

    /// A repository of its own in `lib`, with a file it does not know.
    fn repository_inside(repo: &Repo, at: &str) {
        repo.write(&format!("{at}/work.txt"), "committed there\n");
        let inner = |args: &[&str]| git(&repo.0.join(at), None, args).unwrap();
        inner(&["init", "-q"]);
        inner(&["add", "."]);
        let id = ["-c", "user.name=t", "-c", "user.email=t@t"];
        inner(&[&id[..], &["commit", "-qm", "inner"]].concat());
        repo.write(&format!("{at}/notes.txt"), "never committed\n");
    }

    /// The user's `submodule.recurse` does not reach a restore: what was
    /// changed in a submodule since stays as it is.
    #[test]
    fn a_submodule_is_left_where_it_is_with_recurse_on() {
        let library = Repo::new("sub-library");
        let repo = Repo::new("sub");
        repo.git(&["config", "submodule.recurse", "true"]);
        let from = library.0.to_str().unwrap();
        let allow = "protocol.file.allow=always";
        repo.git(&["-c", allow, "submodule", "add", "-q", from, "sub"]);
        repo.git(&["commit", "-qm", "sub"]);
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        let sub = repo.0.join("sub");
        repo.write("sub/a.txt", "committed in it\n");
        let id = ["-c", "user.name=t", "-c", "user.email=t@t"];
        git(&sub, None, &[&id[..], &["commit", "-qam", "on"]].concat()).unwrap();
        let on = git(&sub, None, &["rev-parse", "HEAD"]).unwrap();
        repo.write("a.txt", "three\n");
        repo.restore("1").unwrap();
        assert_eq!(repo.read("a.txt").as_deref(), Some("two\n"));
        assert_eq!(repo.read("sub/a.txt").as_deref(), Some("committed in it\n"));
        assert_eq!(git(&sub, None, &["rev-parse", "HEAD"]).unwrap(), on);
    }

    /// A repository that came after the checkpoint stays, with what was
    /// never committed in it, through the restore and its undo.
    #[test]
    fn a_repository_made_since_stays() {
        let repo = Repo::new("made-since");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        repository_inside(&repo, "lib");
        repo.write("a.txt", "three\n");
        let before = repo.restore("1").unwrap();
        assert_eq!(repo.read("a.txt").as_deref(), Some("two\n"));
        repo.restore(&before).unwrap();
        assert_eq!(repo.read("a.txt").as_deref(), Some("three\n"));
        assert_eq!(
            repo.read("lib/notes.txt").as_deref(),
            Some("never committed\n")
        );
        assert!(repo.0.join("lib/.git").is_dir());
    }

    /// Names that look like an option or a pattern, or have several lines.
    #[test]
    fn odd_names_go_and_come_back() {
        let repo = Repo::new("odd-names");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        let odd = ["-rf", "--yes", "new\nline", "gr\u{fc}n", "[i]", "d/ -x"];
        for name in odd {
            repo.write(name, name);
        }
        let before = repo.restore("1").unwrap();
        assert!(odd.iter().all(|name| repo.read(name).is_none()));
        repo.restore(&before).unwrap();
        for name in odd {
            assert_eq!(repo.read(name).as_deref(), Some(name));
        }
    }

    /// Paths that lead out of the repository, also by a link in it.
    #[test]
    fn a_path_outside_the_repository_is_refused() {
        let repo = Repo::new("outside");
        repo.write("a.txt", "two\n");
        repo.turn("api-1");
        repo.write("a.txt", "three\n");
        let away = Repo::new("outside-away");
        std::os::unix::fs::symlink(&away.0, repo.0.join("link")).unwrap();
        let full = away.0.join("a.txt");
        for path in [
            "../checkpoint-outside-away/a.txt",
            full.to_str().unwrap(),
            "link/a.txt",
            ".git/config",
            "",
        ] {
            assert!(repo.plan("1", &[path]).is_err(), "{path}");
        }
        assert_eq!(away.read("a.txt").as_deref(), Some("one\n"));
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
