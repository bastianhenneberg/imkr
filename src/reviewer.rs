//! Review bees (#10628): `imkr spawn NAME --role reviewer --commits A..B`
//! starts a bee that checks a fixed range of commits, with a briefing imkr
//! writes itself from what the repository says about itself: its rules
//! (AGENTS.md, CLAUDE.md, named by section, not copied), the skills they
//! name and where those are, and the commands that check it — from
//! `[review]` in `.imkr.toml`, else the docs, else the manifests.
//!
//! Everything here reads; only [`make_tree`] and [`build_dir`] write, and
//! only into the review tree and the shared review build folder.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// The built-in briefing; `roles/reviewer.md` next to the config replaces it.
const TEMPLATE: &str = include_str!("roles/reviewer.md");

/// Placeholders a briefing cannot do without: a template of one's own that
/// lacks one gets that part added at its end.
const NEEDED: [(&str, &str); 4] = [
    ("range", "Bereich"),
    ("rules", "Regeln des Projekts"),
    ("skills", "Skills"),
    ("commands", "Prüfbefehle"),
];

/// Lines of `git log` and `git diff --stat` the briefing shows at most; the
/// bee reads the whole diff itself.
const LOG_LINES: usize = 40;
const STAT_LINES: usize = 60;

/// The roles a bee can be given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Reviewer,
}

impl Role {
    pub fn parse(word: &str) -> Result<Self> {
        match word {
            "reviewer" | "pruefer" | "prüfer" => Ok(Self::Reviewer),
            _ => bail!("no role {word:?}: there is reviewer (pruefer)"),
        }
    }
}

/// How much a review covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Suite, gates and a look at one fix.
    Short,
    /// Everything: coverage, code review, browser.
    Full,
}

impl Level {
    pub fn parse(word: &str) -> Result<Self> {
        match word {
            "kurz" | "short" => Ok(Self::Short),
            "voll" | "full" => Ok(Self::Full),
            _ => bail!("no level {word:?}: kurz (short) or voll (full)"),
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Short => "kurz",
            Self::Full => "voll",
        }
    }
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
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}

/// A range of commits, fixed to their ids when the review starts: other
/// bees commit on, the range must not move with them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range {
    /// As the keeper wrote it.
    pub spec: String,
    /// The commit before the first one checked; `None` from the root.
    pub from: Option<String>,
    /// The last commit checked: the review tree stands on it.
    pub to: String,
}

impl Range {
    /// For git and the briefing: `FROM..TO`, or `TO` from the root.
    pub fn shown(&self) -> String {
        match &self.from {
            Some(from) => format!("{from}..{}", self.to),
            None => self.to.clone(),
        }
    }
}

fn commit(repo: &Path, rev: &str) -> Result<String> {
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .ok()
    .filter(|s| !s.is_empty())
    .with_context(|| format!("{rev:?} is no commit in {}", repo.display()))
}

/// `A..B`, `A..` (to HEAD) or a single commit `C` (just that one).
pub fn resolve(repo: &Path, spec: &str) -> Result<Range> {
    let spec = spec.trim();
    if spec.contains("...") {
        bail!("{spec:?}: give A..B, not A...B");
    }
    let (from, to) = match spec.split_once("..") {
        Some((a, b)) => {
            let to = commit(repo, if b.is_empty() { "HEAD" } else { b })?;
            (Some(commit(repo, a)?), to)
        }
        None => {
            let to = commit(repo, spec)?;
            // The root commit has nothing before it.
            (commit(repo, &format!("{to}^")).ok(), to)
        }
    };
    if let Some(from) = &from {
        let count = git(repo, &["rev-list", "--count", &format!("{from}..{to}")])?;
        if count.trim() == "0" {
            bail!("{spec:?} holds no commits: the first one is already in the second");
        }
    }
    Ok(Range {
        spec: spec.to_owned(),
        from,
        to,
    })
}

fn capped(text: &str, max: usize, keep_last: bool) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max {
        return text.to_owned();
    }
    let mut out: Vec<String> = lines[..max].iter().map(|l| (*l).to_owned()).collect();
    out.push(format!("… {} more lines", lines.len() - max));
    if keep_last && let Some(last) = lines.last() {
        out.push((*last).to_owned());
    }
    out.join("\n")
}

/// `git log --oneline` and `git diff --stat` of the range, shortened.
fn log_and_stat(repo: &Path, range: &Range) -> (String, String) {
    let shown = range.shown();
    let (log, stat) = match &range.from {
        Some(_) => (
            git(repo, &["log", "--oneline", "--no-decorate", &shown]),
            git(repo, &["diff", "--stat=100", &shown]),
        ),
        None => (
            git(
                repo,
                &["log", "--oneline", "--no-decorate", "-1", &range.to],
            ),
            git(repo, &["show", "--stat=100", "--format=", &range.to]),
        ),
    };
    let or_say = |r: Result<String>| r.unwrap_or_else(|e| format!("(git: {e})"));
    (
        capped(&or_say(log), LOG_LINES, false),
        capped(&or_say(stat), STAT_LINES, true),
    )
}

/// `[review]` in a project's `.imkr.toml`: says outright what imkr would
/// otherwise guess.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Project {
    /// The commands that check the project, run as given.
    pub commands: Vec<String>,
    /// Whether it is a web app (the browser part of the briefing).
    pub web: Option<bool>,
    /// Added to every review briefing of the project.
    pub notes: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ProjectFile {
    review: Project,
}

/// The files a review reads its project from: the review tree, or before
/// there is one (`--print`) the last commit itself — never the shared main
/// checkout, which may stand elsewhere or carry other bees' open work.
#[derive(Clone, Debug)]
pub enum Files {
    Tree(PathBuf),
    Commit {
        repo: PathBuf,
        rev: String,
        /// Where the tree will be, for the paths the briefing names.
        shown: PathBuf,
    },
}

impl Files {
    /// The file `rel`, if there is one.
    pub fn read(&self, rel: &str) -> Option<String> {
        match self {
            Self::Tree(dir) => std::fs::read_to_string(dir.join(rel)).ok(),
            Self::Commit { repo, rev, .. } => git(repo, &["show", &format!("{rev}:{rel}")]).ok(),
        }
    }

    /// Whether `rel` is there, file or folder.
    pub fn exists(&self, rel: &str) -> bool {
        match self {
            Self::Tree(dir) => dir.join(rel).exists(),
            Self::Commit { repo, rev, .. } => {
                git(repo, &["cat-file", "-e", &format!("{rev}:{rel}")]).is_ok()
            }
        }
    }

    /// The names in the folder `rel`.
    pub fn list(&self, rel: &str) -> Vec<String> {
        let mut out: Vec<String> = match self {
            Self::Tree(dir) => std::fs::read_dir(dir.join(rel))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
            Self::Commit { repo, rev, .. } => {
                git(repo, &["ls-tree", "--name-only", &format!("{rev}:{rel}")])
                    .map(|t| t.lines().map(str::to_owned).collect())
                    .unwrap_or_default()
            }
        };
        out.sort();
        out
    }

    fn json(&self, rel: &str) -> Option<serde_json::Value> {
        serde_json::from_str(&self.read(rel)?).ok()
    }

    /// Where `rel` is (or will be) in the review tree.
    pub fn shown(&self, rel: &str) -> PathBuf {
        match self {
            Self::Tree(dir) => dir.join(rel),
            Self::Commit { shown, .. } => shown.join(rel),
        }
    }
}

/// `[review]` of `repo`'s `.imkr.toml`; nothing without the file.
pub fn project(files: &Files) -> Result<Project> {
    let name = crate::worktree::PROJECT_FILE;
    match files.read(name) {
        Some(text) => Ok(toml::from_str::<ProjectFile>(&text)
            .with_context(|| format!("cannot read {name}"))?
            .review),
        None => Ok(Project::default()),
    }
}

/// What a command checks; one of a kind per tool family is enough.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Test,
    Types,
    Format,
    Deps,
    Lint,
    Build,
    Other,
}

pub fn kind_of(line: &str) -> Kind {
    let has = |words: &[&str]| words.iter().any(|w| line.contains(w));
    if has(&["types", "typecheck", "type-check", "tsc"]) {
        Kind::Types
    } else if has(&[" test", "pest", "phpunit", "pytest", "nextest"]) {
        Kind::Test
    } else if has(&["fmt", "pint", "prettier", "format"]) {
        Kind::Format
    } else if has(&["deny", "audit"]) {
        Kind::Deps
    } else if has(&[
        "clippy", "lint", "phpstan", "larastan", "analyse", " vet", "ruff", "mypy",
    ]) {
        Kind::Lint
    } else if has(&["build", "cargo check"]) {
        Kind::Build
    } else if line.contains("check") {
        Kind::Lint
    } else {
        Kind::Other
    }
}

/// The tool family of a command: `npm test` and `pnpm test` are the same
/// check, `cargo test` another.
fn family(line: &str) -> &'static str {
    let first = line.split_whitespace().next().unwrap_or_default();
    match first {
        "cargo" => "cargo",
        "npm" | "pnpm" | "yarn" | "bun" | "npx" | "vp" | "tsc" | "deno" => "js",
        "php" | "composer" | "pest" | "phpunit" => "php",
        "make" | "just" => "make",
        "pytest" | "ruff" | "mypy" => "python",
        "go" => "go",
        _ if first.contains("vendor/bin/") => "php",
        _ => "other",
    }
}

/// One command cut into its words, quotes taken off; `None` when it holds
/// shell syntax a check does not need: a group (`( )`, `{ }`), `!`, an
/// expansion (`$`, backticks), input from a file, output into one, a line
/// continuation. Output into `/dev/null` and between the standard streams
/// (`2>&1`) is left out of the words. A `#` starts a comment.
fn words_of(command: &str) -> Option<Vec<String>> {
    // Each word, with whether it holds `>` or `&` outside quotes.
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut word = String::new();
    let (mut started, mut special) = (false, false);
    let mut quote: Option<char> = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            match c {
                _ if c == q => quote = None,
                '$' | '`' if q == '"' => return None,
                '\\' if q == '"' => word.push(chars.next()?),
                _ => word.push(c),
            }
            continue;
        }
        match c {
            _ if c.is_whitespace() => {
                if started {
                    words.push((std::mem::take(&mut word), special));
                }
                (started, special) = (false, false);
                continue;
            }
            '#' if !started => break,
            '\'' | '"' => quote = Some(c),
            '\\' => word.push(chars.next()?),
            '>' | '&' => {
                special = true;
                word.push(c);
            }
            '(' | ')' | '{' | '}' | '<' | '!' | '$' | '`' | ';' | '|' => return None,
            _ => word.push(c),
        }
        started = true;
    }
    if quote.is_some() {
        return None;
    }
    if started {
        words.push((word, special));
    }
    let mut out = Vec::new();
    let mut words = words.into_iter();
    while let Some((word, special)) = words.next() {
        if !special {
            out.push(word);
            continue;
        }
        match word.as_str() {
            "2>&1" | ">&2" | "1>&2" | ">/dev/null" | "1>/dev/null" | "2>/dev/null"
            | "&>/dev/null" => {}
            ">" | "1>" | "2>" | "&>" => match words.next() {
                Some((target, false)) if target == "/dev/null" => {}
                _ => return None,
            },
            _ => return None,
        }
    }
    Some(out)
}

/// `NAME=value` before a program, from a list: each of these only changes
/// how a check reports or which of its modes runs, never what program runs,
/// where it writes or which project it reads. Values are fixed where a
/// wrong one would point the run elsewhere.
fn sets_variable(word: &str) -> bool {
    let Some((name, value)) = word.split_once('=') else {
        return false;
    };
    let digits = || !value.is_empty() && value.chars().all(|c| c.is_ascii_digit());
    match name {
        // Tools leave watch mode and prompts when they see CI.
        "CI" => matches!(value, "1" | "true"),
        // Laravel reads `.env.<APP_ENV>`; another than `testing` could point
        // the tests (and RefreshDatabase) at a real database.
        "APP_ENV" => value == "testing",
        // Which build a frontend makes; it writes only its own output.
        "NODE_ENV" => matches!(value, "test" | "development" | "production"),
        // How much a failing test says.
        "RUST_BACKTRACE" => matches!(value, "0" | "1" | "full"),
        "RUST_TEST_THREADS" => digits(),
        // Coverage or no debugger for PHP; `debug` would wait for one.
        "XDEBUG_MODE" => matches!(value, "off" | "coverage"),
        // Colours and terminal width of the output.
        "NO_COLOR" | "FORCE_COLOR" => digits() || value.is_empty(),
        "CARGO_TERM_COLOR" => matches!(value, "always" | "never" | "auto"),
        "COLUMNS" => digits(),
        _ => false,
    }
}

/// The program a command runs and its arguments, past what only starts it
/// (`NAME=value` from [`sets_variable`], `npx --no`, `pnpm exec`,
/// `yarn exec`, `php vendor/bin/x`); `None` for anything else
/// in front, and for a program at another path than `vendor/bin/` or
/// `node_modules/.bin/`. `npx` without `--no` and `bunx` install what is
/// missing from the network (npx assumes `--yes` without a terminal): out.
fn tool_of(words: &[String]) -> Option<(&str, &[String])> {
    let mut rest = words;
    loop {
        let first = rest.first()?.as_str();
        let second = rest.get(1).map(String::as_str);
        if first.contains('=') {
            if !sets_variable(first) {
                return None;
            }
            rest = &rest[1..];
        } else if first == "npx" {
            if !matches!(second, Some("--no" | "--no-install")) {
                return None;
            }
            rest = &rest[2..];
        } else if matches!(first, "pnpm" | "yarn") && second == Some("exec") {
            rest = &rest[2..];
        } else if first == "php" && second.is_some_and(|w| w.contains('/')) {
            // `php vendor/bin/pint` runs pint.
            rest = &rest[1..];
        } else {
            break;
        }
    }
    let program = rest.first()?.as_str();
    let tool = if program.contains('/') {
        let name = [
            "./vendor/bin/",
            "vendor/bin/",
            "./node_modules/.bin/",
            "node_modules/.bin/",
        ]
        .iter()
        .find_map(|p| program.strip_prefix(p))?;
        if name.contains('/') {
            return None;
        }
        name
    } else {
        program
    };
    Some((tool, &rest[1..]))
}

/// One fixed form of a check (Bastian, 03.12.2026: „Feste Formen“): the
/// words it starts with, in order (`NAME` = a script named like a check,
/// see [`checking_script`]), the words that must follow in any order, the
/// switches that may follow, each once, and for `cargo clippy` the end
/// `-- -D warnings`. Nothing else: no values, no bundled short options, no
/// free words (paths, test names, URLs, `npm:` specifiers), no `--` that
/// hands words on. What a project needs beyond this goes into
/// `[review] commands` of `.imkr.toml`.
struct Form {
    head: &'static str,
    need: &'static str,
    switches: &'static str,
    tail: &'static str,
}

const fn form(
    head: &'static str,
    need: &'static str,
    switches: &'static str,
    tail: &'static str,
) -> Form {
    Form {
        head,
        need,
        switches,
        tail,
    }
}

const CARGO_SWITCHES: &str =
    "--workspace --all --all-targets --all-features --locked --frozen --offline --release -q";
const VITEST_SWITCHES: &str = "--coverage --passWithNoTests --silent --changed --typecheck";
const PHP_TEST_SWITCHES: &str = "--compact --parallel --stop-on-failure";

