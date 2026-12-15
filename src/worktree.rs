//! Git worktrees for windows of their own: an agent works on its own
//! branch in its own directory, out of sight of the projects.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Whether `name` can be a branch and a directory: letters, digits, `-`,
/// `_`, `.` and `/`, not starting with `-` or `.`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.', '/'])
        && !name.ends_with('/')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

/// The folder worktrees of `<parent>/<repo>` go in without `dir`:
/// `<parent>/.worktrees`, hidden from the projects beside it. Not in
/// `~/.local/share`: Claude Code lets a worktree inherit trust from the
/// folders above *its own* path or from its main checkout, not from the
/// folders above that, so out there every bee of a repository trusted only
/// through `~/Development` would stop at the trust question.
pub const HIDDEN: &str = ".worktrees";

/// The folder the worktrees of the repository at `top` go in: `setup.dir`
/// (`~` for the home), else [`HIDDEN`] beside the repository.
pub fn base_for(top: &Path, setup: &Setup) -> Option<PathBuf> {
    match setup.dir.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(dir) => Some(crate::template::home_dir(Path::new(dir.trim()))),
        None => Some(top.parent()?.join(HIDDEN)),
    }
}

/// Where the worktree `name` of the repository at `top` goes:
/// `<base>/<repo>/<name>`, with `/` in the name as `-`.
pub fn dir_for(top: &Path, name: &str, base: &Path) -> Option<PathBuf> {
    let repo = top.file_name()?;
    Some(base.join(repo).join(name.replace('/', "-")))
}

/// Where worktrees used to go, next to the repository as
/// `<repo>--<name>`: still found by name, made there no more.
fn old_name<'a>(main: &Path, dir: &'a str) -> Option<&'a str> {
    let repo = main.file_name()?.to_str()?;
    dir.strip_prefix(repo)?.strip_prefix("--")
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("could not run git")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The main working tree of the repository `from` is in, also from inside
/// one of its worktrees: worktrees go next to it.
pub fn main_root(from: &Path) -> Result<PathBuf> {
    let top = git(from, &["rev-parse", "--show-toplevel"])
        .map(PathBuf::from)
        .with_context(|| format!("{} is in no git repository", from.display()))?;
    let common = git(
        &top,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Ok(Path::new(&common)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or(top))
}

/// Where the branch of a new worktree starts: `commit`, which `from`
/// names (`origin/main`, `HEAD`, or the base asked for), and what the user
/// should know about that choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub commit: String,
    pub from: String,
    pub warning: Option<String>,
}