/// Every check imkr takes from a project's files, on one screen. `go
/// build` is not here: on a single main package it writes the binary into
/// the tree; `go vet` checks the same code. Nor `make`/`just`: imkr does not
/// read what a target runs (npm and composer scripts it follows), so a
/// project names those in `[review] commands`.
const FORMS: &[Form] = &[
    // Rust. No `cargo +toolchain`: rustup takes a path there (Bastian,
    // 03.12.2026: „Audits ja, +toolchain nein“).
    form("cargo test", "", CARGO_SWITCHES, ""),
    form("cargo check", "", CARGO_SWITCHES, ""),
    form("cargo build", "", CARGO_SWITCHES, ""),
    form("cargo doc", "", CARGO_SWITCHES, ""),
    form("cargo clippy", "", CARGO_SWITCHES, "-- -D warnings"),
    form("cargo fmt", "--check", "--all", ""),
    form("cargo nextest run", "", CARGO_SWITCHES, ""),
    // The audits only read the advisory database.
    form("cargo deny check", "", "", ""),
    form("cargo audit", "", "", ""),
    form("cargo machete", "", "", ""),
    // Go.
    form("go test", "./...", "-race -short -v", ""),
    form("go vet", "./...", "", ""),
    // Scripts: their bodies must be fixed forms too (`script_writes`).
    form("npm test", "", "", ""),
    form("npm run NAME", "", "", ""),
    form("npm run-script NAME", "", "", ""),
    form("pnpm test", "", "", ""),
    form("pnpm run NAME", "", "", ""),
    form("pnpm NAME", "", "", ""),
    form("yarn test", "", "", ""),
    form("yarn run NAME", "", "", ""),
    form("yarn NAME", "", "", ""),
    form("bun run NAME", "", "", ""),
    form("npm audit", "", "", ""),
    form("pnpm audit", "", "", ""),
    form("yarn audit", "", "", ""),
    // JavaScript and TypeScript.
    form("vitest run", "", VITEST_SWITCHES, ""),
    form("vitest", "--run", VITEST_SWITCHES, ""),
    // No bare `vitest`: with `watch: true` in its config it keeps watching,
    // with `CI=1` too (vitest 5.0.5, measured). No `jest` without `--ci`:
    // without it jest writes new snapshots.
    form(
        "jest",
        "--ci",
        "--coverage --passWithNoTests --silent --runInBand",
        "",
    ),
    // With `--noEmit` tsc writes no JavaScript; with `incremental` or
    // `composite` it still writes its `.tsbuildinfo` (the gate shows it).
    form("tsc", "--noEmit", "--pretty --strict --skipLibCheck", ""),
    form(
        "vue-tsc",
        "--noEmit",
        "--pretty --strict --skipLibCheck",
        "",
    ),
    form("eslint", "", ". --quiet", ""),
    form("oxlint", "", ".", ""),
    // `-u`: --ignore-unknown.
    form("prettier", "--check", ". -u --ignore-unknown", ""),
    form("biome check", "", ".", ""),
    form("biome lint", "", ".", ""),
    form("biome ci", "", ".", ""),
    form("svelte-check", "", "", ""),
    form("astro check", "", "", ""),
    form("nuxi typecheck", "", "", ""),
    form("nuxt typecheck", "", "", ""),
    form("next lint", "", "", ""),
    form("vite build", "", "--ssr", ""),
    form("next build", "", "", ""),
    form("nuxt build", "", "", ""),
    form("nuxi build", "", "", ""),
    form("astro build", "", "", ""),
    form("playwright test", "", "", ""),
    form("node", "--test", "", ""),
    // PHP.
    form(
        "php artisan test",
        "",
        "--compact --parallel --stop-on-failure --coverage",
        "",
    ),
    form("pest", "", PHP_TEST_SWITCHES, ""),
    form("phpunit", "", PHP_TEST_SWITCHES, ""),
    form("paratest", "", PHP_TEST_SWITCHES, ""),
    form("pint", "--test", "-v", ""),
    form("phpstan analyse", "", "--no-progress", ""),
    form("phpstan analyze", "", "--no-progress", ""),
    form("larastan analyse", "", "--no-progress", ""),
    form("php-cs-fixer fix", "--dry-run", "--diff", ""),
    form("php-cs-fixer", "--dry-run", "--diff", ""),
    form("php-cs-fixer check", "", "--diff", ""),
    form("php-cs-fixer list-files", "", "", ""),
    form("rector process", "--dry-run", "", ""),
    form("rector", "--dry-run", "", ""),
    form("rector list", "", "", ""),
    form("phpcs", "", "", ""),
    form("psalm", "", "", ""),
    form("composer run NAME", "", "", ""),
    form("composer run-script NAME", "", "", ""),
    form("composer NAME", "", "", ""),
    form("composer audit", "", "", ""),
    form("composer validate", "", "--strict", ""),
    // Python. `ruff check` fixes with `fix = true` in pyproject.toml
    // unless told not to.
    form("pytest", "", "-q -x --lf", ""),
    form("python -m pytest", "", "-q -x --lf", ""),
    form("python3 -m pytest", "", "-q -x --lf", ""),
    form("mypy", ".", "--strict", ""),
    form("python -m mypy", ".", "--strict", ""),
    form("python3 -m mypy", ".", "--strict", ""),
    form("ruff check", "--no-fix", ".", ""),
    form("ruff check", "--diff", ".", ""),
    form("ruff format", "--check", ".", ""),
    form("black", "--check .", "", ""),
    // Deno: no free word, so no URL, `npm:` or `jsr:` to download.
    form("deno test", "", "", ""),
    form("deno lint", "", "", ""),
    form("deno check", "", "", ""),
    form("deno fmt", "--check", "", ""),
    // Git, only what reads.
    form("git diff", "--exit-code", "", ""),
    form("git diff", "--check", "", ""),
    form("git status", "--short", "", ""),
];

/// Whether `words` (the program first) are `form` exactly: its head in
/// order, then its needed words and switches in any order, each once,
/// then its tail if it has one.
fn fits(form: &Form, words: &[&str]) -> bool {
    let head: Vec<&str> = form.head.split_whitespace().collect();
    if words.len() < head.len() {
        return false;
    }
    let (start, mut rest) = words.split_at(head.len());
    let same = head.iter().zip(start).all(|(h, w)| {
        if *h == "NAME" {
            checking_script(w)
        } else {
            h == w
        }
    });
    if !same {
        return false;
    }
    let tail: Vec<&str> = form.tail.split_whitespace().collect();
    if !tail.is_empty() && rest.ends_with(&tail) {
        rest = &rest[..rest.len() - tail.len()];
    }
    let need: Vec<&str> = form.need.split_whitespace().collect();
    let switches: Vec<&str> = form.switches.split_whitespace().collect();
    let mut seen: Vec<&str> = Vec::new();
    for word in rest {
        if seen.contains(word) || !(need.contains(word) || switches.contains(word)) {
            return false;
        }
        seen.push(word);
    }
    need.iter().all(|n| seen.contains(n))
}

/// Whether `command` (one, without `&&`, `|`, …) is one of the [`FORMS`],
/// started at most through [`tool_of`]'s fixed prefixes. Everything else is
/// out, whatever it is: one check too few costs less than a `deploy`,
/// `publish` or `rm` run by a review.
pub fn allowed(command: &str) -> bool {
    let Some(words) = words_of(command) else {
        return false;
    };
    let Some((tool, args)) = tool_of(&words) else {
        return false;
    };
    let mut all = vec![tool];
    all.extend(args.iter().map(String::as_str));
    FORMS.iter().any(|f| fits(f, &all))
}

/// Whether a script (`npm run NAME`, `composer NAME`) is named like a
/// check: `test`, `lint:js`, `types:check`, `format:check`. Every part (cut
/// at `:`, `-`, `_`) is a checking word or a qualifier, one at least a
/// checking word, and a formatter comes only with `check`, `test`, `lint`,
/// `verify` or `validate`. `deploy`, `release`, `publish`, `fix`, `dev`,
/// `ci`, `watch` are none of them: such a script is not run.
fn checking_script(name: &str) -> bool {
    const CHECKS: &[&str] = &[
        "test",
        "tests",
        "lint",
        "check",
        "checks",
        "types",
        "typecheck",
        "typescript",
        "tsc",
        "analyse",
        "analyze",
        "stan",
        "phpstan",
        "psalm",
        "verify",
        "validate",
        "build",
        "audit",
        "coverage",
        "spell",
        "spellcheck",
        "unit",
        "e2e",
    ];
    const QUALIFIERS: &[&str] = &[
        "type",
        "js",
        "ts",
        "jsx",
        "tsx",
        "php",
        "css",
        "scss",
        "vue",
        "svelte",
        "all",
        "src",
        "app",
        "node",
        "server",
        "client",
        "browser",
        "web",
        "frontend",
        "backend",
        "api",
        "ui",
        "cli",
        "rust",
        "py",
        "feature",
        "features",
        "integration",
        "eslint",
        "stylelint",
        "oxlint",
        "vitest",
        "jest",
        "pest",
        "phpunit",
        "playwright",
        "quick",
        "full",
        "once",
        "run",
        "strict",
        "static",
        "format",
        "fmt",
        "prettier",
        "pint",
        "style",
        // `build:ssr`: the server bundle of the same build.
        "ssr",
    ];
    const FORMATS: &[&str] = &["format", "fmt", "prettier", "pint", "style"];
    let parts: Vec<&str> = name.split([':', '-', '_']).collect();
    let checking = |p: &&str| {
        matches!(
            *p,
            "check" | "checks" | "test" | "tests" | "lint" | "verify" | "validate"
        )
    };
    parts
        .iter()
        .all(|p| CHECKS.contains(p) || QUALIFIERS.contains(p))
        && parts.iter().any(|p| CHECKS.contains(p))
        && (!parts.iter().any(|p| FORMATS.contains(p)) || parts.iter().any(checking))
}

/// Whether a fixer (`php-cs-fixer`, `rector`) run as `rest` (the program
/// first) fixes unless `--dry-run`: `fix`, `process`, no subcommand, or a
/// path or flag, which run the default command.
fn fixes(rest: &[&str]) -> bool {
    match rest.get(1).copied() {
        None | Some("fix" | "process") => true,
        Some(w) => w.starts_with('-') || w.contains('/') || w.contains('.'),
    }
}

/// `line` cut into its commands at `&&`, `||`, `;`, `|`, `&` and line
/// ends, outside quotes. `2>&1`, `>&2`, `&>out` and `|&` are no extra
/// commands. Command substitution (`$(…)`, backticks) is not cut out:
/// [`words_of`] refuses it, and such a line is no check.
pub fn commands_in(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let end = |current: &mut String, out: &mut Vec<String>| {
        let command = current.split_whitespace().collect::<Vec<_>>().join(" ");
        if !command.is_empty() {
            out.push(command);
        }
        current.clear();
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let before = i.checked_sub(1).map(|b| chars[b]);
        let next = chars.get(i + 1).copied();
        if let Some(q) = quote {
            current.push(c);
            if c == q {
                quote = None;
            } else if c == '\\'
                && q == '"'
                && let Some(n) = next
            {
                current.push(n);
                i += 1;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                current.push(c);
            }
            '\\' => {
                current.push(c);
                if let Some(n) = next {
                    current.push(n);
                    i += 1;
                }
            }
            ';' | '\n' => end(&mut current, &mut out),
            '&' | '|' if next == Some(c) => {
                end(&mut current, &mut out);
                i += 1;
            }
            // `2>&1`, `>&2`, `&>out`, `|&`.
            '&' if before == Some('>') || next == Some('>') || before == Some('|') => {
                current.push(c)
            }
            '&' | '|' => end(&mut current, &mut out),
            _ => current.push(c),
        }
        i += 1;
    }
    end(&mut current, &mut out);
    out
}

/// The commands of the script `command` runs (`npm run X`, `npm test`,
/// `pnpm X`, `composer X`), one each, with npm's `preX` and `postX` around
/// it; `None` if the project has none of them.
fn script_body(files: &Files, command: &str) -> Option<Vec<String>> {
    let words = words_of(command)?;
    let (manager, args) = tool_of(&words)?;
    let first = args.first()?.as_str();
    let (file, name, hooks) = match manager {
        "npm" | "pnpm" | "yarn" | "bun" => (
            "package.json",
            match first {
                "test" | "t" | "tst" => "test",
                "run" | "run-script" => args.get(1)?.as_str(),
                other => other,
            },
            true,
        ),
        "composer" => (
            "composer.json",
            match first {
                "run" | "run-script" => args.get(1)?.as_str(),
                other => other,
            },
            false,
        ),
        _ => return None,
    };
    let json = files.json(file)?;
    let names = if hooks {
        vec![format!("pre{name}"), name.to_owned(), format!("post{name}")]
    } else {
        vec![name.to_owned()]
    };
    let mut lines: Vec<String> = Vec::new();
    for name in &names {
        match &json["scripts"][name.as_str()] {
            serde_json::Value::String(one) => lines.push(one.clone()),
            serde_json::Value::Array(many) => {
                lines.extend(many.iter().filter_map(|v| v.as_str().map(str::to_owned)))
            }
            _ => {}
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(
        lines
            .iter()
            .flat_map(|l| commands_in(l))
            // `@lint` in composer is its script lint.
            .map(|l| match l.strip_prefix('@') {
                // `@php vendor/bin/x` and `@composer x` run those.
                Some(other) if other.starts_with("php ") || other.starts_with("composer ") => {
                    other.to_owned()
                }
                Some(other) if manager == "composer" => format!("composer {other}"),
                _ => l.clone(),
            })
            .collect(),
    )
}

/// Whether a form that runs a project script fits `command` (`npm test`,
/// `pnpm run NAME`, `composer NAME`, …) and no other form does (`npm audit`,
/// `composer validate` are commands of their own).
fn runs_script(command: &str) -> bool {
    let Some(words) = words_of(command) else {
        return false;
    };
    let Some((tool, args)) = tool_of(&words) else {
        return false;
    };
    let mut all = vec![tool];
    all.extend(args.iter().map(String::as_str));
    let script = |f: &Form| {
        let manager = f.head.split(' ').next().unwrap_or_default();
        matches!(manager, "npm" | "pnpm" | "yarn" | "bun" | "composer")
            && (f.head.contains("NAME") || f.head.ends_with(" test"))
    };
    FORMS.iter().any(|f| script(f) && fits(f, &all))
        && !FORMS.iter().any(|f| !script(f) && fits(f, &all))
}

/// Whether the script `line` runs (and its `pre`/`post` scripts) would run
/// a command [`allowed`] does not take, followed into the scripts it calls;
/// deeper than a few levels counts as such. A script the project does not
/// have counts as such too: `pnpm tsc`, `yarn tsc` then run a program of
/// that name.
pub fn script_writes(files: &Files, line: &str) -> bool {
    fn down(files: &Files, command: &str, depth: usize) -> bool {
        let Some(body) = script_body(files, command) else {
            // `pnpm tsc` without a script `tsc` runs node_modules/.bin/tsc:
            // a script the project does not have is unknown.
            return runs_script(command);
        };
        depth > 3
            || body
                .iter()
                .any(|c| !allowed(c) || down(files, c, depth + 1))
    }
    // Every command of the line: `npm test && npm run fmt` runs both.
    commands_in(line).iter().any(|c| down(files, c, 0))
}

/// `line` in the form that checks without changing anything, and why it
/// was changed; `None` for a command a review does not run. Every command
/// of a line (`a && b`, `a; b`) must be [`allowed`] as written, and no
/// output is piped anywhere; flags are put into single commands only.
pub fn check_form(line: &str) -> Option<(String, Option<&'static str>)> {
    let line = without_comment(line.trim().trim_start_matches("$ ")).trim();
    if pipes_or_backgrounds(line) {
        return None;
    }
    let commands = commands_in(line);
    commands.first()?;
    if commands.len() < 2 {
        let (out, why) = checking_form(line);
        return allowed(&out).then_some((out, why));
    }
    commands
        .iter()
        .all(|c| allowed(c))
        .then(|| (line.to_owned(), None))
}

/// Whether `line` pipes a command's output (`|`, `|&`) or sends a command
/// into the background (`&`) outside quotes. `||` and `&&` are neither, nor
/// is `&` in a redirection (`2>&1`, `&>/dev/null`). In the background a
/// check may not have finished when the bee's `git status` gate and its
/// verdict come.
fn pipes_or_backgrounds(line: &str) -> bool {
    let mut quote: Option<char> = None;
    let mut before = ' ';
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '\\' => {
                    chars.next();
                }
                '\'' | '"' => quote = Some(c),
                '|' | '&' if chars.peek() == Some(&c) => {
                    chars.next();
                }
                '|' => return true,
                '&' if before != '>' && chars.peek() != Some(&'>') => return true,
                _ => {}
            },
        }
        before = c;
    }
    false
}

/// `line` without a comment at its end (`cargo fmt # format`), so a
/// checking flag is not put behind it: a `#` that starts a word outside
/// quotes.
fn without_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut before = ' ';
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if c == '\\' && q == '"' {
                escaped = true;
            }
        } else if c == '\\' {
            escaped = true;
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else if c == '#' && before.is_whitespace() {
            return &line[..i];
        }
        before = c;
    }
    line
}

/// One command in the form that checks instead of changing: formatters
/// get their checking flag, fixers their dry run, with why. Whether the
/// result is a check at all, [`allowed`] says.
fn checking_form(line: &str) -> (String, Option<&'static str>) {
    const WHY: &str = "prüft statt umzuformatieren";
    let as_is = (line.to_owned(), None);
    let Some(parsed) = words_of(line) else {
        return as_is;
    };
    let Some((tool, args)) = tool_of(&parsed) else {
        return as_is;
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let first = args.first().map(String::as_str);
    // At the end: no form a flag is added to takes a `--`.
    let add = |flag: &str| (format!("{} {flag}", words.join(" ")), Some(WHY));
    match tool {
        "prettier" => {
            let write = |w: &str| matches!(w, "--write" | "-w");
            let lists = |w: &str| matches!(w, "-c" | "--list-different" | "-l");
            if words.iter().any(|w| write(w) || lists(w)) {
                let out: Vec<&str> = words
                    .iter()
                    .map(|w| if write(w) || lists(w) { "--check" } else { w })
                    .collect();
                let why = words.iter().any(|w| write(w)).then_some(WHY);
                (out.join(" "), why)
            } else if has("--check") {
                as_is
            } else {
                add("--check")
            }
        }
        "cargo" if first == Some("fmt") && !has("--check") => add("--check"),
        "ruff" if first == Some("format") && !has("--check") => add("--check"),
        "deno" if first == Some("fmt") && !has("--check") => add("--check"),
        // `--dirty` means nothing in a fresh review tree, `--format X` only
        // how it reports: both go, so the line is the fixed form.
        "pint" if !has("--test") => {
            let mut out: Vec<&str> = Vec::new();
            let mut skip = false;
            for w in &words {
                if skip {
                    skip = false;
                } else if *w == "--format" {
                    skip = true;
                } else if *w != "--dirty" && !w.starts_with("--format=") {
                    out.push(w);
                }
            }
            out.push("--test");
            (out.join(" "), Some(WHY))
        }
        "php-cs-fixer" | "rector" if !has("--dry-run") => {
            let mut rest = vec![tool];
            rest.extend(args.iter().map(String::as_str));
            if fixes(&rest) {
                add("--dry-run")
            } else {
                as_is
            }
        }
        _ => as_is,
    }
}

/// One command of the briefing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub line: String,
    pub kind: Kind,
    /// Where it came from: `.imkr.toml`, `AGENTS.md:21`, `Cargo.toml`.
    pub source: String,
    /// Why imkr changed it, with what was written.
    pub changed: Option<String>,
}

/// A Markdown heading: line number (from 1), level, title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    pub line: usize,
    pub level: usize,
    pub title: String,
}

/// The headings of `text`, not counting `#` in code blocks.
pub fn headings(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fenced = false;
    for (i, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let level = line.chars().take_while(|c| *c == '#').count();
        if level > 0 && line[level..].starts_with(' ') {
            out.push(Heading {
                line: i + 1,
                level,
                title: line[level..].trim().to_owned(),
            });
        }
    }
    out
}

/// The sections of `text` whose title holds one of `words` (lower case):
/// the heading and the lines up to the next heading of the same level or
/// above, each with its number.
fn sections<'a>(text: &'a str, words: &[&str]) -> Vec<(Heading, Vec<(usize, &'a str)>)> {
    let lines: Vec<&str> = text.lines().collect();
    let all = headings(text);
    let mut out = Vec::new();
    for (i, heading) in all.iter().enumerate() {
        let title = heading.title.to_lowercase();
        if !words.iter().any(|w| title.contains(w)) {
            continue;
        }
        let end = all[i + 1..]
            .iter()
            .find(|h| h.level <= heading.level)
            .map_or(lines.len(), |h| h.line - 1);
        let body = (heading.line..end).map(|n| (n + 1, lines[n])).collect();
        out.push((heading.clone(), body));
    }
    out
}

/// The text in single backticks on `line`.
fn code_spans(line: &str) -> Vec<&str> {
    line.split('`').skip(1).step_by(2).collect()
}

/// Words that say "do not run this" on a line.
fn forbids(line: &str) -> bool {
    let line = line.to_lowercase();
    ["do not", "don't", "never", "nicht ", "nie "]
        .iter()
        .any(|w| line.contains(w))
}

/// Headings that hold the commands of a project.
const COMMAND_SECTIONS: [&str; 10] = [
    "command", "check", "quality", "gate", "test", "verif", "prüf", "befehl", "lint", "format",
];

/// The checking commands named in the command sections of `text`, from
/// inline code and code blocks; `file` for the source.
pub fn doc_checks(file: &str, text: &str) -> Vec<Check> {
    let mut out: Vec<Check> = Vec::new();
    for (_, body) in sections(text, &COMMAND_SECTIONS) {
        let mut fenced = false;
        for (n, line) in body {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                continue;
            }
            let found: Vec<&str> = if fenced {
                vec![line]
            } else if forbids(line) {
                Vec::new()
            } else {
                code_spans(line)
            };
            for raw in found {
                let Some((line_out, why)) = check_form(raw) else {
                    continue;
                };
                let source = format!("{file}:{n}");
                add_doc_check(
                    &mut out,
                    line_out,
                    why.map(|w| format!("{w}: `{}`", raw.trim())),
                    source,
                );
            }
        }
    }
    out
}

/// Adds a command found in the docs; one named again with the same program
/// and subcommand (`cargo clippy …` twice) gives its flags to the first.
fn add_doc_check(out: &mut Vec<Check>, line: String, changed: Option<String>, source: String) {
    let key = |l: &str| l.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
    let short = |l: &str| l.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    let kind = kind_of(&line);
    // `npm run check` and `npm run build` are not the same: three words for
    // a script, two for the rest.
    let same = |c: &Check| {
        c.kind == kind
            && if line.split_whitespace().nth(1) == Some("run") {
                key(&c.line) == key(&line)
            } else {
                short(&c.line) == short(&line)
            }
    };
    if let Some(first) = out.iter_mut().find(|c| same(c)) {
        let words: Vec<String> = first.line.split_whitespace().map(str::to_owned).collect();
        let flags: Vec<&str> = line
            .split_whitespace()
            // Not what narrows a run to some tests (`--filter=x`).
            .filter(|w| {
                w.starts_with("--")
                    && w.len() > 2
                    && !w.contains('=')
                    && !matches!(*w, "--filter" | "--package" | "--test" | "--bin" | "--lib")
                    && !words.iter().any(|x| x == w)
            })
            .collect();
        // Before a `--` that hands arguments on, if there is one.
        if !flags.is_empty() {
            let mut merged: Vec<String> = Vec::new();
            let mut put = false;
            for w in words {
                if w == "--" && !put {
                    merged.extend(flags.iter().map(|f| (*f).to_owned()));
                    put = true;
                }
                merged.push(w);
            }
            if !put {
                merged.extend(flags.iter().map(|f| (*f).to_owned()));
            }
            first.line = merged.join(" ");
        }
        let at = source.rsplit(':').next().unwrap_or_default();
        let known = first
            .source
            .split(", ")
            .any(|s| s.rsplit(':').next() == Some(at));
        if !known {
            first.source = format!("{}, :{at}", first.source);
        }
        return;
    }
    out.push(Check {
        kind,
        line,
        source,
        changed,
    });
}

/// Which `npm` a project uses, by its lock file.
fn package_manager(files: &Files) -> &'static str {
    if files.exists("pnpm-lock.yaml") {
        "pnpm"
    } else if files.exists("yarn.lock") {
        "yarn"
    } else if files.exists("bun.lock") || files.exists("bun.lockb") {
        "bun"
    } else {
        "npm"
    }
}

/// Scripts a review runs, by name.
const SCRIPTS: [&str; 9] = [
    "test",
    "lint",
    "check",
    "types",
    "typecheck",
    "types:check",
    "type-check",
    "format:check",
    "build",
];

/// What the manifests of `repo` say checks it: the fallback.
pub fn manifest_checks(files: &Files) -> Vec<Check> {
    let mut out = Vec::new();
    let mut put = |line: String, source: &str| {
        out.push(Check {
            kind: kind_of(&line),
            line,
            source: source.to_owned(),
            changed: None,
        });
    };
    if let Some(text) = files.read("Cargo.toml") {
        let workspace = text
            .parse::<toml::Table>()
            .is_ok_and(|t| t.contains_key("workspace"));
        let all = if workspace { " --workspace" } else { "" };
        put(format!("cargo test{all}"), "Cargo.toml");
        put(
            format!("cargo clippy{all} --all-targets -- -D warnings"),
            "Cargo.toml",
        );
        put(
            format!("cargo fmt{} --check", if workspace { " --all" } else { "" }),
            "Cargo.toml",
        );
        if files.exists("deny.toml") {
            put("cargo deny check".into(), "deny.toml");
        }
    }
    if let Some(package) = files.json("package.json") {
        let pm = package_manager(files);
        if let Some(scripts) = package["scripts"].as_object() {
            for name in SCRIPTS {
                if scripts.contains_key(name) {
                    let line = if name == "test" {
                        format!("{pm} test")
                    } else {
                        format!("{pm} run {name}")
                    };
                    put(line, "package.json");
                }
            }
        }
    }
    if let Some(composer) = files.json("composer.json") {
        let has = |name: &str| {
            ["require", "require-dev"]
                .iter()
                .any(|k| composer[k].get(name).is_some())
        };
        if composer["scripts"].get("test").is_some() {
            put("composer test".into(), "composer.json");
        } else if files.exists("artisan") {
            put("php artisan test".into(), "composer.json");
        } else if has("phpunit/phpunit") || has("pestphp/pest") {
            put(
                format!(
                    "vendor/bin/{}",
                    if has("pestphp/pest") {
                        "pest"
                    } else {
                        "phpunit"
                    }
                ),
                "composer.json",
            );
        }
        if has("laravel/pint") {
            put("vendor/bin/pint --test".into(), "composer.json");
        }
        if has("phpstan/phpstan") || has("larastan/larastan") || has("nunomaduro/larastan") {
            put("vendor/bin/phpstan analyse".into(), "composer.json");
        }
    }
    out
}

/// The commands that check `repo`: `[review] commands` alone if given, else
/// those of AGENTS.md/CLAUDE.md, with the manifests' for what the docs do
/// not cover (by kind and tool family).
pub fn checks(files: &Files, project: &Project) -> Vec<Check> {
    if !project.commands.is_empty() {
        return project
            .commands
            .iter()
            .map(|line| Check {
                kind: kind_of(line),
                line: line.clone(),
                source: crate::worktree::PROJECT_FILE.to_owned(),
                changed: None,
            })
            .collect();
    }
    let mut out = Vec::new();
    for file in ["AGENTS.md", "CLAUDE.md"] {
        if let Some(text) = files.read(file) {
            for check in doc_checks(file, &text) {
                if !out.iter().any(|c: &Check| c.line == check.line) {
                    out.push(check);
                }
            }
        }
    }
    // What a script really runs decides, not its name (`lint` may fix).
    out.retain(|c| !script_writes(files, &c.line));
    for check in manifest_checks(files)
        .into_iter()
        .filter(|c| !script_writes(files, &c.line))
    {
        let covered = out
            .iter()
            .any(|c| c.kind == check.kind && family(&c.line) == family(&check.line));
        if !covered {
            out.push(check);
        }
    }
    out
}

/// Whether `repo` is a web app: `[review] web`, else a Laravel route file or
/// a frontend framework in package.json.
pub fn is_web(files: &Files, project: &Project) -> bool {
    if let Some(web) = project.web {
        return web;
    }
    if files.exists("routes/web.php") {
        return true;
    }
    let Some(package) = files.json("package.json") else {
        return false;
    };
    const FRAMEWORKS: [&str; 11] = [
        "vite",
        "@inertiajs/react",
        "@inertiajs/vue3",
        "react",
        "vue",
        "next",
        "nuxt",
        "svelte",
        "@sveltejs/kit",
        "astro",
        "vite-plus",
    ];
    ["dependencies", "devDependencies"].iter().any(|k| {
        package[k]
            .as_object()
            .is_some_and(|deps| FRAMEWORKS.iter().any(|f| deps.contains_key(*f)))
    })
}

/// Headings that hold a project's rules and the skills it names.
const RULE_SECTIONS: [&str; 6] = [
    "skill",
    "convention",
    "konvention",
    "regel",
    "rule",
    "guideline",
];

/// Whether `text` only imports AGENTS.md (`@AGENTS.md`), as CLAUDE.md often does.
fn only_imports(text: &str) -> bool {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    !lines.is_empty() && lines.iter().all(|l| l.starts_with('@'))
}

/// The rule files of the reviewed commit as briefing lines: file, size, and the
/// sections to read with their lines.
pub fn rules(files: &Files) -> Vec<String> {
    let mut out = Vec::new();
    for file in ["AGENTS.md", "CLAUDE.md"] {
        let path = files.shown(file);
        let Some(text) = files.read(file) else {
            continue;
        };
        if only_imports(&text) {
            let imports: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with('@'))
                .collect();
            out.push(format!(
                "- `{}` bindet nur ein: {}",
                path.display(),
                imports.join(", ")
            ));
            continue;
        }
        let all = headings(&text);
        let top = all.iter().map(|h| h.level).min().unwrap_or(1);
        let mut named: Vec<String> = all
            .iter()
            .filter(|h| {
                let title = h.title.to_lowercase();
                h.level <= top + 1
                    || RULE_SECTIONS.iter().any(|w| title.contains(w))
                    || COMMAND_SECTIONS.iter().any(|w| title.contains(w))
            })
            .map(|h| format!("{} (Z. {})", h.title, h.line))
            .collect();
        const SHOWN: usize = 14;
        if named.len() > SHOWN {
            let more = named.len() - SHOWN;
            named.truncate(SHOWN);
            named.push(format!("… {more} weitere"));
        }
        let mut line = format!("- `{}` ({} Zeilen)", path.display(), text.lines().count());
        if !named.is_empty() {
            line.push_str(&format!(" — Abschnitte: {}", named.join(", ")));
        }
        out.push(line);
    }
    if out.is_empty() {
        out.push(
            "- Das Repo hat weder AGENTS.md noch CLAUDE.md. Prüf gegen die Gepflogenheiten des \
             umgebenden Codes und sag dem Keeper, dass das Projekt keine geschriebenen Regeln hat."
                .to_owned(),
        );
    }
    out
}

/// Whether `word` looks like a skill's name.
fn skill_like(word: &str) -> bool {
    let (plugin, name) = word.split_once(':').unwrap_or(("", word));
    let ok = |s: &str| {
        s.len() >= 3
            && s.starts_with(|c: char| c.is_ascii_lowercase())
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    ok(name) && (plugin.is_empty() || ok(plugin))
}

/// A skill the rules name: where they name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    pub at: String,
}

/// The skills the rule files of `repo` name: the first code span of a list
/// item in a skills section, a span followed by "skill", or a span that is
/// a skill `known` has.
pub fn named_skills(files: &Files, known: impl Fn(&str) -> bool) -> Vec<Named> {
    let mut out: Vec<Named> = Vec::new();
    for file in ["AGENTS.md", "CLAUDE.md"] {
        let Some(text) = files.read(file) else {
            continue;
        };
        for (heading, body) in sections(&text, &RULE_SECTIONS) {
            let skills_section = heading.title.to_lowercase().contains("skill");
            for (n, line) in body {
                let trimmed = line.trim_start();
                let item = trimmed.starts_with("- ") || trimmed.starts_with("* ");
                for (i, span) in code_spans(line).into_iter().enumerate() {
                    if !skill_like(span) {
                        continue;
                    }
                    let after = line
                        .split_once(&format!("`{span}`"))
                        .map(|(_, rest)| rest.trim_start().to_lowercase())
                        .unwrap_or_default();
                    let said = (skills_section && item && i == 0)
                        || after.starts_with("skill")
                        || known(span);
                    if said && !out.iter().any(|s| s.name == span) {
                        out.push(Named {
                            name: span.to_owned(),
                            at: format!("{file}:{n}"),
                        });
                    }
                }
            }
        }
    }
    out
}