/// The upstream of the branch the main checkout `main` is on, e.g.
/// `origin/main`, if it has one.
fn upstream(main: &Path) -> Option<String> {
    git(
        main,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .ok()
    .filter(|u| !u.is_empty())
}

fn is_ancestor(main: &Path, older: &str, newer: &str) -> bool {
    git(main, &["merge-base", "--is-ancestor", older, newer]).is_ok()
}

/// Where a new branch in the repository whose main checkout is `main`
/// starts, without asking the network: the main checkout's branch, as its
/// upstream last fetched has it. The main checkout is not pulled by anyone,
/// so its own `HEAD` lags; it is taken only when it holds all of the
/// upstream already (local commits not pushed yet are kept that way), or
/// when there is no upstream, with a warning then.
pub fn base(main: &Path) -> Result<Base> {
    let head = git(main, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let local = |warning: Option<String>| Base {
        commit: head.clone(),
        from: "HEAD".to_owned(),
        warning,
    };
    let Some(upstream) = upstream(main) else {
        return Ok(local(Some(format!(
            "{} has no upstream branch: the worktree starts from its local HEAD, which may be behind",
            main.display()
        ))));
    };
    let Ok(up) = git(
        main,
        &["rev-parse", "--verify", &format!("{upstream}^{{commit}}")],
    ) else {
        return Ok(local(Some(format!(
            "{upstream} is not there: the worktree starts from the local HEAD, which may be behind"
        ))));
    };
    if is_ancestor(main, &up, &head) {
        return Ok(local(None));
    }
    let warning = (!is_ancestor(main, &head, &up)).then(|| {
        let own = git(main, &["rev-list", "--count", &format!("{up}..{head}")])
            .unwrap_or_else(|_| "some".to_owned());
        format!(
            "the main checkout and {upstream} have gone apart: the worktree starts from {upstream}, without the {own} local commit(s)"
        )
    });
    Ok(Base {
        commit: up,
        from: upstream,
        warning,
    })
}

/// How long fetching the upstream may take before a worktree is made
/// from what was fetched before.
pub const FETCH_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

/// Fetches the upstream of the main checkout's branch of the repository
/// `from` is in, so that [`base`] finds it fresh; at most `within`, and
/// never asking for a password. `None` when fetched or when there is
/// nothing to fetch; else a warning to show loudly: the worktree then
/// starts from what was fetched before. Run by clients, not the server:
/// a slow network must not freeze a session.
pub fn fetch_upstream(from: &Path, within: std::time::Duration) -> Option<String> {
    let main = main_root(from).ok()?;
    let upstream = upstream(&main)?;
    let full = git(&main, &["rev-parse", "--symbolic-full-name", "@{upstream}"]).ok()?;
    let branch = git(&main, &["symbolic-ref", "--short", "HEAD"]).ok()?;
    let remote = git(&main, &["config", &format!("branch.{branch}.remote")]).ok()?;
    let merge = git(&main, &["config", &format!("branch.{branch}.merge")]).ok()?;
    if remote == "." {
        return None;
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&main)
        .args(["fetch", "--quiet", "--no-tags", &remote])
        .arg(format!("+{merge}:{full}"))
        .env("GIT_TERMINAL_PROMPT", "0");
    let failed = match crate::client::output_within(command, "", Some(within)) {
        Ok(Some(output)) if output.status.success() => return None,
        // Git's first line says why; the rest is advice.
        Ok(Some(output)) => String::from_utf8_lossy(&output.stderr)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("git failed")
            .to_owned(),
        Ok(None) => format!("no answer within {} s", within.as_secs()),
        Err(e) => e.to_string(),
    };
    Some(format!(
        "could not fetch {upstream} ({failed}): the worktree starts from {upstream} as last fetched, which may be behind"
    ))
}

/// [`fetch_upstream`] before a worktree `name` of the repository `from` is
/// in is made, warned of on stderr; not when it is there or its branch is,
/// as those start where they are.
pub fn fetch_for(from: &Path, name: &str) {
    let Ok(main) = main_root(from) else {
        return;
    };
    let branch = format!("refs/heads/{name}");
    if find(&main, name).is_ok()
        || git(&main, &["rev-parse", "--verify", "--quiet", &branch]).is_ok()
    {
        return;
    }
    if let Some(warning) = fetch_upstream(&main, FETCH_WITHIN) {
        warn(&warning);
    }
}

/// A warning about where a worktree starts, on stderr: stdout is what
/// scripts read.
pub fn warn(warning: &str) {
    eprintln!("imkr: WARNING: {warning}");
}

/// The warning in a reply to `Request::Worktree`, shown.
pub fn warn_of(reply: &serde_json::Value) {
    if let Some(warning) = reply["warning"].as_str() {
        warn(warning);
    }
}

/// A worktree [`create`] found or made.
#[derive(Debug, PartialEq, Eq)]
pub struct Made {
    pub dir: PathBuf,
    /// Made now, not found.
    pub fresh: bool,
    /// Where its branch starts, when the branch is new.
    pub base: Option<Base>,
}

/// The worktree `name` of the repository `from` is in: made on branch
/// `name` where `setup` says, or the one made before, wherever it is. A
/// branch `name` there is checked out as it is; a new one starts at
/// `base` if given, else where [`base`] says.
pub fn create(from: &Path, name: &str, setup: &Setup, base: Option<&str>) -> Result<Made> {
    if !valid_name(name) {
        bail!("{name:?} is no branch name: letters, digits, - _ . and /");
    }
    let main = main_root(from)?;
    if let Ok(made) = find(&main, name) {
        return Ok(Made {
            dir: made.dir,
            fresh: false,
            base: None,
        });
    }
    let folder = base_for(&main, setup).context("the repository has no folder above it")?;
    let dir = dir_for(&main, name, &folder).context("the repository has no name")?;
    if dir.symlink_metadata().is_ok() {
        // Two repositories of one name share a `dir` of their own.
        bail!(
            "{} is there already and no worktree of {}: remove it, or set [worktree] dir",
            dir.display(),
            main.display()
        );
    }
    let path = dir.to_string_lossy().into_owned();
    let branch_exists = git(
        &main,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ],
    )
    .is_ok();
    let start = if branch_exists {
        None
    } else if let Some(asked) = base {
        let commit = git(
            &main,
            &["rev-parse", "--verify", &format!("{asked}^{{commit}}")],
        )
        .with_context(|| format!("{asked} is no commit"))?;
        Some(Base {
            commit,
            from: asked.to_owned(),
            warning: None,
        })
    } else {
        Some(self::base(&main)?)
    };
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot make {}", parent.display()))?;
    }
    match &start {
        None => git(&main, &["worktree", "add", &path, name])?,
        Some(start) => git(
            &main,
            &[
                "worktree",
                "add",
                "--no-track",
                "-b",
                name,
                &path,
                &start.commit,
            ],
        )?,
    };
    Ok(Made {
        dir,
        fresh: true,
        base: start,
    })
}