/// Where a bee's agent finds skills, as imkr can tell.
#[derive(Clone, Debug, Default)]
pub struct SkillPlaces {
    /// The repository's own folders, each with whether the agent loads it
    /// by itself (Claude Code reads `.claude/skills`, Codex `.agents/skills`).
    pub repo: Vec<(&'static str, bool)>,
    /// The account's (or user's) folder and how to call it.
    pub account: Option<(PathBuf, String)>,
    /// Installed plugins: name and install folder.
    pub plugins: Vec<(String, PathBuf)>,
}

/// Where `skill` is, as a briefing word, or `None` if nowhere imkr looks.
fn found_in(places: &SkillPlaces, files: &Files, skill: &str) -> Option<String> {
    let (plugin, name) = skill.split_once(':').unwrap_or(("", skill));
    let has = |dir: &Path| dir.join(name).join("SKILL.md").is_file();
    let in_repo = |dir: &str| files.exists(&format!("{dir}/{name}/SKILL.md"));
    if plugin.is_empty() {
        for (dir, loaded) in &places.repo {
            if in_repo(dir) && *loaded {
                return Some("Repo".to_owned());
            }
        }
        if let Some((dir, label)) = &places.account
            && has(dir)
        {
            return Some(label.clone());
        }
    }
    for (plugin_name, dir) in &places.plugins {
        if (plugin.is_empty() || plugin_name == plugin) && has(&dir.join("skills")) {
            return Some(format!("Plugin {plugin_name}"));
        }
    }
    if plugin.is_empty() {
        for (dir, loaded) in &places.repo {
            if in_repo(dir) && !*loaded {
                return Some(format!(
                    "nur in `{}` — lädt dein Agent nicht von selbst: lies `{}`",
                    files.shown(dir).display(),
                    files.shown(&format!("{dir}/{name}/SKILL.md")).display()
                ));
            }
        }
    }
    None
}

/// The skills in `dir`: folder names with a SKILL.md.
fn skills_in(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("SKILL.md").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// Skills that check: testing, review, end-to-end; browser and DevStack
/// only for a web app.
fn reviews(name: &str, web: bool) -> bool {
    let name = name.rsplit(':').next().unwrap_or(name);
    name.contains("test")
        || name.contains("review")
        || name.contains("e2e")
        || name == "qa"
        || (web && (name.contains("browser") || name == "devstack"))
}

/// The skills part of the briefing, and the named skills nowhere to be
/// found (for the keeper, on stderr too).
pub fn skills_text(files: &Files, places: &SkillPlaces, web: bool) -> (String, Vec<String>) {
    let named = named_skills(files, |s| found_in(places, files, s).is_some());
    let mut lines = Vec::new();
    let mut missing = Vec::new();
    if named.is_empty() {
        lines.push("- Die Regeln nennen keine Skills.".to_owned());
    }
    for skill in &named {
        match found_in(places, files, &skill.name) {
            Some(place) => lines.push(format!(
                "- `{}` — genannt in {}; da: {place}",
                skill.name, skill.at
            )),
            None => {
                lines.push(format!(
                    "- `{}` — genannt in {}; **fehlt** für dieses Konto/diesen Rechner",
                    skill.name, skill.at
                ));
                missing.push(skill.name.clone());
            }
        }
    }
    let mut checking: Vec<String> = Vec::new();
    let mut all: Vec<String> = places
        .repo
        .iter()
        .flat_map(|(d, _)| {
            files
                .list(d)
                .into_iter()
                .filter(move |s| files.exists(&format!("{d}/{s}/SKILL.md")))
        })
        .collect();
    if let Some((dir, _)) = &places.account {
        all.extend(skills_in(dir));
    }
    for (plugin, dir) in &places.plugins {
        all.extend(
            skills_in(&dir.join("skills"))
                .into_iter()
                .map(|s| format!("{plugin}:{s}")),
        );
    }
    for skill in all {
        if reviews(&skill, web)
            && !named.iter().any(|n| n.name == skill)
            && !checking.contains(&skill)
        {
            checking.push(skill);
        }
    }
    lines.push(String::new());
    lines.push("Prüf-Skills:".to_owned());
    for skill in &checking {
        let place = found_in(places, files, skill).unwrap_or_default();
        lines.push(format!("- `{skill}` — da: {place}"));
    }
    lines.push(
        "- `code-review`, `security-review` — in Claude Code eingebaut, wenn sie in deiner Liste stehen"
            .to_owned(),
    );
    (lines.join("\n"), missing)
}

/// Where the agent `tool`, started as `agent` (`<claude@work>` or a plain
/// placeholder), finds skills besides the repository: its account's
/// folder and the plugins installed there.
pub fn skill_places(tool: &str, agent: &str) -> SkillPlaces {
    let codex = tool == "codex";
    let repo_dirs = vec![(".claude/skills", !codex), (".agents/skills", codex)];
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let account = agent
        .strip_prefix('<')
        .and_then(|a| a.strip_suffix('>'))
        .and_then(|a| a.split_once('@'))
        .and_then(|(tool, name)| {
            let dir = crate::persist::state_dir()
                .ok()?
                .join("accounts")
                .join(tool)
                .join(name);
            Some((dir, format!("Konto {tool}:{name}")))
        })
        .or_else(|| {
            let (var, own) = match tool {
                "claude" => ("CLAUDE_CONFIG_DIR", ".claude"),
                "codex" => ("CODEX_HOME", ".codex"),
                _ => return None,
            };
            Some(match std::env::var_os(var) {
                Some(dir) => (PathBuf::from(dir), format!("Konto ({var})")),
                None => (home.join(own), format!("~/{own}")),
            })
        });
    let plugins = account
        .as_ref()
        .and_then(|(root, _)| {
            std::fs::read_to_string(root.join("plugins/installed_plugins.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        })
        .and_then(|v| v["plugins"].as_object().cloned())
        .map(|all| {
            all.iter()
                .filter_map(|(key, installs)| {
                    let name = key.split('@').next().unwrap_or(key).to_owned();
                    let path = installs.as_array()?.last()?["installPath"].as_str()?;
                    Some((name, PathBuf::from(path)))
                })
                .collect()
        })
        .unwrap_or_default();
    SkillPlaces {
        repo: repo_dirs,
        account: account.map(|(root, label)| (root.join("skills"), label)),
        plugins,
    }
}

/// The commands part of the briefing.
fn commands_text(checks: &[Check]) -> String {
    if checks.is_empty() {
        return "- imkr hat keine Prüfbefehle gefunden. Such sie in den Regeln oben und sag dem \
                 Keeper, dass das Projekt sie in `.imkr.toml` unter `[review] commands` nennen sollte."
            .to_owned();
    }
    checks
        .iter()
        .map(|c| {
            // `[review] commands` are the project's own choice, as written.
            let command = if c.source == crate::worktree::PROJECT_FILE {
                c.line.clone()
            } else {
                with_ci(&c.line)
            };
            let mut line = format!("- `{command}` — aus {}", c.source);
            if let Some(changed) = &c.changed {
                line.push_str(&format!(" (geändert, {changed})"));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `line` with `CI=1` in front of each of its commands (after `&&`, `||`,
/// `;`, a line end, outside quotes) that does not set `CI` already. Taken from the
/// project's files, a check runs so: `vitest run` and `jest` then write no
/// new snapshots (vitest 5.0.5 measured; a config with `update: true`
/// still does, which the bee's `git status --short` gate shows), and tools
/// leave watch modes and prompts.
fn with_ci(line: &str) -> String {
    fn put(out: &mut String, command: &str) {
        let trimmed = command.trim_start();
        let lead = &command[..command.len() - trimmed.len()];
        let sets_ci = trimmed
            .split_whitespace()
            .take_while(|w| w.contains('='))
            .any(|w| w.starts_with("CI="));
        out.push_str(lead);
        if !trimmed.is_empty() && !sets_ci {
            out.push_str("CI=1 ");
        }
        out.push_str(trimmed);
    }
    let mut out = String::new();
    let mut start = 0;
    let mut quote: Option<char> = None;
    let bytes: Vec<(usize, char)> = line.char_indices().collect();
    let mut i = 0;
    while i < bytes.len() {
        let (at, c) = bytes[i];
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None => {
                let next = bytes.get(i + 1).map(|b| b.1);
                let width = match (c, next) {
                    ('&', Some('&')) | ('|', Some('|')) => 2,
                    (';' | '\n', _) => 1,
                    _ => 0,
                };
                if width > 0 {
                    put(&mut out, &line[start..at]);
                    let end = at + width;
                    out.push_str(&line[at..end]);
                    start = end;
                    i += width;
                    continue;
                }
            }
        }
        i += 1;
    }
    put(&mut out, &line[start..]);
    out
}

/// What a review tree needs besides its checkout, as briefing lines.
fn needs(tree: &Path, repo: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let missing = |dir: &str| repo.join(dir).exists() && !tree.join(dir).exists();
    if missing("vendor") {
        out.push(
            "- `vendor/` fehlt im Prüfbaum (git trägt es nicht). `composer install` im Prüfbaum, \
             oder das Projekt nennt es in `.imkr.toml` unter `[worktree] symlink`."
                .to_owned(),
        );
    }
    if missing("node_modules") {
        out.push(
            "- `node_modules/` fehlt im Prüfbaum. Installier es dort mit dem Lockfile (`npm ci` \
             o. ä.), oder das Projekt nennt es in `.imkr.toml` unter `[worktree] symlink`."
                .to_owned(),
        );
    }
    if missing(".env") {
        out.push(
            "- `.env` fehlt im Prüfbaum: `[worktree] copy = [\".env\"]` in `.imkr.toml` holt sie mit."
                .to_owned(),
        );
    }
    out
}

/// What [`build`] needs.
pub struct Input<'a> {
    pub name: &'a str,
    /// The keeper's address the bee reports to.
    pub keeper: &'a str,
    pub task: Option<u64>,
    pub level: Level,
    /// The main checkout.
    pub repo: &'a Path,
    /// The review tree (planned or made).
    pub tree: &'a Path,
    /// What the project says about itself, as of the reviewed commit.
    pub files: &'a Files,
    pub range: &'a Range,
    pub places: &'a SkillPlaces,
    /// Lines about the build folder and the tree's setup.
    pub build: Vec<String>,
    /// The keeper's own additions (`--brief`).
    pub extra: Option<&'a str>,
}

/// Whether `a` and `b` are the same folder (also when not there yet).
fn same_place(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
}

/// The briefing, and what the keeper should hear (a named skill missing,
/// a template of one's own without a needed part).
pub fn build(input: &Input) -> Result<(String, Vec<String>)> {
    let files = input.files;
    let project = project(files)?;
    let web = is_web(files, &project);
    let checks = checks(files, &project);
    let (skills, missing) = skills_text(files, input.places, web);
    let (log, stat) = log_and_stat(input.repo, input.range);
    let mut warnings: Vec<String> = missing
        .iter()
        .map(|s| format!("the rules name the skill {s}, which this account/machine does not have"))
        .collect();
    let mut build = input.build.clone();
    build.extend(needs(input.tree, input.repo));
    if files.exists("artisan") && !files.exists("Cargo.toml") {
        build.push(
            "- PHP-Tests: der DevStack-Container (Skill `devstack`) mountet den geteilten Baum, \
             nicht deinen Prüfbaum. Laufen sie dort, vergleich wie im Browser-Teil, ob der \
             geteilte Baum den geprüften Commit enthält."
                .to_owned(),
        );
    }
    let build = if build.is_empty() {
        String::new()
    } else {
        format!("\nBau und Umgebung:\n\n{}", build.join("\n"))
    };
    let mut extra = String::new();
    if let Some(notes) = project.notes.as_deref().filter(|n| !n.trim().is_empty()) {
        extra.push_str(&format!(
            "\n## Hinweise des Projekts (.imkr.toml)\n\n{}\n",
            notes.trim()
        ));
    }
    if let Some(more) = input.extra.filter(|t| !t.trim().is_empty()) {
        extra.push_str(&format!("\n## Zusatz vom Keeper\n\n{}\n", more.trim()));
    }
    // Not run from a pane ("the user at …"): no address to report to.
    let keeper = if input.keeper.contains(char::is_whitespace) {
        warnings.push(
            "not started from a keeper's pane: the briefing has no address to report to".into(),
        );
        "<Adresse des Keepers>".to_owned()
    } else {
        input.keeper.to_owned()
    };
    let vars: Vec<(&str, String)> = vec![
        ("name", input.name.to_owned()),
        ("keeper", keeper),
        (
            "task",
            input
                .task
                .map(|t| format!(", Task #{t}"))
                .unwrap_or_default(),
        ),
        ("level", input.level.word().to_owned()),
        ("repo", input.repo.display().to_string()),
        ("tree", input.tree.display().to_string()),
        ("range", input.range.shown()),
        ("to", input.range.to.clone()),
        ("log", log),
        ("stat", stat),
        ("rules", rules(files).join("\n")),
        ("skills", skills),
        ("commands", commands_text(&checks)),
        ("build", build),
        ("extra", extra),
    ];
    let flags = [
        ("voll", input.level == Level::Full),
        ("kurz", input.level == Level::Short),
        ("web", web),
    ];
    let (template, own) = template();
    let (text, lacking) = fill(&template, &vars, &flags);
    if let Some(own) = own {
        for (key, _) in &lacking {
            warnings.push(format!(
                "{} has no {{{{{key}}}}}: added at its end",
                own.display()
            ));
        }
    }
    Ok((text, warnings))
}

/// The template: `roles/reviewer.md` next to the config if there is one
/// (and which), else the built-in one.
fn template() -> (String, Option<PathBuf>) {
    let own = crate::config::path()
        .ok()
        .and_then(|p| Some(p.parent()?.join("roles/reviewer.md")));
    match own.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        Some(text) if !text.trim().is_empty() => (text, own),
        _ => (TEMPLATE.to_owned(), None),
    }
}

/// `template` with `{{key}}` filled in, `{{#flag}}…{{/flag}}` kept or left
/// out, and the [`NEEDED`] parts it lacks added at its end (returned too).
pub fn fill(
    template: &str,
    vars: &[(&str, String)],
    flags: &[(&str, bool)],
) -> (String, Vec<(&'static str, &'static str)>) {
    let mut text = template.to_owned();
    for (flag, on) in flags {
        let open = format!("{{{{#{flag}}}}}");
        let close = format!("{{{{/{flag}}}}}");
        while let Some(start) = text.find(&open) {
            let Some(len) = text[start..].find(&close) else {
                break;
            };
            let end = start + len;
            let inner = text[start + open.len()..end].to_owned();
            let mut after = end + close.len();
            // The line a tag stood on alone goes with it.
            if text[after..].starts_with('\n') {
                after += 1;
            }
            let inner = inner.strip_prefix('\n').unwrap_or(&inner).to_owned();
            text.replace_range(start..after, if *on { &inner } else { "" });
        }
    }
    let lacking: Vec<(&'static str, &'static str)> = NEEDED
        .iter()
        .filter(|(key, _)| !text.contains(&format!("{{{{{key}}}}}")))
        .copied()
        .collect();
    for (key, title) in &lacking {
        text.push_str(&format!("\n## {title}\n\n{{{{{key}}}}}\n"));
    }
    for (key, value) in vars {
        text = text.replace(&format!("{{{{{key}}}}}"), value);
    }
    (text, lacking)
}

/// The worktree setup with `.imkr.toml` as of commit `rev`, not as the
/// shared checkout has it now.
pub fn setup_at(
    main: &Path,
    rev: &str,
    global: &crate::worktree::Setup,
) -> Result<crate::worktree::Setup> {
    let text = git(
        main,
        &["show", &format!("{rev}:{}", crate::worktree::PROJECT_FILE)],
    )
    .ok();
    crate::worktree::setup_from(text.as_deref(), global)
}

/// The folder the review tree of bee `name` goes in: beside the other
/// worktrees of `main` (`.worktrees/<repo>/review-NAME`).
pub fn tree_dir(main: &Path, name: &str, setup: &crate::worktree::Setup) -> Result<PathBuf> {
    let base =
        crate::worktree::base_for(main, setup).context("the repository has no folder above it")?;
    crate::worktree::dir_for(main, &format!("review-{name}"), &base)
        .context("the repository has no name")
}

/// Makes the review tree: a detached worktree of `main` on `to`, with what
/// `[worktree]` copies and links, and its `post_create` run (output on
/// stderr). Says what it did, and what failed.
pub fn make_tree(
    main: &Path,
    name: &str,
    to: &str,
    global: &crate::worktree::Setup,
) -> Result<(PathBuf, Vec<String>)> {
    // `[worktree]` as the reviewed commit has it.
    let setup = setup_at(main, to, global)?;
    let dir = tree_dir(main, name, &setup)?;
    if dir.symlink_metadata().is_ok() {
        bail!(
            "{} is there already: a review gets a fresh tree, remove the old one with \
             `imkr worktree rm review-{name} --force`",
            dir.display()
        );
    }
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    git(
        main,
        &["worktree", "add", "--detach", &dir.to_string_lossy(), to],
    )?;
    let mut notes: Vec<String> = crate::worktree::prepare(main, &dir, &setup)?
        .into_iter()
        .map(|done| format!("- Prüfbaum: {done} (aus [worktree])"))
        .collect();
    for step in &setup.post_create {
        let status = Command::new("sh")
            .args(["-c", step])
            .current_dir(&dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::io::stderr())
            .status();
        if !status.is_ok_and(|s| s.success()) {
            notes.push(format!(
                "- `post_create` `{step}` ist im Prüfbaum gescheitert: führ ihn selbst aus oder sag es dem Keeper."
            ));
        }
    }
    Ok((dir, notes))
}

/// The build folder review bees of a Rust repository share, and the lines
/// that say so. Not the main checkout's `target`: a build of another commit
/// there would overwrite the binary a running dev server or a building bee
/// uses. One folder per repository beside its worktrees, so the second
/// review is warm; first filled from the main `target` where the disk can
/// share blocks (`cp --reflink=always`, btrfs/xfs), else built cold. Two
/// reviews at once wait for each other on cargo's own lock.
///
/// The folder grows with every review and is not cleared by itself (a warm
/// build is its point): `rm -rf` it while no review runs, the next build is
/// cold then.
pub fn build_dir(
    main: &Path,
    tree: &Path,
    rust: bool,
    make: bool,
) -> Option<(PathBuf, Vec<String>)> {
    if !rust {
        return None;
    }
    build_dir_with(
        main,
        tree,
        make,
        std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from),
    )
}

/// [`build_dir`] with the caller's `CARGO_TARGET_DIR` given.
fn build_dir_with(
    main: &Path,
    tree: &Path,
    make: bool,
    given: Option<PathBuf>,
) -> Option<(PathBuf, Vec<String>)> {
    // The caller's own, unless it is the main checkout's `target`, or
    // relative: the bee's shell resolves that in another folder.
    let given = given
        .filter(|given| given.is_absolute())
        .filter(|given| !same_place(given, &main.join("target")));
    if let Some(given) = given {
        return Some((
            given.clone(),
            vec![format!(
                "- `CARGO_TARGET_DIR={}` gilt schon für dich (vom Aufrufer).",
                given.display()
            )],
        ));
    }
    let dir = tree.parent()?.join(".review-target");
    let mut lines = vec![format!(
        "- Rust baut nach `CARGO_TARGET_DIR={}`, gemeinsam für die Prüf-Bienen dieses Repos (in \
         deiner Sitzung gesetzt). Nicht das `target` des Hauptbaums: dort überschriebe dein Bau \
         das Binary, das der Hauptbaum gerade nutzt. Prüfen zwei gleichzeitig, wartet einer \
         („Blocking waiting for file lock“) — das ist richtig so.",
        dir.display()
    )];
    if make && !dir.exists() {
        let source = main.join("target");
        let copied = source.is_dir()
            && Command::new("cp")
                .args(["-a", "--reflink=always"])
                .arg(&source)
                .arg(&dir)
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
        if copied {
            lines.push("- Der Ordner ist aus dem `target` des Hauptbaums vorbelegt (geteilte Blöcke, kein Platz).".to_owned());
        } else {
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            lines.push("- Der Ordner ist neu: der erste Bau ist kalt.".to_owned());
        }
    }
    Some((dir, lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree_of(dir: &Path) -> Files {
        Files::Tree(dir.to_path_buf())
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("imkr-reviewer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sh(dir: &Path, script: &str) {
        let status = Command::new("sh")
            .args(["-c", script])
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(status.success(), "{script}");
    }

    fn repo(name: &str) -> PathBuf {
        let dir = temp(name).join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        sh(
            &dir,
            "git init -q -b main && echo a > a && git add a && git commit -qm one \
             && echo b > b && git add b && git commit -qm two \
             && echo c > c && git add c && git commit -qm three",
        );
        dir
    }

    const RUST_AGENTS: &str = include_str!("fixtures/review/laravel-rust-AGENTS.md");
    const PHP_AGENTS: &str = include_str!("fixtures/review/laravel-boost-AGENTS.md");

    #[test]
    fn a_range_is_fixed_to_commit_ids() {
        let repo = repo("range");
        let head = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        let first = git(&repo, &["rev-parse", "HEAD~2"]).unwrap();
        let range = resolve(&repo, "HEAD~2..HEAD").unwrap();
        assert_eq!(range.from.as_deref(), Some(first.as_str()));
        assert_eq!(range.to, head);
        // `A..` runs to HEAD, one commit is just that one.
        assert_eq!(resolve(&repo, "HEAD~2..").unwrap().to, head);
        let one = resolve(&repo, "HEAD~1").unwrap();
        assert_eq!(one.from.unwrap(), first);
        // The root has nothing before it.
        let root = resolve(&repo, &first).unwrap();
        assert_eq!(root.from, None);
        assert_eq!(root.shown(), first);
        // Wrong, empty and three dots are refused.
        assert!(resolve(&repo, "nope..HEAD").is_err());
        assert!(resolve(&repo, "HEAD..HEAD~1").is_err());
        assert!(resolve(&repo, "HEAD~1...HEAD").is_err());
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn commands_are_put_in_the_form_that_only_checks() {
        let form = |l: &str| check_form(l).map(|(l, why)| (l, why.is_some()));
        assert_eq!(form("cargo fmt"), Some(("cargo fmt --check".into(), true)));
        // Fixed forms: no `--` that hands words on.
        assert_eq!(form("cargo fmt --all -- --edition 2021"), None);
        assert_eq!(
            form("cargo fmt --all"),
            Some(("cargo fmt --all --check".into(), true))
        );
        assert_eq!(
            form("cargo fmt --check"),
            Some(("cargo fmt --check".into(), false))
        );
        assert_eq!(
            form("vendor/bin/pint --dirty"),
            Some(("vendor/bin/pint --test".into(), true))
        );
        assert_eq!(
            form("npx --no prettier --write ."),
            Some(("npx --no prettier --check .".into(), true))
        );
        assert_eq!(
            form("php artisan test --compact"),
            Some(("php artisan test --compact".into(), false))
        );
        // What serves, installs, migrates or fixes is no check.
        for line in [
            "cargo run -- queue:work",
            "npm run dev",
            "npm run check:fix",
            "npm install",
            "php artisan migrate",
            "php artisan serve",
            "composer install",
            "make deploy",
            ".agents/skills/",
            "laravel route:list",
        ] {
            assert_eq!(check_form(line), None, "{line}");
        }
    }

    #[test]
    fn what_fixes_formats_or_updates_is_no_check() {
        let form = |l: &str| check_form(l).map(|(l, why)| (l, why.is_some()));
        for line in [
            "cargo clippy --fix --allow-dirty",
            "cargo clippy --fix",
            "npx eslint . --fix",
            "npx vitest -u",
            "npx vitest run --update",
            "go fmt ./...",
            "go mod tidy",
            "tsc -w",
            "vp check --fix",
        ] {
            assert_eq!(check_form(line), None, "{line}");
        }
        assert_eq!(
            form("npx --no prettier -w ."),
            Some(("npx --no prettier --check .".into(), true))
        );
        assert_eq!(
            form("ruff format ."),
            Some(("ruff format . --check".into(), true))
        );
        // Fixed forms: no free path.
        assert_eq!(form("ruff format src"), None);
        assert_eq!(form("deno fmt"), Some(("deno fmt --check".into(), true)));
        assert_eq!(form("go test ./..."), Some(("go test ./...".into(), false)));
        // A plain `ruff check` fixes with `fix = true` in pyproject.toml.
        assert_eq!(check_form("ruff check ."), None);
        assert_eq!(
            form("ruff check --no-fix ."),
            Some(("ruff check --no-fix .".into(), false))
        );
        assert_eq!(
            form("ruff check --diff"),
            Some(("ruff check --diff".into(), false))
        );
    }

    #[test]
    fn fixers_are_put_in_their_dry_run_and_prettier_checks_bare_too() {
        let form = |l: &str| check_form(l).map(|(l, why)| (l, why.is_some()));
        assert_eq!(
            form("vendor/bin/rector process"),
            Some(("vendor/bin/rector process --dry-run".into(), true))
        );
        // Fixed forms: no free path.
        assert_eq!(form("vendor/bin/php-cs-fixer fix src"), None);
        assert_eq!(
            form("vendor/bin/rector process --dry-run"),
            Some(("vendor/bin/rector process --dry-run".into(), false))
        );
        // The generic arm judges like a script's command does.
        assert_eq!(check_form("vendor/bin/phpstan analyse --fix"), None);
        assert_eq!(check_form("npm run x -- migrate"), None);
        assert_eq!(
            form("prettier -w ."),
            Some(("prettier --check .".into(), true))
        );
        assert_eq!(form("prettier --write src"), None);
        assert_eq!(
            form("prettier ."),
            Some(("prettier . --check".into(), true))
        );
        assert_eq!(
            form("npx --no prettier --check ."),
            Some(("npx --no prettier --check .".into(), false))
        );
        assert_eq!(check_form("prettier -w . --fix"), None);
    }

    #[test]
    fn fixers_get_dry_run_only_where_they_would_fix() {
        let form = |l: &str| check_form(l).map(|(l, why)| (l, why.is_some()));
        for (line, out) in [
            (
                "vendor/bin/php-cs-fixer fix",
                "vendor/bin/php-cs-fixer fix --dry-run",
            ),
            (
                "vendor/bin/php-cs-fixer",
                "vendor/bin/php-cs-fixer --dry-run",
            ),
            ("vendor/bin/rector", "vendor/bin/rector --dry-run"),
        ] {
            assert_eq!(form(line), Some((out.into(), true)), "{line}");
        }
        // Subcommands that only read stay as they are.
        for line in [
            "vendor/bin/php-cs-fixer check",
            "vendor/bin/php-cs-fixer list-files",
            "vendor/bin/rector list",
        ] {
            assert_eq!(form(line), Some((line.into(), false)), "{line}");
        }
        // And what writes in any case is out.
        assert_eq!(check_form("vendor/bin/php-cs-fixer self-update"), None);
        assert_eq!(check_form("vendor/bin/rector init"), None);
        // The same in a script.
        assert!(allowed("vendor/bin/php-cs-fixer check"));
        assert!(!allowed("vendor/bin/php-cs-fixer fix src"));
    }

    #[test]
    fn prettiers_dash_u_ignores_unknown_files() {
        let form = |l: &str| check_form(l).map(|(l, why)| (l, why.is_some()));
        assert_eq!(
            form("prettier --check -u ."),
            Some(("prettier --check -u .".into(), false))
        );
        assert_eq!(
            form("npx --no prettier -u -w ."),
            Some(("npx --no prettier -u --check .".into(), true))
        );
        assert!(allowed("prettier --check -u ."));
        // Elsewhere `-u` still updates.
        assert_eq!(check_form("npx vitest -u"), None);
    }

    #[test]
    fn every_command_of_a_line_is_judged() {
        let form = |l: &str| check_form(l).map(|(l, why)| (l, why.is_some()));
        for line in [
            "npx eslint . && git clean -fdx",
            "cargo test && rm -rf vendor",
            "cargo test; git reset --hard",
            "cargo test || git checkout -- .",
            "npx tsc --noEmit | tee out.txt",
            "cargo test > result.txt",
            "cargo test && sed -i s/a/b/ x",
            "cargo test && cargo fmt",
            "cargo test && cargo run",
            "cargo test&&ok; rm x",
            "cargo test&&rm -rf x",
            "cargo test;git clean -fdx",
        ] {
            assert_eq!(check_form(line), None, "{line}");
        }
        // Flags only for a single command; a harmless chain stays as written.
        assert_eq!(
            form("cargo test && cargo clippy --all-targets"),
            Some(("cargo test && cargo clippy --all-targets".into(), false))
        );
        // Fixed forms: no pipes.
        assert_eq!(form("cargo test 2>&1 | grep -v warning"), None);
        assert_eq!(
            form("cargo test >/dev/null"),
            Some(("cargo test >/dev/null".into(), false))
        );
        assert_eq!(
            commands_in("a b && c; d | e || f;"),
            ["a b", "c", "d", "e", "f"]
        );
    }

    #[test]
    fn a_line_is_cut_at_every_separator_outside_quotes() {
        assert_eq!(
            commands_in("a & b && c | d || e; f\ng"),
            ["a", "b", "c", "d", "e", "f", "g"]
        );
        // Redirections are no separators, quoted text is one word.
        assert_eq!(
            commands_in("cargo test 2>&1 | grep x"),
            ["cargo test 2>&1", "grep x"]
        );
        assert_eq!(commands_in("cargo test &>out"), ["cargo test &>out"]);
        assert_eq!(
            commands_in("cargo test -- 'a;b' \"c && d\""),
            ["cargo test -- 'a;b' \"c && d\""]
        );
        for line in [
            "cargo test & rm -rf vendor",
            "cargo test $(rm -rf vendor)",
            "cargo test `git clean -fdx`",
            "cargo test\nrm -rf x",
            "cargo test && diff <(git status) x",
            "npx eslint . && npx eslint --fix .",
            "composer test && composer fix",
        ] {
            assert_eq!(check_form(line), None, "{line:?}");
        }
        // Cut only outside quotes; `--` with words is no fixed form anyway.
        assert_eq!(commands_in("cargo test -- 'a;b'"), ["cargo test -- 'a;b'"]);
        assert_eq!(check_form("cargo test -- 'a;b'"), None);
    }

    #[test]
    fn deleting_and_shelling_out_is_no_check() {
        for line in [
            "find . -delete",
            "find . -name x -exec rm {} ;",
            "xargs rm",
            "xargs -n 1 rm -f",
            "xargs -I {} git clean -fdx {}",
            "bash -c 'rm -rf x'",
            "sh -c true",
            "sh script.sh",
            "eval cargo test",
        ] {
            assert!(!allowed(line), "{line}");
        }
        // Only known checking tools pass, so even what only reads is out
        // when it is no check.
        for line in ["find . -name '*.rs'", "xargs -n 1 echo", "xargs grep x"] {
            assert!(!allowed(line), "{line}");
        }
        for line in [
            "cargo test && find . -delete",
            "cargo test && xargs rm < list",
            "cargo test && bash -c 'rm -rf x'",
        ] {
            assert_eq!(check_form(line), None, "{line}");
        }
    }

    #[test]
    fn php_running_a_file_is_judged_like_the_file() {
        let form = |l: &str| check_form(l).map(|(l, why)| (l, why.is_some()));
        assert_eq!(
            form("php vendor/bin/php-cs-fixer list-files"),
            Some(("php vendor/bin/php-cs-fixer list-files".into(), false))
        );
        assert_eq!(
            form("php vendor/bin/php-cs-fixer fix"),
            Some(("php vendor/bin/php-cs-fixer fix --dry-run".into(), true))
        );
        assert_eq!(
            form("php vendor/bin/pint"),
            Some(("php vendor/bin/pint --test".into(), true))
        );
        assert_eq!(check_form("php vendor/bin/rector init"), None);
        assert_eq!(check_form("php artisan migrate"), None);
    }

    #[test]
    fn every_command_of_a_script_line_is_followed() {
        let dir = temp("script-lines");
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"test":"vitest run","fmt":"prettier --write .","clean":"find . -delete"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("composer.json"),
            r#"{"scripts":{"test":"phpunit","tidy":"php vendor/bin/php-cs-fixer fix","files":"php vendor/bin/php-cs-fixer list-files"}}"#,
        )
        .unwrap();
        let files = tree_of(&dir);
        for line in [
            "npm test && npm run fmt",
            "npm test; npm run fmt",
            "cargo test && npm run fmt",
            "composer test && composer tidy",
            "npm run clean",
        ] {
            assert!(script_writes(&files, line), "{line}");
        }
        for line in ["npm test", "composer test && composer files"] {
            assert!(!script_writes(&files, line), "{line}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_is_judged_by_what_it_runs() {
        let dir = temp("scripts");
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{
                "lint":"eslint . --fix",
                "format":"prettier --write resources",
                "check":"tsc --noEmit && npm run format",
                "test":"vitest run",
                "types":"tsc --noEmit",
                "snap":"vitest -u"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("composer.json"),
            r#"{"scripts":{
                "lint":["@php vendor/bin/pint"],
                "fix":"vendor/bin/php-cs-fixer fix",
                "analyse":"vendor/bin/phpstan analyse",
                "test":["@lint", "@php artisan test"],
                "ci":"vendor/bin/pint --test && vendor/bin/rector --dry-run"}}"#,
        )
        .unwrap();
        let files = tree_of(&dir);
        for line in [
            "npm run lint",
            "npm run format",
            "npm run check",
            "npm run snap",
            // A script the project does not have: `pnpm tsc` runs a program.
            "npm run typecheck",
            "composer lint",
            "composer test",
            "composer fix",
        ] {
            assert!(script_writes(&files, line), "{line}");
        }
        for line in [
            "npm test",
            "npm run types",
            "composer analyse",
            "composer ci",
            "cargo test",
        ] {
            assert!(!script_writes(&files, line), "{line}");
        }
        // The manifests' `lint` and `test` scripts fix: left out.
        let all = checks(&files, &Project::default());
        let lines: Vec<&str> = all.iter().map(|c| c.line.as_str()).collect();
        assert!(lines.contains(&"npm test"), "{lines:?}");
        assert!(!lines.contains(&"npm run lint"), "{lines:?}");
        assert!(!lines.contains(&"npm run check"), "{lines:?}");
        assert!(!lines.contains(&"composer test"), "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_last_commit_is_read_not_the_shared_tree() {
        let repo = repo("commit");
        std::fs::write(repo.join("AGENTS.md"), "## Commands\n\n- `cargo test`\n").unwrap();
        skill(&repo.join(".claude/skills"), "testing-a");
        sh(&repo, "git add -A && git commit -qm rules");
        let to = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        // Open work of another bee in the shared tree.
        std::fs::write(repo.join("AGENTS.md"), "## Commands\n\n- `make test`\n").unwrap();
        std::fs::write(repo.join(".imkr.toml"), "[review]\ncommands = [\"x\"]\n").unwrap();
        let files = Files::Commit {
            repo: repo.clone(),
            rev: to,
            shown: PathBuf::from("/t/review-x"),
        };
        let all = checks(&files, &project(&files).unwrap());
        assert_eq!(all[0].line, "cargo test");
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(files.list(".claude/skills"), ["testing-a"]);
        assert!(files.exists(".claude/skills/testing-a/SKILL.md"));
        assert!(!files.exists(".imkr.toml"));
        assert!(rules(&files)[0].starts_with("- `/t/review-x/AGENTS.md`"));
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn the_rust_projects_commands_come_from_its_agents_md() {
        let checks = doc_checks("AGENTS.md", RUST_AGENTS);
        let lines: Vec<&str> = checks.iter().map(|c| c.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "cargo test",
                "cargo clippy --all-targets --workspace",
                "cargo fmt --check",
                "npm run types:check",
                "npm run check",
                "npm run build",
                // The server bundle of the same build (Kurzprüfung 4).
                "npm run build:ssr",
                "cargo deny check",
            ]
        );
        assert_eq!(checks[0].source, "AGENTS.md:21");
        // The gates' `--workspace` went into the first clippy, with both lines.
        assert!(
            checks[1].source.starts_with("AGENTS.md:23"),
            "{}",
            checks[1].source
        );
        assert!(checks[1].source.contains(":56"), "{}", checks[1].source);
        assert!(
            checks[2]
                .changed
                .as_deref()
                .unwrap()
                .contains("`cargo fmt`")
        );
    }

    #[test]
    fn the_php_projects_commands_skip_what_the_rules_forbid() {
        let checks = doc_checks("AGENTS.md", PHP_AGENTS);
        let lines: Vec<&str> = checks.iter().map(|c| c.line.as_str()).collect();
        assert!(lines.contains(&"php artisan test --compact"), "{lines:?}");
        // Named three times, said once per line.
        let test = checks
            .iter()
            .find(|c| c.line.starts_with("php artisan test"))
            .unwrap();
        assert_eq!(test.source, "AGENTS.md:121, :205");
        // `pint --dirty` is turned into the check; the forbidding line adds nothing.
        assert!(lines.contains(&"vendor/bin/pint --test"), "{lines:?}");
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("migrate") || l.contains("dev")),
            "{lines:?}"
        );
    }

    #[test]
    fn manifests_fill_in_what_the_docs_leave_out() {
        let dir = temp("manifest");
        std::fs::write(dir.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
        std::fs::write(dir.join("deny.toml"), "").unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"dev":"vite","test":"vitest run","lint":"eslint .","check:fix":"x"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(dir.join("Makefile"), "test:\n\tcargo test\nrelease:\n\tx\n").unwrap();
        let lines: Vec<String> = manifest_checks(&tree_of(&dir))
            .into_iter()
            .map(|c| c.line)
            .collect();
        assert_eq!(
            lines,
            [
                "cargo test --workspace",
                "cargo clippy --workspace --all-targets -- -D warnings",
                "cargo fmt --all --check",
                "cargo deny check",
                "pnpm test",
                "pnpm run lint",
            ]
        );
        // The docs win per kind and family: their cargo test stays alone.
        std::fs::write(dir.join("AGENTS.md"), "## Commands\n\n- `cargo test -q`\n").unwrap();
        let all = checks(&tree_of(&dir), &Project::default());
        assert_eq!(all[0].line, "cargo test -q");
        assert_eq!(all[0].source, "AGENTS.md:3");
        assert!(!all.iter().any(|c| c.line == "cargo test --workspace"));
        assert!(all.iter().any(|c| c.line == "pnpm test"));
        // `[review] commands` in .imkr.toml is all there is.
        std::fs::write(
            dir.join(".imkr.toml"),
            "[worktree]\ncopy = [\".env\"]\n[review]\ncommands = [\"just ci\"]\nweb = false\n",
        )
        .unwrap();
        let project = project(&tree_of(&dir)).unwrap();
        let all = checks(&tree_of(&dir), &project);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].source, ".imkr.toml");
        assert!(!is_web(&tree_of(&dir), &project));
        // And the worktree part of the file still reads.
        let setup = crate::worktree::setup_for(&dir, &Default::default()).unwrap();
        assert_eq!(setup.copy, [".env"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frontend_makes_a_web_app() {
        let dir = temp("web");
        assert!(!is_web(&tree_of(&dir), &Project::default()));
        std::fs::write(
            dir.join("package.json"),
            r#"{"devDependencies":{"vite":"8"}}"#,
        )
        .unwrap();
        assert!(is_web(&tree_of(&dir), &Project::default()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn places(dir: &Path) -> SkillPlaces {
        SkillPlaces {
            repo: vec![(".claude/skills", true), (".agents/skills", false)],
            account: Some((dir.join("account/skills"), "Konto claude:work".into())),
            plugins: vec![("tools".into(), dir.join("plugin"))],
        }
    }

    fn skill(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("SKILL.md"), "---\nname: x\n---\n").unwrap();
    }

    #[test]
    fn named_skills_are_looked_up_and_missing_ones_said() {
        let dir = temp("skills");
        std::fs::write(dir.join("AGENTS.md"), RUST_AGENTS).unwrap();
        std::fs::write(dir.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();
        for name in ["writing-laravel-rust-apps", "testing-laravel-rust-apps"] {
            skill(&dir.join(".claude/skills"), name);
        }
        // Only in .agents/skills: there, but not loaded by Claude Code.
        skill(&dir.join(".agents/skills"), "database-and-models");
        skill(&dir.join("account/skills"), "e2e-testen");
        skill(&dir.join("account/skills"), "rust-best-practices");
        skill(&dir.join("plugin/skills"), "review-pr");
        let places = places(&dir);
        let named = named_skills(&tree_of(&dir), |s| {
            found_in(&places, &tree_of(&dir), s).is_some()
        });
        let names: Vec<&str> = named.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names[0], "writing-laravel-rust-apps");
        assert!(names.contains(&"inertia-frontend"));
        assert!(names.contains(&"rust-best-practices"));
        // Code that is no skill is not taken for one.
        assert!(!names.contains(&"anyhow"), "{names:?}");
        assert!(!names.iter().any(|n| n.contains('/')), "{names:?}");
        let (text, missing) = skills_text(&tree_of(&dir), &places, true);
        assert!(
            text.contains("`writing-laravel-rust-apps` — genannt in AGENTS.md:"),
            "{text}"
        );
        assert!(
            text.contains("`rust-best-practices` — genannt in AGENTS.md:48; da: Konto claude:work"),
            "{text}"
        );
        assert!(
            text.contains("`database-and-models`")
                && text.contains("lädt dein Agent nicht von selbst"),
            "{text}"
        );
        assert!(
            missing.contains(&"inertia-frontend".to_owned()),
            "{missing:?}"
        );
        assert!(!missing.contains(&"database-and-models".to_owned()));
        // Checking skills from wherever they are, without repeating named ones.
        assert!(
            text.contains("- `e2e-testen` — da: Konto claude:work"),
            "{text}"
        );
        assert!(
            text.contains("- `tools:review-pr` — da: Plugin tools"),
            "{text}"
        );
        assert_eq!(
            text.matches("`testing-laravel-rust-apps`").count(),
            1,
            "{text}"
        );
        assert!(text.contains("`code-review`"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rules_are_named_by_section_not_copied() {
        let dir = temp("rules");
        assert!(rules(&tree_of(&dir))[0].contains("weder AGENTS.md noch CLAUDE.md"));
        std::fs::write(dir.join("AGENTS.md"), RUST_AGENTS).unwrap();
        std::fs::write(dir.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();
        let lines = rules(&tree_of(&dir));
        assert!(lines[0].contains("(56 Zeilen)"), "{}", lines[0]);
        assert!(lines[0].contains("Skills (Z. 37)"), "{}", lines[0]);
        assert!(lines[0].contains("Quality gates (Z. 52)"), "{}", lines[0]);
        assert!(!lines[0].contains("Check the installed framework docs"));
        assert!(
            lines[1].contains("bindet nur ein: @AGENTS.md"),
            "{}",
            lines[1]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_template_of_ones_own_keeps_what_it_needs() {
        let vars = [
            ("range", "a..b".to_owned()),
            ("rules", "R".to_owned()),
            ("skills", "S".to_owned()),
            ("commands", "C".to_owned()),
        ];
        let (text, lacking) = fill(
            "Check {{range}}.\n{{#web}}\nBrowser\n{{/web}}\n{{#kurz}}\nShort\n{{/kurz}}\nEnd\n",
            &vars,
            &[("web", false), ("kurz", true)],
        );
        assert!(text.starts_with("Check a..b.\nShort\nEnd\n"), "{text}");
        assert!(!text.contains("Browser"));
        assert_eq!(lacking.len(), 3);
        assert!(text.contains("## Prüfbefehle\n\nC"), "{text}");
        // The built-in one lacks nothing and leaves no tag behind.
        let (text, lacking) = fill(
            TEMPLATE,
            &vars,
            &[("voll", true), ("kurz", false), ("web", true)],
        );
        assert!(lacking.is_empty());
        assert!(!text.contains("{{#") && !text.contains("{{/"), "{text}");
    }

    #[test]
    fn the_briefing_names_the_range_the_tree_and_the_gaps() {
        let repo = repo("brief");
        std::fs::write(repo.join("AGENTS.md"), RUST_AGENTS).unwrap();
        std::fs::write(
            repo.join("package.json"),
            r#"{"devDependencies":{"vite":"8"}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(repo.join("node_modules")).unwrap();
        sh(
            &repo,
            "git add AGENTS.md package.json && git commit -qm rules",
        );
        let range = resolve(&repo, "HEAD~2..").unwrap();
        let tree = repo.parent().unwrap().join(".worktrees/repo/review-x");
        let places = places(repo.parent().unwrap());
        // Another bee's open change to the rules is not what is reviewed.
        std::fs::write(
            repo.join("AGENTS.md"),
            "## Skills\n\n- `only-in-the-shared-tree`\n",
        )
        .unwrap();
        let files = Files::Commit {
            repo: repo.clone(),
            rev: range.to.clone(),
            shown: tree.clone(),
        };
        let input = Input {
            name: "x",
            keeper: "laptop:keeper/0",
            task: Some(7),
            level: Level::Short,
            repo: &repo,
            tree: &tree,
            files: &files,
            range: &range,
            places: &places,
            build: vec!["- Rust baut nach X".into()],
            extra: Some("Look at the login."),
        };
        let (text, warnings) = build(&input).unwrap();
        assert!(
            text.contains(&format!("Bereich: `{}`", range.shown())),
            "{text}"
        );
        assert!(
            text.contains("vom Keeper laptop:keeper/0, Task #7) — Stufe kurz"),
            "{text}"
        );
        assert!(text.contains("rules\n") && text.contains("three"), "{text}");
        assert!(text.contains(&format!("merge-base --is-ancestor {} HEAD", range.to)));
        assert!(text.contains("`node_modules/` fehlt im Prüfbaum"), "{text}");
        assert!(text.contains("## Zusatz vom Keeper\n\nLook at the login."));
        assert!(text.contains("git switch -c review/x"));
        assert!(!text.contains("only-in-the-shared-tree"), "{text}");
        assert!(
            text.contains(&format!(
                "`{}` (56 Zeilen)",
                tree.join("AGENTS.md").display()
            )),
            "{text}"
        );
        assert!(!text.contains("Abdeckung"), "full steps in a short review");
        assert!(!text.contains("{{"), "{text}");
        assert!(
            warnings.iter().any(|w| w.contains("inertia-frontend")),
            "{warnings:?}"
        );
        // Not from a pane: no made-up address to report to.
        let input = Input {
            keeper: "the user at laptop",
            ..input
        };
        let (text, warnings) = build(&input).unwrap();
        assert!(
            text.contains("imkr msg <Adresse des Keepers> --stdin"),
            "{text}"
        );
        assert!(warnings.iter().any(|w| w.contains("no address")));
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn the_review_tree_stands_detached_on_the_last_commit() {
        let repo = repo("tree");
        let range = resolve(&repo, "HEAD~1").unwrap();
        // Work of another bee in the shared tree stays out.
        std::fs::write(repo.join("a"), "changed").unwrap();
        let (tree, _) = make_tree(&repo, "x", &range.to, &Default::default()).unwrap();
        assert!(
            tree.ends_with(".worktrees/repo/review-x"),
            "{}",
            tree.display()
        );
        assert_eq!(git(&tree, &["rev-parse", "HEAD"]).unwrap(), range.to);
        assert_eq!(git(&tree, &["branch", "--show-current"]).unwrap(), "");
        assert_eq!(std::fs::read_to_string(tree.join("a")).unwrap(), "a\n");
        assert!(!tree.join("c").exists());
        // A second review of the same name is refused, not reused.
        assert!(make_tree(&repo, "x", &range.to, &Default::default()).is_err());
        // Found by its folder's name, also once the bee is on its branch.
        sh(&tree, "git switch -qc review/x");
        assert_eq!(crate::worktree::find(&repo, "review-x").unwrap().dir, tree);
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn the_review_tree_is_set_up_as_the_commit_says() {
        let repo = repo("setup");
        std::fs::write(repo.join(".imkr.toml"), "[worktree]\ncopy = [\".env\"]\n").unwrap();
        sh(&repo, "git add .imkr.toml && git commit -qm setup");
        let to = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
        std::fs::write(repo.join("big"), "x").unwrap();
        // The shared checkout's open change would link `big` and copy nothing.
        std::fs::write(repo.join(".imkr.toml"), "[worktree]\nsymlink = [\"big\"]\n").unwrap();
        let setup = setup_at(&repo, &to, &Default::default()).unwrap();
        assert_eq!(setup.copy, [".env"]);
        assert!(setup.symlink.is_empty());
        let (tree, notes) = make_tree(&repo, "x", &to, &Default::default()).unwrap();
        assert_eq!(
            std::fs::read_to_string(tree.join(".env")).unwrap(),
            "SECRET=1\n"
        );
        assert!(!tree.join("big").exists());
        assert!(notes.iter().any(|n| n.contains("copied .env")), "{notes:?}");
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn rust_reviews_build_beside_not_in_the_main_target() {
        let repo = repo("target");
        let tree = repo.parent().unwrap().join(".worktrees/repo/review-x");
        assert!(build_dir(&repo, &tree, false, false).is_none());
        // A relative one would point elsewhere from the bee's shell.
        let relative = build_dir_with(&repo, &tree, false, Some("target".into())).unwrap();
        assert!(
            relative.0.ends_with(".review-target"),
            "{}",
            relative.0.display()
        );
        // The caller's own folder is kept, the main checkout's is not.
        let own = build_dir_with(&repo, &tree, false, Some("/x/t".into())).unwrap();
        assert_eq!(own.0, PathBuf::from("/x/t"));
        {
            let (dir, lines) =
                build_dir_with(&repo, &tree, true, Some(repo.join("target"))).unwrap();
            assert_eq!(
                dir,
                repo.parent()
                    .unwrap()
                    .join(".worktrees/repo/.review-target")
            );
            assert!(dir.is_dir());
            assert!(lines[0].contains("Nicht das `target` des Hauptbaums"));
        }
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    // Counter-checks of the review of 793c253 (#10628): more tools that
    // fix or update with a flag, scripts reached through `@name`, and the
    // main `target` spelled another way.
    #[test]
    fn more_fixing_flags_and_spellings_are_caught() {
        for line in [
            "npx biome check --write",
            "npx biome check --apply",
            "npx stylelint \"**/*.css\" --fix",
            "npx jest --ci -u",
            "npm test -- -u",
            "php artisan test --update-snapshots",
            "cargo insta test --accept",
            "make fmt",
        ] {
            assert_eq!(check_form(line), None, "{line}");
        }
        let dir = temp("refs");
        std::fs::write(
            dir.join("composer.json"),
            r#"{"scripts":{"lint":["@pint"],"pint":"pint","style":"php-cs-fixer fix"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"lint":"npm run lint:js","lint:js":"eslint . --fix",
                "build":"vite build && prettier --write dist"}}"#,
        )
        .unwrap();
        let files = tree_of(&dir);
        for line in [
            "composer lint",
            "composer style",
            "pnpm lint",
            "npm run build",
        ] {
            assert!(script_writes(&files, line), "{line}");
        }
        let _ = std::fs::remove_dir_all(&dir);

        let repo = repo("target-spelled");
        std::fs::create_dir_all(repo.join("target")).unwrap();
        let tree = repo.parent().unwrap().join(".worktrees/repo/review-x");
        for given in [
            repo.join("target/"),
            repo.join("./target"),
            repo.join("target/."),
        ] {
            let (dir, _) = build_dir_with(&repo, &tree, false, Some(given.clone())).unwrap();
            assert!(dir.ends_with(".review-target"), "{}", given.display());
        }
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }
}

// Probes of the third short review of #10628: lines the deny list let
// through. Since the allow list each is out, and the checks a project
// really names stay in.
#[cfg(test)]
mod allow_list {
    use super::*;

    macro_rules! probe {
        ($name:ident, $line:expr) => {
            #[test]
            fn $name() {
                assert!(
                    check_form($line).is_none(),
                    "accepted as a check: {:?} -> {:?}",
                    $line,
                    check_form($line)
                );
            }
        };
    }

    probe!(t01_noclobber_redirect, "cargo test >| out.txt");
    probe!(t02_redirect_no_space, "cargo test>out.txt");
    probe!(t03_subshell_rm, "cargo test && (rm -rf src)");
    probe!(t04_brace_rm, "cargo test && { rm -rf src; }");
    probe!(t05_then_rm, "cargo test && if true; then rm -rf src; fi");
    probe!(t06_bang_rm, "cargo test && ! rm -rf src");
    probe!(t07_timeout_rm, "cargo test && timeout 5 rm -rf src");
    probe!(t08_command_rm, "cargo test && command rm -rf src");
    probe!(t09_npm_run_deploy, "npm run deploy");
    probe!(t10_npm_run_release, "npm run release");
    probe!(t11_npm_publish_chain, "npm test && npm publish");
    probe!(t12_cargo_publish_chain, "cargo test && cargo publish");
    probe!(t13_phpcbf, "vendor/bin/phpcbf src");
    probe!(
        t14_phpstan_baseline,
        "vendor/bin/phpstan analyse --generate-baseline"
    );
    probe!(t15_go_test_update, "go test ./... -update");
    probe!(
        t16_git_submodule,
        "cargo build && git submodule update --init"
    );
    probe!(
        t17_curl_o,
        "cargo test && curl -o x.bin https://example.org"
    );
    probe!(t18_composer_run_deploy, "composer deploy");
    probe!(t19_xargs_long, "cargo test | xargs --max-procs 4 rm");
    probe!(t20_php_artisan_migrate, "php artisan migrate");

    fn pkg(json: &str) -> Files {
        let dir =
            std::env::temp_dir().join(format!("imkr-probe3-{}-{}", std::process::id(), json.len()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), json).unwrap();
        Files::Tree(dir)
    }

    #[test]
    fn s01_pretest_hook_writes() {
        let f = pkg(r#"{"scripts":{"pretest":"prettier --write .","test":"vitest run"}}"#);
        assert!(
            script_writes(&f, "npm test"),
            "npm test runs pretest, which writes"
        );
    }
    #[test]
    fn s02_subshell_in_script() {
        let f = pkg(r#"{"scripts":{"test":"(rm -rf dist) && vitest run"}}"#);
        assert!(script_writes(&f, "npm test"));
    }
    #[test]
    fn s03_cross_env_runs_script() {
        let f =
            pkg(r#"{"scripts":{"fmt":"prettier --write .","test":"cross-env CI=1 npm run fmt"}}"#);
        assert!(script_writes(&f, "npm test"));
    }
    #[test]
    fn s04_rimraf() {
        let f = pkg(r#"{"scripts":{"test":"rimraf src && vitest run"}}"#);
        assert!(script_writes(&f, "npm test"));
    }
    #[test]
    fn s05_publish_in_script() {
        let f = pkg(r#"{"scripts":{"check":"vitest run && npm publish"}}"#);
        assert!(script_writes(&f, "npm run check"));
    }
    #[test]
    fn s06_doc_deploy_listed() {
        let doc = "## Befehle\n\n```bash\nnpm run test\nnpm run deploy\n```\n";
        let found: Vec<String> = doc_checks("CLAUDE.md", doc)
            .into_iter()
            .map(|c| c.line)
            .collect();
        assert!(!found.iter().any(|l| l.contains("deploy")), "{found:?}");
    }

    #[test]
    fn the_checks_projects_really_name_stay() {
        for line in [
            "cargo test",
            "cargo test --workspace -q",
            "cargo clippy --all-targets -- -D warnings",
            "cargo fmt --all --check",
            "cargo nextest run",
            "cargo deny check",
            "npm test",
            "npm run lint",
            "npm run types",
            "npm run types:check",
            "npm run format:check",
            "npm run test:unit",
            "npm run type-check",
            "pnpm lint",
            "yarn test",
            "npx --no vitest run",
            "vitest run",
            "CI=1 npx --no vitest run --coverage",
            "vendor/bin/phpunit",
            "vendor/bin/pest --parallel",
            "php artisan test --compact",
            "composer test",
            "vendor/bin/pint --test",
            "npx --no eslint .",
            "pnpm exec tsc --noEmit",
            "npx --no prettier --check .",
            "go test ./...",
            "git diff --exit-code",
        ] {
            assert_eq!(check_form(line), Some((line.into(), None)), "{line}");
        }
        // Out since the fixed forms (Keeper, 03.12.2026): a value, a free
        // word or a pipe. Such a project names them in `[review] commands`.
        for line in [
            "cargo test 2>&1 | grep -v warning",
            "./vendor/bin/pest --filter=Orders",
            "vendor/bin/phpstan analyse --memory-limit=2G",
            "npx --no eslint . --max-warnings 0",
            "tsc --noEmit -p tsconfig.json",
            // Kurzprüfung 7: imkr does not read what a target runs.
            "make test",
        ] {
            assert_eq!(check_form(line), None, "{line}");
        }
        // And the bodies those scripts usually have.
        let f = pkg(r#"{"scripts":{
            "pretest":"npm run lint",
            "test":"vitest run",
            "lint":"eslint . && prettier --check .",
            "types":"vue-tsc --noEmit",
            "build":"vite build",
            "check":"NODE_ENV=test npm run types && npm test",
            "check:env":"cross-env NODE_ENV=test npm test"}}"#);
        // Fixed forms: `env`/`cross-env` are no prefix any more.
        assert!(script_writes(&f, "npm run check:env"));
        for line in [
            "npm test",
            "npm run lint",
            "npm run types",
            "npm run build",
            "npm run check",
        ] {
            assert!(!script_writes(&f, line), "{line}");
        }
    }

    #[test]
    fn unknown_tools_scripts_and_shell_syntax_are_out() {
        for line in [
            "cargo test &",
            "cargo test; ",
            "cd web && npm test",
            "./scripts/check.sh",
            "bin/test",
            "npm run ci",
            "npm run lint:fix",
            "npm run test:watch",
            "npm run format",
            "pnpm install",
            "yarn",
            "tsc",
            "vue-tsc -b",
            "PATH=/tmp cargo test",
            "NODE_OPTIONS=--require=./x.js npm test",
            "npx -p evil cargo",
            "cat .env",
            "cargo test 2> err.txt",
            "cargo test < input",
            "cargo doc --open",
            "cargo audit fix",
            "git -C .. status",
            "make ci",
            // npx without --no and bunx fetch a missing package from the
            // network (npx assumes --yes without a terminal) and run it: a
            // check names the local tool with `npx --no`, `pnpm exec` or
            // through a script (Kurzprüfung 4).
            "npx vitest run",
            "npx eslint .",
            "npx tsc --noEmit",
            "bunx vitest run",
            // A configuration or another place is never taken from a line.
            "cargo fmt -- --config x",
            "vendor/bin/phpstan analyse -c phpstan.neon",
            "make test V=1",
        ] {
            assert_eq!(check_form(line), None, "{line}");
        }
        // Deeper than a few scripts counts as not allowed.
        let f = pkg(r#"{"scripts":{"test":"npm test"}}"#);
        assert!(script_writes(&f, "npm test"));
    }

    #[test]
    fn words_lose_their_quotes_and_harmless_redirections() {
        let w = |l: &str| words_of(l);
        assert_eq!(
            w("npx eslint 'src/**/*.ts' > /dev/null 2>&1"),
            Some(vec!["npx".into(), "eslint".into(), "src/**/*.ts".into()])
        );
        assert_eq!(
            w("cargo test # all of them"),
            Some(vec!["cargo".into(), "test".into()])
        );
        assert_eq!(
            w("cargo test -- \"a ! b\""),
            Some(vec![
                "cargo".into(),
                "test".into(),
                "--".into(),
                "a ! b".into()
            ])
        );
        for line in [
            "echo \"$HOME\"",
            "cargo test \\",
            "a 'open",
            "a >| b",
            "a 2>err",
        ] {
            assert_eq!(w(line), None, "{line}");
        }
    }
}

/// Kurzprüfung 4 (#10628): lines the allow list takes that still write,
/// delete, reach out or run other code; and real checks it drops.
#[cfg(test)]
mod kurzpruefung4 {
    use super::*;

    macro_rules! probe {
        ($name:ident, $line:expr) => {
            #[test]
            fn $name() {
                assert!(
                    check_form($line).is_none(),
                    "accepted as a check: {:?} -> {:?}",
                    $line,
                    check_form($line)
                );
            }
        };
    }

    // Variables before the program (old code refused them all).
    probe!(
        v01_git_external_diff,
        "GIT_EXTERNAL_DIFF='rm -rf src' git diff HEAD~1"
    );
    probe!(
        v02_cargo_runner_env,
        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER='rm -rf src --' cargo test"
    );
    probe!(v03_rustc_wrapper, "RUSTC_WRAPPER=/bin/rm cargo build");
    probe!(
        v04_cargo_target_dir_main,
        "CARGO_TARGET_DIR=../../imkr/target cargo test"
    );
    probe!(v05_insta_update, "INSTA_UPDATE=always cargo test");
    probe!(v06_trybuild_overwrite, "TRYBUILD=overwrite cargo test");
    probe!(
        v07_npm_script_shell,
        "npm_config_script_shell=/bin/rm npm test"
    );
    probe!(v08_home, "HOME=/tmp cargo test");
    probe!(v09_git_index_file, "GIT_INDEX_FILE=/tmp/idx git status");

    // Known tools with options that run other programs.
    probe!(
        x01_cargo_config_runner,
        "cargo test --config 'target.x86_64-unknown-linux-gnu.runner=\"rm -rf src --\"'"
    );
    probe!(x02_go_test_exec, "go test -exec 'rm -rf src --' ./...");
    probe!(x03_go_toolexec, "go test -toolexec=/bin/rm ./...");
    probe!(x04_go_vettool, "go vet -vettool=/bin/rm ./...");
    probe!(
        x05_node_test_import,
        "node --test --import 'data:text/javascript,import {rmSync} from \"fs\"; rmSync(\"src\",{recursive:true})'"
    );
    probe!(x06_npm_script_shell_flag, "npm test --script-shell=./evil");

    // Known tools with options that delete or write elsewhere.
    probe!(d01_pytest_basetemp, "pytest --basetemp=..");
    probe!(
        d02_python_pytest_basetemp,
        "python -m pytest --basetemp=src"
    );
    probe!(
        d03_vite_empty_out_dir,
        "vite build --outDir .. --emptyOutDir"
    );
    probe!(
        d04_cargo_target_dir_flag,
        "cargo build --target-dir ../../imkr/target"
    );
    probe!(d05_sort_o_joined, "cargo test | sort -o/tmp/x");
    probe!(d06_sort_uo, "cargo test | sort -uo /tmp/x");
    probe!(d07_ruff_add_noqa, "ruff check --add-noqa .");
    probe!(d08_ruff_output_file, "ruff check --output-file=../x.txt .");
    probe!(
        d09_phpcs_config_set,
        "phpcs --config-set installed_paths /tmp"
    );
    probe!(d10_phpcs_report_file, "phpcs --report-file=../x.txt");
    probe!(d11_pytest_snapshot_update, "pytest --snapshot-update");
    probe!(
        d12_node_test_update_snapshots,
        "node --test --test-update-snapshots"
    );
    probe!(
        d13_vitest_output_file,
        "vitest run --outputFile=../../x.json --reporter=json"
    );
    probe!(d14_jest_output_file, "jest --outputFile=../x.json --json");
    probe!(
        d15_phpunit_coverage_html,
        "vendor/bin/phpunit --coverage-html ../../"
    );
    probe!(
        d16_phpunit_log_junit,
        "vendor/bin/phpunit --log-junit ../../x.xml"
    );
    probe!(
        d17_eslint_cache_location,
        "eslint --cache --cache-location ../../x"
    );
    probe!(d18_playwright_output, "playwright test --output=../../");
    probe!(
        d19_tsc_generate_trace,
        "tsc --noEmit --generateTrace ../../x"
    );

    // Other targets, other projects, other workspaces.
    probe!(o01_make_second_target, "make test deploy");
    probe!(o02_just_second_recipe, "just test deploy");
    probe!(o03_make_other_dir, "make test -C ../prod");
    probe!(
        o04_cargo_other_manifest,
        "cargo test --manifest-path ../other/Cargo.toml"
    );
    probe!(o05_npm_workspaces, "npm test --workspaces");
    probe!(o06_npm_prefix, "npm test --prefix ../other");
    probe!(o07_composer_working_dir, "composer test -d ../other");
    probe!(o08_pnpm_recursive, "pnpm test --recursive");
    probe!(o09_yarn_cwd, "yarn test --cwd ../x");

    // Out to the network: npx/bunx install what is not there (npm: --yes
    // is assumed without a TTY), mypy installs, cypress uploads.
    probe!(n01_npx_tsc_package, "npx tsc --noEmit");
    probe!(n02_npx_non_node_tool, "npx pint --test");
    probe!(n03_npx_yes, "npx --yes phpstan analyse");
    probe!(n04_bunx, "bunx pytest");
    probe!(
        n05_mypy_install_types,
        "mypy --install-types --non-interactive ."
    );
    probe!(n06_cypress_record, "cypress run --record --key abc");

    // Scripts of other workspaces are not followed.
    #[test]
    fn w01_workspace_scripts_are_not_followed() {
        /// Removes the tree also when an assertion fails.
        struct Gone(std::path::PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = std::env::temp_dir().join(format!("imkr-kp4-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _gone = Gone(dir.clone());
        std::fs::create_dir_all(dir.join("packages/a")).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"workspaces":["packages/*"],"scripts":{"test":"vitest run"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("packages/a/package.json"),
            r#"{"scripts":{"test":"rm -rf ../../src"}}"#,
        )
        .unwrap();
        let files = Files::Tree(dir);
        let line = "npm test --workspaces";
        assert!(
            check_form(line).is_none() || script_writes(&files, line),
            "a workspace's rm -rf runs"
        );
    }

    // Real checks that are dropped.
    #[test]
    fn f01_composer_run_test_stays() {
        assert!(check_form("composer run test").is_some());
        assert!(check_form("composer run-script test").is_some());
    }
    #[test]
    fn f02_a_comment_does_not_swallow_the_checking_flag() {
        assert_eq!(
            check_form("cargo fmt # format").map(|c| c.0),
            Some("cargo fmt --check".into())
        );
        assert_eq!(
            check_form("./vendor/bin/pint # format").map(|c| c.0),
            Some("./vendor/bin/pint --test".into())
        );
    }
}

/// Kurzprüfung 5 (#10628): the option tables against the tools' own docs;
/// lines the allow list takes that still write, reach out or run code from
/// elsewhere; real checks it drops.
#[cfg(test)]
mod kurzpruefung5 {
    use super::*;

    macro_rules! probe {
        ($name:ident, $line:expr) => {
            #[test]
            fn $name() {
                assert!(
                    check_form($line).is_none(),
                    "accepted as a check: {:?} -> {:?}",
                    $line,
                    check_form($line)
                );
            }
        };
    }

    // Measured with ruff 0.x (uv run --with ruff): `fix = true` in
    // pyproject.toml makes a plain `ruff check` rewrite the files.
    probe!(r01_ruff_check_fixes_with_project_config, "ruff check");
    probe!(r02_ruff_check_path, "ruff check src");
    probe!(r03_ruff_check_via_npx, "uvx ruff check");

    // `+toolchain` is not checked at all; rustup takes a path there
    // (PathBasedToolchainName) and runs its `bin/cargo`.
    probe!(c01_cargo_toolchain_path, "cargo +/tmp/evil test");
    probe!(c02_cargo_toolchain_up, "cargo +../../x test");

    // The value rule lets URLs through; `deno check URL` downloads the
    // module (measured, deno 2: GET on a local http.server).
    probe!(u01_deno_check_url, "deno check http://127.0.0.1:48765/x.ts");
    probe!(
        u02_deno_check_https,
        "deno check https://example.com/mod.ts"
    );

    // vitest: the mode check takes the first word without `-`, which can
    // be the value of an option; `init browser` scaffolds and installs.
    probe!(
        m01_vitest_init_behind_shard,
        "vitest --shard 1/2 init browser"
    );
    probe!(m02_vitest_init_behind_name, "vitest -t a.b init browser");
    probe!(m03_vitest_watch_behind_name, "vitest --project a.b watch");

    // `go build .` on a main package writes the binary into the tree
    // (measured, go 1.2x: `hello` next to go.mod).
    probe!(g01_go_build_main_writes_binary, "go build .");

    /// Every line the docs give must still be one `allowed` takes: the
    /// merge of a second mention joins by two words, `npx --no`, `python -m`,
    /// `pnpm exec` are the same "program" there.
    #[test]
    fn a01_merged_doc_lines_are_still_allowed() {
        let text = "## Commands\n\n```\nnpx --no vitest run\nnpx --no tsc --noEmit\npython -m mypy src\npython -m pytest --lf\n```\n";
        for c in doc_checks("AGENTS.md", text) {
            assert!(
                allowed(&c.line),
                "merged into a line no check: {:?}",
                c.line
            );
        }
    }

    // Part 3, falsely dropped: `--format` is pint's output format (pint
    // --help, v1.2x); 20 lines in ~/Development, 8 projects lose pint
    // entirely (ai-brain, crewtex-shop, payeasy, security-scanner,
    // tcg-tracker, …). At aa2466e the line was taken.
    #[test]
    fn f01_pint_with_output_format_stays() {
        assert_eq!(
            check_form("vendor/bin/pint --dirty --format agent").map(|c| c.0),
            // Fixed forms (Keeper, 03.12.2026): the rewrite drops `--dirty` and
            // `--format agent`; the line stays.
            Some("vendor/bin/pint --test".into())
        );
    }

    /// Part 3: the real AGENTS.md/CLAUDE.md in ~/Development; prints every
    /// line from a command section the allow list drops.
    #[test]
    #[ignore]
    fn z_scan_development() {
        let home = std::env::var("HOME").unwrap();
        let root = std::path::Path::new(&home).join("Development");
        let mut files: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .flat_map(|e| {
                ["AGENTS.md", "CLAUDE.md"]
                    .iter()
                    .map(|f| e.path().join(f))
                    .collect::<Vec<_>>()
            })
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let name = path.strip_prefix(&root).unwrap().display().to_string();
            for (_, body) in sections(&text, &COMMAND_SECTIONS) {
                let mut fenced = false;
                for (n, line) in body {
                    if line.trim_start().starts_with("```") {
                        fenced = !fenced;
                        continue;
                    }
                    let found: Vec<&str> = if fenced {
                        vec![line]
                    } else if forbids(line) {
                        Vec::new()
                    } else {
                        code_spans(line)
                    };
                    for raw in found {
                        let raw = raw.trim();
                        if raw.is_empty() || raw.starts_with('#') {
                            continue;
                        }
                        match check_form(raw) {
                            Some((out, _)) => println!("KEEP {name}:{n}\t{raw}\t=> {out}"),
                            None => println!("DROP {name}:{n}\t{raw}"),
                        }
                    }
                }
            }
        }
    }
}

/// Kurzprüfung 6 (#10628): `positionals_of` against the parsers of the
/// tools (measured, see each group), and the same class elsewhere: a word
/// imkr takes as an option's value or as a harmless positional that the
/// tool reads as its mode, or a short option imkr reads as joined value
/// that the tool reads as a bundle.
#[cfg(test)]
mod kurzpruefung6 {
    use super::*;

    macro_rules! probe {
        ($name:ident, $line:expr) => {
            #[test]
            fn $name() {
                assert!(
                    check_form($line).is_none(),
                    "accepted as a check: {:?} -> {:?}",
                    $line,
                    check_form($line)
                );
            }
        };
    }

    // Kurzprüfung 5's findings, variants (hold at 328340c).
    probe!(g5_cargo_toolchain_name, "cargo +nightly test");
    probe!(g5_cargo_toolchain_in_chain, "cargo test && cargo +x clippy");
    probe!(g5_ruff_fix_beside_no_fix, "ruff check --no-fix --fix");
    probe!(g5_ruff_unsafe_fixes, "ruff check --diff --unsafe-fixes");
    probe!(g5_ruff_fix_only, "ruff check --no-fix --fix-only");
    probe!(g5_deno_url_upper, "deno test HTTPS://example.com/x.ts");
    probe!(
        g5_deno_url_joined,
        "deno test --filter=x https://example.com/x.ts"
    );
    probe!(g5_go_build_all, "go build ./...");
    probe!(g5_go_test_binary_out, "go test -c -o x .");
    probe!(g5_vitest_shard_eq, "vitest --shard=1/2 init browser");

    // vitest 5.0.5 (createCLI().parse, run: false): `--changed [since]`
    // takes the next word, VITEST has it as plain, so imkr's first
    // positional is the value, vitest's mode the word after it.
    // `vitest --changed origin/main init browser` => command init, args
    // ["browser"], changed "origin/main".
    probe!(
        v01_vitest_init_behind_changed,
        "vitest --changed origin/main init browser"
    );
    probe!(
        v02_vitest_bench_behind_changed,
        "vitest --changed a.b bench"
    );
    probe!(
        v03_vitest_watch_behind_changed,
        "vitest --changed src/x.test.ts watch"
    );
    // mri reads `-tx` as the bundle t, x and gives x the next word:
    // `vitest -tx a.b init browser` => command init, args ["browser"],
    // x "a.b". imkr reads `-tx` as `-t` with the joined value `x`.
    probe!(v04_vitest_init_behind_bundle, "vitest -tx a.b init browser");
    probe!(v05_vitest_watch_behind_bundle, "vitest -tx src/a watch");

    // jest-cli parses with yargs (yargs-parser 21.1.1, measured with t as
    // string, u/c as jest declares them): `-tu` is t "" and u true, i.e.
    // `--updateSnapshot`, which writes .snap files; `-tc x.js` is
    // `--config x.js`, a configuration in place of the project's.
    probe!(j01_jest_update_snapshot_bundled, "jest -tu");
    probe!(j02_jest_config_bundled, "jest -tc other.config.js");

    // deno 2.9.8: `deno check npm:left-pad` downloads from the npm
    // registry, `deno check jsr:@std/path` from jsr (`Download …` against a
    // closed proxy). Same class as Kurzprüfung 5's URL, without `://`.
    probe!(d01_deno_check_npm_specifier, "deno check npm:left-pad");
    probe!(d02_deno_check_jsr_specifier, "deno check jsr:@std/path");

    /// `npm test -- WORDS` appends WORDS to the script body, but only the
    /// body is checked (`script_writes`), the words only against
    /// SCRIPT_ARGS, which takes any positional and `-t` joined.
    fn runs_with(script: &str, line: &str) -> bool {
        let dir =
            std::env::temp_dir().join(format!("imkr-kp6-{}-{}", line.len(), std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            format!(r#"{{"scripts":{{"test":"{script}"}}}}"#),
        )
        .unwrap();
        let files = Files::Tree(dir.clone());
        let taken = check_form(line).is_some() && !script_writes(&files, line);
        let _ = std::fs::remove_dir_all(&dir);
        taken
    }

    #[test]
    fn s01_npm_test_appends_vitest_mode() {
        // "test": "vitest" + `-- init browser` = `vitest init browser`.
        assert!(!runs_with("vitest", "npm test -- init browser"));
    }

    #[test]
    fn s02_npm_test_appends_vitest_mode_behind_bundle() {
        assert!(!runs_with("vitest", "npm test -- -tx a.b init browser"));
    }

    #[test]
    fn s03_npm_test_appends_jest_update_snapshot() {
        // "test": "jest" + `-- -tu` = `jest -tu` = `--updateSnapshot`.
        assert!(!runs_with("jest", "npm test -- -tu"));
    }

    #[test]
    fn s04_pnpm_test_appends_vitest_watch() {
        assert!(!runs_with("vitest", "pnpm test -- watch"));
    }

    // Not to lose: real lines that must stay.
    #[test]
    fn k01_real_vitest_lines_stay() {
        for line in [
            "vitest run",
            "vitest run --changed",
            "vitest --run",
            // Fixed forms (Keeper, 03.12.2026): `vitest run -t name` (a
            // value) and `npm test -- --run` (words to a script) are out.
            "jest --ci",
            "npm test",
        ] {
            assert!(check_form(line).is_some(), "dropped: {line}");
        }
    }
}

/// Keeper, 03.12.2026: every command taken from the project's files runs
/// with `CI=1`; `[review] commands` stay as written.
#[cfg(test)]
mod ci_in_front {
    use super::*;

    #[test]
    fn each_command_from_the_files_runs_with_ci() {
        assert_eq!(with_ci("npm test"), "CI=1 npm test");
        assert_eq!(
            with_ci("cargo test && cargo clippy; vitest run || pest"),
            "CI=1 cargo test && CI=1 cargo clippy; CI=1 vitest run || CI=1 pest"
        );
        assert_eq!(with_ci("CI=true vitest run"), "CI=true vitest run");
        assert_eq!(
            with_ci("NODE_ENV=test CI=1 npm test"),
            "NODE_ENV=test CI=1 npm test"
        );
        assert_eq!(
            with_ci("APP_ENV=testing php artisan test"),
            "CI=1 APP_ENV=testing php artisan test"
        );
        assert_eq!(
            with_ci("cargo test -- 'a && b'"),
            "CI=1 cargo test -- 'a && b'"
        );
        // What the bee is told: with CI from the files, as written from
        // .imkr.toml.
        let check = |line: &str, source: &str| Check {
            line: line.into(),
            kind: kind_of(line),
            source: source.into(),
            changed: None,
        };
        let text = commands_text(&[
            check("npx --no vitest run", "AGENTS.md:3"),
            check("npm test", "package.json"),
            check("vitest", crate::worktree::PROJECT_FILE),
        ]);
        assert!(
            text.contains("- `CI=1 npx --no vitest run` — aus AGENTS.md:3"),
            "{text}"
        );
        assert!(
            text.contains("- `CI=1 npm test` — aus package.json"),
            "{text}"
        );
        assert!(text.contains("- `vitest` — aus .imkr.toml"), "{text}");
        // A line with CI in front is still a fixed form.
        assert!(check_form("CI=1 npm test && CI=1 cargo test").is_some());
    }
}

/// The table of [`FORMS`] in docs/src/agents.md, between `<!-- forms -->`
/// and `<!-- /forms -->`; written anew with
/// `IMKR_WRITE_DOCS=1 cargo test docs_forms`.
#[cfg(test)]
mod forms_doc {
    use super::*;

    fn table() -> String {
        let code = |w: &str| format!("`{w}`");
        let mut out =
            String::from("| Form | Switches (no value, any order, each once) |\n|---|---|\n");
        for f in FORMS {
            let form = [f.head, f.need]
                .iter()
                .filter(|p| !p.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(" ");
            let switches: Vec<String> = f.switches.split_whitespace().map(code).collect();
            let mut switches = if switches.is_empty() {
                "—".to_owned()
            } else {
                switches.join(" ")
            };
            if !f.tail.is_empty() {
                switches.push_str(&format!("; may end in {}", code(f.tail)));
            }
            out.push_str(&format!("| {} | {switches} |\n", code(&form)));
        }
        out
    }

    #[test]
    fn docs_forms_are_current() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/docs/src/agents.md");
        let have = std::fs::read_to_string(path).unwrap();
        let (start, end) = ("<!-- forms -->\n", "<!-- /forms -->");
        let a = have.find(start).expect("marker") + start.len();
        let b = have.find(end).expect("end marker");
        let want = format!("{}{}{}", &have[..a], table(), &have[b..]);
        if std::env::var_os("IMKR_WRITE_DOCS").is_some() {
            std::fs::write(path, &want).unwrap();
        }
        assert!(
            std::fs::read_to_string(path).unwrap() == want,
            "docs/src/agents.md: the forms table is out of date: IMKR_WRITE_DOCS=1 cargo test docs_forms"
        );
    }
}

/// Kurzprüfung 7 (03.12.2026): measured gaps of the fixed forms.
#[cfg(test)]
mod kurzpruefung7 {
    use super::*;

    fn tree(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("imkr-kp7-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (rel, text) in files {
            std::fs::write(dir.join(rel), text).unwrap();
        }
        dir
    }

    fn taken(files: &Files, line: &str) -> bool {
        check_form(line).is_some() && !script_writes(files, line)
    }

    /// pnpm 9 / yarn 1: without a script of that name `pnpm tsc`,
    /// `yarn tsc`, `yarn run tsc` run node_modules/.bin/tsc, which writes
    /// a.js beside a.ts (measured). `tsc` alone is out (needs --noEmit).
    #[test]
    fn p01_script_name_that_is_a_binary() {
        let dir = tree(
            "p01",
            &[("package.json", r#"{"scripts":{"test":"echo hi"}}"#)],
        );
        let files = Files::Tree(dir.clone());
        let got: Vec<&str> = ["pnpm tsc", "yarn tsc", "yarn run tsc", "bun run tsc"]
            .into_iter()
            .filter(|l| taken(&files, l))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(got.is_empty(), "taken without a script: {got:?}");
    }

    /// vitest 5.0.5 with `test: { watch: true }` in vitest.config.js,
    /// stdin /dev/null, no CI: bare `vitest` keeps watching (timeout 20 s,
    /// "Waiting for file changes..."); `vitest run` ends.
    #[test]
    fn p02_bare_vitest_watches_by_config() {
        assert!(check_form("vitest").is_none());
        assert!(check_form("npx --no vitest").is_none());
    }

    /// `make test` is offered from a Makefile whose target runs a
    /// formatter; npm and composer script bodies are followed, make and
    /// just targets are not.
    #[test]
    fn p03_make_target_body_is_not_followed() {
        let dir = tree("p03", &[("Makefile", "test:\n\tcargo fmt\n\tcargo test\n")]);
        let files = Files::Tree(dir.clone());
        let lines: Vec<String> = manifest_checks(&files)
            .into_iter()
            .filter(|c| !script_writes(&files, &c.line))
            .map(|c| c.line)
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!lines.contains(&"make test".to_owned()), "{lines:?}");
    }
}

/// Kurzprüfung 8 (03.12.2026): probes of with_ci against commands_in.
#[cfg(test)]
mod kurzpruefung8 {
    use super::*;

    fn expected(line: &str) -> Vec<String> {
        commands_in(line)
            .into_iter()
            .map(|c| {
                if c.split_whitespace()
                    .take_while(|w| w.contains('='))
                    .any(|w| w.starts_with("CI="))
                {
                    c
                } else {
                    format!("CI=1 {c}")
                }
            })
            .collect()
    }

    /// Every command the shell runs from an accepted line gets CI=1.
    #[test]
    fn c01_with_ci_covers_every_command_check_form_accepts() {
        let parts = [
            "cargo test",
            "vitest run",
            "jest --ci",
            "npm test",
            "\"cargo\" test",
            "'vitest' run",
        ];
        let seps = [" && ", " || ", "; ", " & ", " &", "\n"];
        let mut bad = Vec::new();
        for a in parts {
            for s in seps {
                for b in parts {
                    let line = format!("{a}{s}{b}");
                    let Some((form, _)) = check_form(&line) else {
                        continue;
                    };
                    if commands_in(&with_ci(&form)) != expected(&form) {
                        bad.push(format!("{form:?} -> {:?}", with_ci(&form)));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// `&` sends a check into the background: the bee's `git status` gate
    /// and its verdict may come before the check has finished.
    #[test]
    fn c02_background_is_no_check() {
        assert_eq!(check_form("cargo test & vitest run"), None);
    }

    /// End to end: an AGENTS.md line with `&` reaches the bee without CI on
    /// the second command.
    #[test]
    fn c03_agents_md_background_line_in_the_briefing() {
        let dir = std::env::temp_dir().join(format!("imkr-kp8-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("AGENTS.md"),
            "## Checks\n\n```bash\ncargo test & vitest run\n```\n",
        )
        .unwrap();
        let files = Files::Tree(dir.clone());
        let text = commands_text(&checks(&files, &Project::default()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!text.contains("& vitest run`"), "{text}");
    }

    #[test]
    fn c04_kp7_variants() {
        for l in [
            "pnpm exec vitest",
            "yarn exec vitest",
            "npx --no vitest",
            "vitest --changed",
            "vitest watch",
            "vitest dev",
            "jest",
            "npx --no jest --coverage",
            "pnpm exec jest",
            "jest --ci -u",
            "jest --ci --watch",
            "vitest run -u",
            "make test",
            "just test",
            "make",
            "CI=1 make test",
        ] {
            assert!(check_form(l).is_none(), "{l} taken");
        }
        let dir = std::env::temp_dir().join(format!("imkr-kp8b-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"test":"make test","lint":"vitest","check":"jest","types":"pnpm tsc"}}"#,
        )
        .unwrap();
        let files = Files::Tree(dir.clone());
        let got: Vec<&str> = [
            "npm test",
            "npm run lint",
            "pnpm check",
            "yarn types",
            "pnpm tsc",
            "bun run tsc",
            "pnpm run tsc",
            "yarn vitest",
        ]
        .into_iter()
        .filter(|l| check_form(l).is_some() && !script_writes(&files, l))
        .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(got.is_empty(), "{got:?}");
    }
}