/// What a new worktree gets besides its checkout, from `[worktree]`
/// in the config and in `.imkr.toml` at the repository's root.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Setup {
    /// The folder new worktrees go in, as `<dir>/<repo>/<name>`; without
    /// it [`HIDDEN`] beside the repository. Only in imkr's config: where
    /// things go on this disk is not the project's to say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Paths (globs with `*`, `?`) copied over from the main checkout, e.g.
    /// `.env`: what git does not carry.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copy: Vec<String>,
    /// Paths linked to the main checkout's instead, e.g. a build cache.
    /// Whatever writes there writes into the main checkout.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub symlink: Vec<String>,
    /// Shell commands run in the new window before its program.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub post_create: Vec<String>,
    /// Shell commands run in the worktree before `imkr worktree rm`/`merge`
    /// removes it; one failing stops the removal.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pre_remove: Vec<String>,
}

impl Setup {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// `[worktree]` of a project's `.imkr.toml`: a list given replaces the
/// global one, unless it has `"<global>"` in it, which stands for that.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ProjectSetup {
    copy: Option<Vec<String>>,
    symlink: Option<Vec<String>>,
    post_create: Option<Vec<String>>,
    pre_remove: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ProjectFile {
    worktree: ProjectSetup,
}

/// The project file's name, at the root of the main checkout.
pub const PROJECT_FILE: &str = ".imkr.toml";

/// `project` with `"<global>"` replaced by `global`; `global` without one.
fn merged(project: Option<Vec<String>>, global: &[String]) -> Vec<String> {
    match project {
        None => global.to_vec(),
        Some(list) => list
            .into_iter()
            .flat_map(|item| {
                if item == "<global>" {
                    global.to_vec()
                } else {
                    vec![item]
                }
            })
            .collect(),
    }
}

/// The setup for worktrees of the repository whose main checkout is
/// `main`: `global` with what its `.imkr.toml` says.
pub fn setup_for(main: &Path, global: &Setup) -> Result<Setup> {
    let path = main.join(PROJECT_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    setup_from(text.as_deref(), global)
}

/// [`setup_for`] with the project file's text given (`None`: no file), as
/// a commit has it.
pub fn setup_from(text: Option<&str>, global: &Setup) -> Result<Setup> {
    let project = match text {
        Some(text) => {
            toml::from_str::<ProjectFile>(text)
                .with_context(|| format!("cannot read {PROJECT_FILE}"))?
                .worktree
        }
        None => ProjectSetup::default(),
    };
    Ok(Setup {
        dir: global.dir.clone(),
        copy: merged(project.copy, &global.copy),
        symlink: merged(project.symlink, &global.symlink),
        post_create: merged(project.post_create, &global.post_create),
        pre_remove: merged(project.pre_remove, &global.pre_remove),
    })
}

/// Whether `name` fits `pattern`, with `*` for any run and `?` for one
/// character.
fn fits(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| fits(rest, &name[i..])),
        Some(('?', rest)) => !name.is_empty() && fits(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && fits(rest, &name[1..]),
    }
}

/// The paths below `base` that `pattern` (relative, `/`-separated, globs
/// per part) names, relative to `base`.
pub fn expand(base: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            return Vec::new();
        }
        let wanted: Vec<char> = part.chars().collect();
        let glob = part.contains(['*', '?']);
        let mut next = Vec::new();
        for dir in found {
            if !glob {
                let path = dir.join(part);
                if base.join(&path).symlink_metadata().is_ok() {
                    next.push(path);
                }
                continue;
            }
            let Ok(entries) = std::fs::read_dir(base.join(&dir)) else {
                continue;
            };
            let mut names: Vec<String> = entries
                .filter_map(std::result::Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            for name in names {
                let chars: Vec<char> = name.chars().collect();
                // `*` does not take hidden files unless the pattern starts with a dot.
                if name.starts_with('.') && !part.starts_with('.') {
                    continue;
                }
                if fits(&wanted, &chars) {
                    next.push(dir.join(&name));
                }
            }
        }
        found = next;
    }
    found.retain(|p| !p.as_os_str().is_empty());
    found
}

/// Copies and links into the new worktree `dir` what `setup` names from the
/// main checkout `main`; what is there already stays. Says what it did.
pub fn prepare(main: &Path, dir: &Path, setup: &Setup) -> Result<Vec<String>> {
    let mut done = Vec::new();
    for pattern in &setup.copy {
        for rel in expand(main, pattern) {
            let target = dir.join(&rel);
            if target.symlink_metadata().is_ok() {
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let status = Command::new("cp")
                .arg("-a")
                .arg(main.join(&rel))
                .arg(&target)
                .status()
                .context("could not run cp")?;
            if !status.success() {
                bail!("could not copy {}", rel.display());
            }
            done.push(format!("copied {}", rel.display()));
        }
    }
    for pattern in &setup.symlink {
        for rel in expand(main, pattern) {
            let target = dir.join(&rel);
            if target.symlink_metadata().is_ok() {
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::os::unix::fs::symlink(main.join(&rel), &target)
                .with_context(|| format!("could not link {}", rel.display()))?;
            done.push(format!("linked {}", rel.display()));
        }
    }
    Ok(done)
}

/// A worktree of a repository, as `imkr worktree ls` shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Info {
    pub name: String,
    pub dir: PathBuf,
    /// Its branch, empty when detached.
    pub branch: String,
    /// Files changed and not committed.
    pub changed: usize,
    /// Commits on it that the main checkout's branch does not have.
    pub ahead: usize,
    /// Its branch is in the main checkout's branch.
    pub merged: bool,
}

/// The worktrees of the repository `from` is in, besides the main one.
pub fn list(from: &Path) -> Result<Vec<Info>> {
    let main = main_root(from)?;
    let text = git(&main, &["worktree", "list", "--porcelain"])?;
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut dir = None;
        let mut branch = String::new();
        for line in block.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                dir = Some(PathBuf::from(path));
            } else if let Some(name) = line.strip_prefix("branch refs/heads/") {
                name.clone_into(&mut branch);
            }
        }
        let Some(dir) = dir else { continue };
        if same_dir(&dir, &main) {
            continue;
        }
        let changed = git(&dir, &["status", "--porcelain"]).map_or(0, |s| s.lines().count());
        let (ahead, merged) = if branch.is_empty() {
            (0, false)
        } else {
            let ahead = git(&main, &["rev-list", "--count", &format!("HEAD..{branch}")])
                .ok()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            (ahead, ahead == 0)
        };
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .map_or_default(|n| old_name(&main, &n).map(str::to_owned).unwrap_or(n));
        out.push(Info {
            name: if branch.is_empty() {
                name
            } else {
                branch.clone()
            },
            dir,
            branch,
            changed,
            ahead,
            merged,
        });
    }
    Ok(out)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a.canonicalize().ok() == b.canonicalize().ok()
}

/// The worktree `name` of the repository `from` is in: by name, branch or
/// folder (a review tree `review-NAME` keeps its folder's name once its
/// bee is on a branch of its own).
pub fn find(from: &Path, name: &str) -> Result<Info> {
    let main = main_root(from)?;
    let list = list(from)?;
    // The folder's name, and for an old `<repo>--<name>` the name in it:
    // `imkr worktree rm login` for `api--login` on branch `arbeit/login`.
    let by_folder = |w: &Info| {
        w.dir
            .file_name()
            .and_then(|f| f.to_str())
            .is_some_and(|f| f == name || old_name(&main, f) == Some(name))
    };
    let found = list.iter().position(|w| w.name == name || w.branch == name);
    found
        .or_else(|| list.iter().position(by_folder))
        .map(|i| list[i].clone())
        .with_context(|| format!("no worktree {name}"))
}

/// Removes the worktree `name` and its branch, after `pre_remove`. Without
/// `force` only one with nothing uncommitted and its branch merged.
pub fn remove(from: &Path, name: &str, setup: &Setup, force: bool) -> Result<Info> {
    let main = main_root(from)?;
    let info = find(from, name)?;
    if !force {
        if info.changed > 0 {
            bail!(
                "{name} has {} uncommitted change(s): commit them, or --force drops them",
                info.changed
            );
        }
        if !info.branch.is_empty() && !info.merged {
            bail!(
                "{name} has {} commit(s) not merged: imkr worktree merge {name}, or --force drops them",
                info.ahead
            );
        }
    }
    for command in &setup.pre_remove {
        let status = Command::new("sh")
            .args(["-c", command])
            .current_dir(&info.dir)
            .status()
            .context("could not run sh")?;
        if !status.success() {
            bail!("pre_remove {command:?} failed, {name} stays");
        }
    }
    let path = info.dir.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&path);
    git(&main, &args)?;
    if !info.branch.is_empty() {
        git(
            &main,
            &["branch", if force { "-D" } else { "-d" }, &info.branch],
        )?;
    }
    // The repository's folder of them, and `.worktrees`, once empty; the
    // folder above an old `<repo>--<name>` is the projects' own.
    if let Some(base) = base_for(&main, setup)
        && let Some(repo) = main.file_name()
        && info.dir.parent() == Some(&base.join(repo))
    {
        let _ = std::fs::remove_dir(base.join(repo));
        if setup.dir.is_none() {
            let _ = std::fs::remove_dir(&base);
        }
    }
    Ok(info)
}

/// Merges the worktree `name`'s branch into the branch checked out in the
/// main checkout, which must be clean; a conflict is undone. The
/// worktree's own changes must be committed first.
pub fn merge(from: &Path, name: &str) -> Result<Info> {
    let main = main_root(from)?;
    let info = find(from, name)?;
    if info.branch.is_empty() {
        bail!("{name} is on no branch");
    }
    if info.changed > 0 {
        bail!(
            "{name} has {} uncommitted change(s): commit them first",
            info.changed
        );
    }
    let dirty = git(&main, &["status", "--porcelain", "--untracked-files=no"])?;
    if !dirty.is_empty() {
        bail!(
            "{} has uncommitted changes: commit or put them aside first",
            main.display()
        );
    }
    if let Err(e) = git(&main, &["merge", "--no-edit", &info.branch]) {
        let _ = git(&main, &["merge", "--abort"]);
        bail!("{name} does not merge cleanly, nothing changed: {e:#}");
    }
    find(from, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_places() {
        assert!(valid_name("fix/login"));
        assert!(!valid_name("-rf"));
        assert!(!valid_name("a b"));
        assert!(!valid_name("../x"));
        let base = base_for(Path::new("/src/api"), &Setup::default()).unwrap();
        assert_eq!(base, PathBuf::from("/src/.worktrees"));
        assert_eq!(
            dir_for(Path::new("/src/api"), "fix/login", &base),
            Some(PathBuf::from("/src/.worktrees/api/fix-login"))
        );
        let own = Setup {
            dir: Some("/var/wt".into()),
            ..Setup::default()
        };
        assert_eq!(
            base_for(Path::new("/src/api"), &own),
            Some(PathBuf::from("/var/wt"))
        );
        assert_eq!(
            old_name(Path::new("/src/api"), "api--fix-login"),
            Some("fix-login")
        );
        assert_eq!(old_name(Path::new("/src/api"), "api-fix"), None);
    }

    #[test]
    fn makes_a_worktree_out_of_the_projects_once() {
        let base = crate::testdir::root().join(format!("imkr-wt-{}", std::process::id()));
        let repo = base.join("api");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        };
        run(&["init", "-q"]);
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ]);
        let setup = Setup::default();
        let Made { dir, fresh, .. } = create(&repo.join("."), "feature", &setup, None).unwrap();
        assert!(fresh);
        let base = base.canonicalize().unwrap();
        assert_eq!(dir, base.join(".worktrees/api/feature"));
        assert!(dir.join(".git").exists());
        // Again, also from inside the worktree: the same one.
        assert_eq!(
            create(&dir, "feature", &setup, None).unwrap(),
            Made {
                dir: dir.clone(),
                fresh: false,
                base: None
            }
        );
        assert!(create(&repo, "a b", &setup, None).is_err());

        // One made next to the repository the old way is still the one.
        run(&["worktree", "add", "-q", "-b", "old", "../api--old"]);
        let Made {
            dir: old, fresh, ..
        } = create(&repo, "old", &setup, None).unwrap();
        assert_eq!((old.clone(), fresh), (base.join("api--old"), false));
        let names: Vec<_> = list(&repo).unwrap().into_iter().map(|w| w.name).collect();
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"old".to_owned()));

        // An own folder: there, and a second repository of the same name
        // is not handed the first one's worktree.
        let own = Setup {
            dir: Some(base.join("own").to_string_lossy().into_owned()),
            ..Setup::default()
        };
        let mine = create(&repo, "mine", &own, None).unwrap().dir;
        assert_eq!(mine, base.join("own/api/mine"));
        let other = base.join("elsewhere/api");
        std::fs::create_dir_all(&other).unwrap();
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "s",
            ],
        ] {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&other)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let clash = create(&other, "mine", &own, None).unwrap_err();
        assert!(
            format!("{clash:#}").contains("is there already"),
            "{clash:#}"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    /// `git -C dir args…` as user t, its output; panics when it fails.
    fn git_ok(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[test]
    fn a_new_worktree_starts_from_the_upstream_fetched_not_the_stale_main() {
        let base = crate::testdir::root().join(format!("imkr-wt-base-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let (origin, seed, repo) = (base.join("origin.git"), base.join("seed"), base.join("api"));
        git_ok(&base, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git_ok(&base, &["clone", "-q", &origin.to_string_lossy(), "seed"]);
        git_ok(&seed, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git_ok(&seed, &["push", "-q", "origin", "HEAD:main"]);
        git_ok(&base, &["clone", "-q", &origin.to_string_lossy(), "api"]);
        let one = git_ok(&repo, &["rev-parse", "HEAD"]);
        // Upstream moves on; the main checkout is neither pulled nor fetched.
        git_ok(&seed, &["commit", "-q", "--allow-empty", "-m", "two"]);
        git_ok(&seed, &["push", "-q", "origin", "HEAD:main"]);
        let two = git_ok(&seed, &["rev-parse", "HEAD"]);
        assert_eq!(base_of(&repo).commit, one, "nothing fetched yet");

        assert_eq!(fetch_upstream(&repo, FETCH_WITHIN), None);
        let setup = Setup::default();
        let made = create(&repo, "bee", &setup, None).unwrap();
        let start = made.base.unwrap();
        assert_eq!(
            (start.commit.as_str(), start.from.as_str(), start.warning),
            (two.as_str(), "origin/main", None)
        );
        assert_eq!(git_ok(&made.dir, &["rev-parse", "HEAD"]), two);
        // The main checkout is not touched: its main stays where it was,
        // and the bee's branch does not push to main.
        assert_eq!(git_ok(&repo, &["rev-parse", "main"]), one);
        assert!(git(&repo, &["config", "--get", "branch.bee.merge"]).is_err());

        // Asked for a base: that one, without a word.
        let asked = create(&repo, "asked", &setup, Some(one.as_str()))
            .unwrap()
            .base
            .unwrap();
        assert_eq!((asked.commit, asked.warning), (one.clone(), None));

        // Local commits not pushed yet: the main checkout holds all of
        // upstream and more, so it is the start.
        git_ok(&repo, &["merge", "-q", "--ff-only", "origin/main"]);
        git_ok(&repo, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        let mine = git_ok(&repo, &["rev-parse", "HEAD"]);
        let ahead = base_of(&repo);
        assert_eq!(
            (ahead.commit, ahead.from, ahead.warning),
            (mine, "HEAD".into(), None)
        );

        // Gone apart: upstream, said loudly.
        git_ok(&seed, &["commit", "-q", "--allow-empty", "-m", "three"]);
        git_ok(&seed, &["push", "-q", "origin", "HEAD:main"]);
        assert_eq!(fetch_upstream(&repo, FETCH_WITHIN), None);
        let apart = base_of(&repo);
        assert_eq!(apart.commit, git_ok(&seed, &["rev-parse", "HEAD"]));
        let said = apart.warning.unwrap();
        assert!(said.contains("without the 1 local commit"), "{said}");

        // The remote gone: a loud warning, the worktree from what was
        // fetched before.
        git_ok(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                &base.join("gone.git").to_string_lossy(),
            ],
        );
        let failed = fetch_upstream(&repo, FETCH_WITHIN).unwrap();
        assert!(failed.contains("could not fetch origin/main"), "{failed}");

        // A remote that never answers: given up at the deadline.
        git_ok(
            &repo,
            &["remote", "set-url", "origin", "ssh://nowhere.invalid/x.git"],
        );
        git_ok(&repo, &["config", "core.sshCommand", "sleep 5 #"]);
        let asked_at = std::time::Instant::now();
        let slow = fetch_upstream(&repo, std::time::Duration::from_millis(500)).unwrap();
        assert!(slow.contains("no answer within"), "{slow}");
        assert!(asked_at.elapsed() < std::time::Duration::from_secs(4));

        // No remote at all: the local HEAD, with a warning.
        let alone = base.join("alone");
        git_ok(&base, &["init", "-q", "alone"]);
        git_ok(&alone, &["commit", "-q", "--allow-empty", "-m", "s"]);
        assert_eq!(fetch_upstream(&alone, FETCH_WITHIN), None);
        let made = create(&alone, "bee", &setup, None).unwrap();
        let local = made.base.unwrap();
        assert_eq!(local.commit, git_ok(&alone, &["rev-parse", "HEAD"]));
        assert_eq!(local.from, "HEAD");
        assert!(local.warning.unwrap().contains("has no upstream"));
        let _ = std::fs::remove_dir_all(base);
    }

    fn base_of(repo: &Path) -> Base {
        base(&main_root(repo).unwrap()).unwrap()
    }

    #[test]
    fn globs_fit() {
        let f = |p: &str, n: &str| {
            fits(
                &p.chars().collect::<Vec<_>>(),
                &n.chars().collect::<Vec<_>>(),
            )
        };
        assert!(f(".env*", ".env.local"));
        assert!(f("*.json", "a.json"));
        assert!(!f("*.json", "a.jsonl"));
        assert!(f("?", "a"));
    }

    #[test]
    fn project_lists_take_the_global_ones_in() {
        let global = vec!["a".to_owned()];
        assert_eq!(merged(None, &global), ["a"]);
        assert_eq!(merged(Some(vec!["b".into()]), &global), ["b"]);
        assert_eq!(
            merged(Some(vec!["<global>".into(), "b".into()]), &global),
            ["a", "b"]
        );
    }

    #[test]
    fn worktrees_are_set_up_listed_merged_and_removed() {
        let base = crate::testdir::root().join(format!("imkr-wt2-{}", std::process::id()));
        let repo = base.join("web");
        std::fs::create_dir_all(repo.join("config")).unwrap();
        let git_in = |dir: &Path, args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git_in(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), ".env*\ncache\n").unwrap();
        git_in(&repo, &["add", "."]);
        git_in(&repo, &["commit", "-q", "-m", "start"]);
        std::fs::write(repo.join(".env"), "SECRET=1").unwrap();
        std::fs::write(repo.join(".env.local"), "X=1").unwrap();
        std::fs::create_dir_all(repo.join("cache")).unwrap();
        std::fs::write(
            repo.join(PROJECT_FILE),
            "[worktree]\ncopy = [\"<global>\", \".env*\"]\nsymlink = [\"cache\"]\n",
        )
        .unwrap();
        let global = Setup {
            copy: vec!["config/none".into()],
            ..Setup::default()
        };
        let setup = setup_for(&repo, &global).unwrap();
        assert_eq!(setup.copy, ["config/none", ".env*"]);
        assert_eq!(setup.dir, None);
        let dir = create(&repo, "feature", &setup, None).unwrap().dir;
        let done = prepare(&repo, &dir, &setup).unwrap();
        assert_eq!(done, ["copied .env", "copied .env.local", "linked cache"]);
        assert_eq!(
            std::fs::read_to_string(dir.join(".env")).unwrap(),
            "SECRET=1"
        );
        assert!(dir.join("cache").symlink_metadata().unwrap().is_symlink());

        // A commit there: not merged, so rm refuses.
        std::fs::write(dir.join("new.txt"), "x").unwrap();
        git_in(&dir, &["add", "new.txt"]);
        git_in(&dir, &["commit", "-q", "-m", "work"]);
        let info = find(&repo, "feature").unwrap();
        assert_eq!((info.ahead, info.merged, info.changed), (1, false, 0));
        assert!(remove(&repo, "feature", &Setup::default(), false).is_err());

        // Merged, then removed with its branch.
        let info = merge(&repo, "feature").unwrap();
        assert!(info.merged);
        assert!(repo.join("new.txt").exists());
        remove(&repo, "feature", &Setup::default(), false).unwrap();
        assert!(!dir.exists());
        assert!(!base.join(HIDDEN).exists(), "empty folders are left");
        let got = list(&repo).unwrap();
        assert!(got.is_empty(), "{got:?}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn an_old_worktree_is_found_by_the_name_in_its_folder() {
        let base = crate::testdir::root().join(format!("imkr-wt3-{}", std::process::id()));
        let repo = base.join("web");
        std::fs::create_dir_all(&repo).unwrap();
        let git_in = |dir: &Path, args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git_in(&repo, &["init", "-q", "-b", "main"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);
        // The old place: beside the repository, the branch named otherwise.
        let old = base.join("web--login");
        let old_path = old.to_string_lossy().into_owned();
        git_in(
            &repo,
            &["worktree", "add", "-q", "-b", "arbeit/login", &old_path],
        );

        let info = find(&repo, "login").unwrap();
        assert_eq!(info.branch, "arbeit/login");
        assert!(find(&repo, "web--login").is_ok());
        assert!(find(&repo, "arbeit/login").is_ok());
        assert!(find(&repo, "logi").is_err());
        remove(&repo, "login", &Setup::default(), false).unwrap();
        assert!(!old.exists());
        let got = list(&repo).unwrap();
        assert!(got.is_empty(), "{got:?}");
        let _ = std::fs::remove_dir_all(base);
    }
}
