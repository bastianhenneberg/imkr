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
/// (`NAME=value` from [`sets_variable`], `env`, `cross-env`, `npx --no`,
/// `pnpm exec`, `yarn exec`, `php vendor/bin/x`); `None` for anything else
/// in front, and for a program at another path than `vendor/bin/` or
/// `node_modules/.bin/`. `npx` without `--no` and `bunx` install what is
/// missing from the network (npx assumes `--yes` without a terminal): out.
fn tool_of(words: &[String]) -> Option<(&str, &[String])> {
    let mut rest = words;
    loop {
        let first = rest.first()?.as_str();
        let second = rest.get(1).map(String::as_str);
        if matches!(first, "env" | "cross-env") {
            rest = &rest[1..];
        } else if first.contains('=') {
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

/// A path or value that stays in the reviewed tree: not absolute, not
/// from home, no `..`, no URL (`deno check https://…` downloads it).
fn stays_inside(word: &str) -> bool {
    !word.starts_with('/')
        && !word.starts_with('~')
        && !word.split('/').any(|p| p == "..")
        && !word.contains("://")
}

/// The options of one tool (or one of its modes) a check may use: what
/// only narrows, shapes or reports a run. Some of those load configuration
/// or code from the reviewed tree (`tsc -p`, `phpcs --standard`,
/// `--format`, `--reporter`): taken, the tree is what is under review.
/// Everything else is out, above all an option with a program, a
/// configuration in place of the project's own, a directory or file to
/// write or another project (`--config`, `-exec`, `--outDir`, `--output…`,
/// `--manifest-path`, `-C`, `--prefix`, `--workspaces`, …).
struct Opts {
    /// Options without a value.
    plain: &'static [&'static str],
    /// Options with a value: `--x=v`, `--x v`, and `-xv` for a short one.
    valued: &'static [&'static str],
    /// Whether words that are no option (paths, test names) may follow.
    positionals: bool,
}

/// `args` use only `opts`, and after a `--` only `after` (`None`: no `--`).
/// Every value and word stays inside the tree.
fn passes(args: &[&str], opts: &Opts, after: Option<&Opts>) -> bool {
    positionals_of(args, opts, after).is_some()
}

/// The words of `args` that are no option and no option's value, if they
/// [`passes`]; what a mode check must look at (`vitest -t a.b init`: `a.b`
/// is the value of `-t`, `init` the mode).
fn positionals_of<'a>(args: &[&'a str], opts: &Opts, after: Option<&Opts>) -> Option<Vec<&'a str>> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let word = args[i];
        i += 1;
        if word == "--" {
            return after
                .is_some_and(|after| passes(&args[i..], after, None))
                .then_some(found);
        }
        if !word.starts_with('-') || word == "-" {
            if !opts.positionals || !stays_inside(word) {
                return None;
            }
            found.push(word);
            continue;
        }
        if let Some((name, value)) = word.split_once('=') {
            if !opts.valued.contains(&name) || !stays_inside(value) {
                return None;
            }
        } else if opts.plain.contains(&word) {
        } else if opts.valued.contains(&word) {
            match args.get(i) {
                Some(value) if stays_inside(value) => i += 1,
                _ => return None,
            }
        } else {
            // `-Dwarnings`: a short option with its value joined.
            let short = word.get(..2).filter(|s| !s.starts_with("--"));
            let joined = short.is_some_and(|s| opts.valued.contains(&s));
            if !joined || !stays_inside(&word[2..]) {
                return None;
            }
        }
    }
    Some(found)
}

/// Paths after `--` (`git diff -- src`).
const PATHS: Opts = Opts {
    plain: &[],
    valued: &[],
    positionals: true,
};

const CARGO: Opts = Opts {
    plain: &[
        "--workspace",
        "--all",
        "--all-targets",
        "--all-features",
        "--no-default-features",
        "--lib",
        "--bins",
        "--tests",
        "--benches",
        "--examples",
        "--doc",
        "--release",
        "--locked",
        "--frozen",
        "--offline",
        "-q",
        "--quiet",
        "-v",
        "--verbose",
        "--no-fail-fast",
        "--no-run",
        "--no-deps",
        "--document-private-items",
        "--check",
        "--with-metadata",
    ],
    valued: &[
        "-p",
        "--package",
        "--features",
        "-F",
        "--exclude",
        "--bin",
        "--test",
        "--example",
        "--bench",
        "--target",
        "-j",
        "--jobs",
        "--profile",
        "--color",
        "--message-format",
        "-E",
        "--test-threads",
        "--retries",
        "-D",
        "--deny",
    ],
    positionals: true,
};

/// What `cargo test -- …` hands the test binary.
const TEST_BINARY: Opts = Opts {
    plain: &[
        "--nocapture",
        "--ignored",
        "--include-ignored",
        "--exact",
        "--show-output",
        "-q",
        "--quiet",
    ],
    valued: &["--test-threads", "--skip"],
    positionals: true,
};

/// What `cargo clippy -- …` hands clippy: lint levels.
const LINTS: Opts = Opts {
    plain: &[],
    valued: &["-D", "-W", "-A", "-F"],
    positionals: false,
};

/// What `cargo fmt -- …` hands rustfmt.
const RUSTFMT: Opts = Opts {
    plain: &["--check"],
    valued: &["--edition"],
    positionals: true,
};

const GO: Opts = Opts {
    plain: &["-v", "-race", "-short", "-cover", "-failfast", "-json"],
    valued: &[
        "-run",
        "-skip",
        "-count",
        "-timeout",
        "-tags",
        "-p",
        "-parallel",
        "-bench",
        "-covermode",
        "-cpu",
        "-shuffle",
    ],
    positionals: true,
};

const GOFMT: Opts = Opts {
    plain: &["-l", "-d", "-s", "-e"],
    valued: &[],
    positionals: true,
};

const BLACK: Opts = Opts {
    plain: &["--check", "--diff", "-q", "--quiet"],
    valued: &["--line-length", "-l"],
    positionals: true,
};

/// `npm test`, `npm run x`: no workspaces, other folders or shells.
const NPM: Opts = Opts {
    plain: &["--silent", "-s", "--if-present"],
    valued: &[],
    positionals: false,
};

/// What `npm test -- …` or `composer test -- …` hands a script.
const SCRIPT_ARGS: Opts = Opts {
    plain: &[
        "--coverage",
        "--no-coverage",
        "--run",
        "--passWithNoTests",
        "--silent",
        "--ci",
        "--bail",
        "--compact",
        "--parallel",
        "--stop-on-failure",
        "--verbose",
    ],
    valued: &[
        "--reporter",
        "--max-warnings",
        "--filter",
        "--testsuite",
        "--group",
        "-t",
        "--testNamePattern",
        "--project",
        "--shard",
    ],
    positionals: true,
};

const NPM_AUDIT: Opts = Opts {
    plain: &["--production", "--prod", "--json", "--no-dev", "--locked"],
    valued: &["--audit-level", "--omit", "--format", "--abandoned"],
    positionals: false,
};

const COMPOSER: Opts = Opts {
    plain: &[
        "-n",
        "--no-interaction",
        "-q",
        "--quiet",
        "--ansi",
        "--no-ansi",
        "-v",
    ],
    valued: &[],
    positionals: false,
};

const COMPOSER_VALIDATE: Opts = Opts {
    plain: &[
        "--strict",
        "--no-check-publish",
        "--no-check-all",
        "--no-check-lock",
        "-n",
        "--no-interaction",
    ],
    valued: &[],
    positionals: false,
};

/// `php artisan test`, `pest`, `phpunit`, `paratest`.
const PHP_TESTS: Opts = Opts {
    plain: &[
        "--parallel",
        "-p",
        "--compact",
        "--stop-on-failure",
        "--stop-on-defect",
        "--coverage",
        "--no-coverage",
        "--profile",
        "--ci",
        "--bail",
        "--testdox",
        "--dirty",
        "--display-warnings",
        "--display-deprecations",
        "--fail-on-warning",
        "--fail-on-risky",
        "--do-not-cache-result",
        "--no-progress",
        "--without-tty",
        "--ansi",
    ],
    valued: &[
        "--filter",
        "--testsuite",
        "--group",
        "--exclude-group",
        "--processes",
        "--min",
        "--order-by",
    ],
    positionals: true,
};

const PHPSTAN: Opts = Opts {
    plain: &[
        "--no-progress",
        "--ansi",
        "--no-ansi",
        "-v",
        "-vv",
        "--debug",
    ],
    valued: &["--memory-limit", "--level", "-l", "--error-format"],
    positionals: true,
};

/// `--format` is the output format (`--format agent`), `-p` runs in
/// parallel (pint --help, v1.2x).
const PINT: Opts = Opts {
    plain: &["--test", "-v", "--dirty", "--bail", "-p", "--parallel"],
    valued: &["--preset", "--format"],
    positionals: true,
};

const FIXER: Opts = Opts {
    plain: &[
        "--dry-run",
        "--diff",
        "-v",
        "--no-progress-bar",
        "--no-diffs",
    ],
    valued: &[
        "--format",
        "--allow-risky",
        "--output-format",
        "--show-progress",
    ],
    positionals: true,
};

const PHPCS: Opts = Opts {
    plain: &["-s", "-p", "-q", "-n", "--colors", "--no-colors"],
    valued: &[
        "--standard",
        "--report",
        "--extensions",
        "--ignore",
        "--severity",
        "--parallel",
    ],
    positionals: true,
};

const PSALM: Opts = Opts {
    plain: &["--no-cache", "--no-progress", "--stats"],
    valued: &["--show-info", "--threads", "--output-format"],
    positionals: true,
};

const ESLINT: Opts = Opts {
    plain: &[
        "--quiet",
        "--report-unused-disable-directives",
        "--no-error-on-unmatched-pattern",
        "--no-warn-ignored",
        "--allow-empty-input",
        "--deny-warnings",
        "--type-aware",
    ],
    valued: &[
        "--max-warnings",
        "--format",
        "-f",
        "--ext",
        "--formatter",
        "-D",
        "-W",
        "-A",
    ],
    positionals: true,
};

const PRETTIER: Opts = Opts {
    plain: &[
        "--check",
        "-c",
        "--list-different",
        "-l",
        "-u",
        "--ignore-unknown",
        "--no-error-on-unmatched-pattern",
    ],
    valued: &["--log-level"],
    positionals: true,
};

const BIOME: Opts = Opts {
    plain: &[
        "--error-on-warnings",
        "--changed",
        "--no-errors-on-unmatched",
    ],
    valued: &["--diagnostic-level", "--max-diagnostics", "--reporter"],
    positionals: true,
};

/// `-p` names the tsconfig, which comes from the reviewed tree. With
/// `--noEmit` tsc writes no JavaScript; a project with `incremental` or
/// `composite` still writes its `.tsbuildinfo`, which the briefing's
/// `git status --short` after every command shows.
const TSC: Opts = Opts {
    plain: &[
        "--noEmit",
        "--pretty",
        "--strict",
        "--skipLibCheck",
        "--listFiles",
    ],
    valued: &["-p", "--project"],
    positionals: true,
};

const SVELTE_CHECK: Opts = Opts {
    plain: &["--fail-on-warnings"],
    valued: &["--threshold"],
    positionals: false,
};

const VITEST: Opts = Opts {
    plain: &[
        "--run",
        "--coverage",
        "--passWithNoTests",
        "--silent",
        "--changed",
        "--typecheck",
        "--no-file-parallelism",
    ],
    valued: &["--bail", "--reporter", "--project", "--shard", "-t"],
    positionals: true,
};

const JEST: Opts = Opts {
    plain: &[
        "--ci",
        "--coverage",
        "--runInBand",
        "-i",
        "--passWithNoTests",
        "--silent",
        "--verbose",
        "--detectOpenHandles",
        "--forceExit",
        "--bail",
        "--json",
    ],
    valued: &[
        "--maxWorkers",
        "--testNamePattern",
        "-t",
        "--testPathPattern",
        "--selectProjects",
        "--shard",
    ],
    positionals: true,
};

const PLAYWRIGHT: Opts = Opts {
    plain: &[
        "--forbid-only",
        "--pass-with-no-tests",
        "--quiet",
        "-x",
        "--last-failed",
    ],
    valued: &[
        "--reporter",
        "--project",
        "--workers",
        "-j",
        "--grep",
        "-g",
        "--retries",
        "--shard",
        "--max-failures",
    ],
    positionals: true,
};

const CYPRESS: Opts = Opts {
    plain: &["--headless", "--quiet"],
    valued: &["--browser", "--spec"],
    positionals: false,
};

const NODE_TEST: Opts = Opts {
    plain: &["--test"],
    valued: &["--test-name-pattern"],
    positionals: true,
};

const VITE: Opts = Opts {
    plain: &["--ssr"],
    valued: &["--mode"],
    positionals: true,
};

const NEXT_LINT: Opts = Opts {
    plain: &["--quiet", "--strict"],
    valued: &["--max-warnings"],
    positionals: false,
};

const NEXT_BUILD: Opts = Opts {
    plain: &["--no-lint", "--debug"],
    valued: &[],
    positionals: false,
};

const PYTEST: Opts = Opts {
    plain: &[
        "-q",
        "-v",
        "-vv",
        "-x",
        "--exitfirst",
        "-s",
        "--lf",
        "--ff",
        "--no-header",
        "--strict-markers",
        "--disable-warnings",
    ],
    valued: &["-k", "-m", "-n", "--maxfail", "--tb", "--durations", "-W"],
    positionals: true,
};

const MYPY: Opts = Opts {
    plain: &[
        "--strict",
        "--ignore-missing-imports",
        "--pretty",
        "--show-error-codes",
        "--no-error-summary",
    ],
    valued: &["-p", "--package", "-m", "--module", "--python-version"],
    positionals: true,
};

const UNITTEST: Opts = Opts {
    plain: &["-v", "-f", "--failfast"],
    valued: &["-k"],
    positionals: true,
};

const RUFF: Opts = Opts {
    plain: &[
        "--no-fix",
        "--statistics",
        "--quiet",
        "-q",
        "--no-cache",
        "--diff",
        "--preview",
        "--check",
    ],
    valued: &[
        "--select",
        "--ignore",
        "--extend-select",
        "--output-format",
        "--target-version",
        "--line-length",
    ],
    positionals: true,
};

const DENO: Opts = Opts {
    plain: &[
        "--check",
        "--quiet",
        "-q",
        "--fail-fast",
        "--parallel",
        "--doc",
    ],
    valued: &["--filter"],
    positionals: true,
};

/// `git diff|status|log|show|ls-files`; no `--ext-diff`, no `--output`.
const GIT: Opts = Opts {
    plain: &[
        "--exit-code",
        "--stat",
        "--name-only",
        "--name-status",
        "--short",
        "-s",
        "--porcelain",
        "--oneline",
        "--cached",
        "--staged",
        "--quiet",
        "--check",
        "--no-color",
    ],
    valued: &["-n"],
    positionals: true,
};

const GREP: Opts = Opts {
    plain: &[
        "-v", "-i", "-E", "-F", "-c", "-q", "-n", "-w", "-x", "-o", "--color",
    ],
    valued: &["-e", "-A", "-B", "-C", "-m"],
    positionals: true,
};

const HEAD_TAIL: Opts = Opts {
    plain: &[],
    valued: &["-n", "-c"],
    positionals: false,
};

const WC: Opts = Opts {
    plain: &["-l", "-c", "-w", "-m"],
    valued: &[],
    positionals: false,
};

/// No `-o`, also not joined (`-o/tmp/x`) or bundled (`-uo`).
const SORT: Opts = Opts {
    plain: &["-n", "-r", "-u", "-h", "-V"],
    valued: &["-k", "-t"],
    positionals: false,
};

const MAKE: Opts = Opts {
    plain: &["-s", "--silent", "-q", "--quiet"],
    valued: &[],
    positionals: true,
};

/// What a check's output may go through after `|`: they only read. A line
/// does not start with one.
const FILTERS: [&str; 6] = ["grep", "head", "tail", "wc", "sort", "cat"];

/// Whether `command` (one, without `&&`, `|`, …) only checks: a known
/// checking tool, in a mode that reads, with options from its list only.
/// Everything else is out, whatever it is: one check too few costs less
/// than a `deploy`, `publish` or `rm` run by a review.
pub fn allowed(command: &str) -> bool {
    let Some(words) = words_of(command) else {
        return false;
    };
    let Some((tool, args)) = tool_of(&words) else {
        return false;
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    checks_as(tool, &args)
}

/// [`allowed`] for `tool` run with `args`: the list of what is known to
/// check, by tool, subcommand and options.
fn checks_as(tool: &str, args: &[&str]) -> bool {
    let has = |flag: &str| args.contains(&flag);
    let first = args.first().copied();
    let rest = args.get(1..).unwrap_or_default();
    let positionals = || args.iter().filter(|a| !a.starts_with('-')).count();
    match tool {
        "cargo" => {
            // No `cargo +toolchain`: rustup takes a path there and runs its
            // `bin/cargo` (Bastian, 03.12.2026: „+toolchain nein“).
            let Some((sub, rest)) = args.split_first() else {
                return false;
            };
            let ok = |after: Option<&Opts>| passes(rest, &CARGO, after);
            match *sub {
                "test" => ok(Some(&TEST_BINARY)),
                "build" | "check" | "doc" | "machete" => ok(None),
                "clippy" => ok(Some(&LINTS)),
                "fmt" => has("--check") && ok(Some(&RUSTFMT)),
                "nextest" => {
                    matches!(rest.first().copied(), Some("run" | "list"))
                        && passes(&rest[1..], &CARGO, Some(&TEST_BINARY))
                }
                "deny" => rest.first() == Some(&"check") && ok(None),
                "audit" => rest.iter().all(|a| a.starts_with('-') || *a == "warnings") && ok(None),
                _ => false,
            }
        }
        // No `go build`: on a single main package it writes the binary
        // into the tree, and whether `./...` names one package or many
        // depends on the tree. `go vet` type-checks the same code and
        // writes nothing.
        "go" => matches!(first, Some("test" | "vet")) && passes(rest, &GO, None),
        "gofmt" => passes(args, &GOFMT, None),
        "rustfmt" => has("--check") && passes(args, &RUSTFMT, None),
        "black" => has("--check") && passes(args, &BLACK, None),
        "npm" | "pnpm" | "yarn" | "bun" => match first {
            Some("test" | "t" | "tst") => passes(rest, &NPM, Some(&SCRIPT_ARGS)),
            Some("run" | "run-script") => rest.split_first().is_some_and(|(name, rest)| {
                checking_script(name) && passes(rest, &NPM, Some(&SCRIPT_ARGS))
            }),
            Some("audit") => passes(rest, &NPM_AUDIT, None),
            // `pnpm lint` runs the script; npm has no such short form.
            Some(name) if tool != "npm" => {
                checking_script(name) && passes(rest, &NPM, Some(&SCRIPT_ARGS))
            }
            _ => false,
        },
        "composer" => match first {
            Some("audit") => passes(rest, &NPM_AUDIT, None),
            Some("validate") => passes(rest, &COMPOSER_VALIDATE, None),
            Some("run" | "run-script") => rest.split_first().is_some_and(|(name, rest)| {
                checking_script(name) && passes(rest, &COMPOSER, Some(&SCRIPT_ARGS))
            }),
            Some(name) => checking_script(name) && passes(rest, &COMPOSER, Some(&SCRIPT_ARGS)),
            None => false,
        },
        "php" => match first {
            Some("artisan") => {
                rest.first() == Some(&"test") && passes(&rest[1..], &PHP_TESTS, None)
            }
            Some("-l") => passes(rest, &PATHS, None),
            _ => false,
        },
        "pest" | "phpunit" | "paratest" => passes(args, &PHP_TESTS, None),
        "phpstan" | "larastan" => {
            matches!(first, Some("analyse" | "analyze")) && passes(rest, &PHPSTAN, None)
        }
        "pint" => has("--test") && passes(args, &PINT, None),
        "php-cs-fixer" | "rector" => {
            let mut all = vec![tool];
            all.extend(args);
            let reads = match fixer_mode(&all) {
                Fixer::Fixes => has("--dry-run"),
                Fixer::Writes => false,
                Fixer::Reads => matches!(
                    first,
                    Some(
                        "check"
                            | "list-files"
                            | "describe"
                            | "list"
                            | "help"
                            | "list-rules"
                            | "list-sets"
                    )
                ),
            };
            reads && passes(args, &FIXER, None)
        }
        "phpcs" => passes(args, &PHPCS, None),
        "psalm" => passes(args, &PSALM, None),
        "eslint" | "stylelint" | "oxlint" => passes(args, &ESLINT, None),
        "prettier" => {
            ["--check", "-c", "--list-different", "-l"]
                .iter()
                .any(|f| has(f))
                && passes(args, &PRETTIER, None)
        }
        "biome" => {
            matches!(first, Some("check" | "lint" | "ci" | "format")) && passes(rest, &BIOME, None)
        }
        // Without `--noEmit` tsc writes JavaScript.
        "tsc" | "vue-tsc" => has("--noEmit") && passes(args, &TSC, None),
        "svelte-check" => passes(args, &SVELTE_CHECK, None),
        // The mode is the first word that is no option's value: `vitest -t
        // a.b init` is `init`.
        "vitest" => positionals_of(args, &VITEST, None).is_some_and(|words| {
            match words.first().copied() {
                None | Some("run" | "related" | "list") => true,
                // A path to the tests to run.
                Some(filter) => filter.contains('/') || filter.contains('.'),
            }
        }),
        "jest" => passes(args, &JEST, None),
        "playwright" => first == Some("test") && passes(rest, &PLAYWRIGHT, None),
        "cypress" => first == Some("run") && passes(rest, &CYPRESS, None),
        "node" => first == Some("--test") && passes(rest, &NODE_TEST, None),
        "vite" => first == Some("build") && passes(rest, &VITE, None),
        "next" => match first {
            Some("build") => passes(rest, &NEXT_BUILD, None),
            Some("lint") => passes(rest, &NEXT_LINT, None),
            _ => false,
        },
        "nuxt" | "nuxi" => matches!(first, Some("build" | "typecheck")) && rest.is_empty(),
        "astro" => matches!(first, Some("build" | "check")) && rest.is_empty(),
        "vp" => matches!(first, Some("check" | "test" | "lint" | "build")) && rest.is_empty(),
        // Exactly one target: `make test deploy` runs both.
        "make" | "just" => {
            positionals() == 1
                && args
                    .iter()
                    .any(|a| matches!(*a, "test" | "check" | "lint" | "verify"))
                && passes(args, &MAKE, None)
        }
        "pytest" => passes(args, &PYTEST, None),
        "mypy" => passes(args, &MYPY, None),
        "ruff" => match first {
            // `fix = true` in pyproject.toml makes a plain `ruff check` fix.
            Some("check") => (has("--no-fix") || has("--diff")) && passes(rest, &RUFF, None),
            Some("format") => has("--check") && passes(rest, &RUFF, None),
            _ => false,
        },
        "python" | "python3" => {
            let rest = args.get(2..).unwrap_or_default();
            first == Some("-m")
                && match args.get(1).copied() {
                    Some("pytest") => passes(rest, &PYTEST, None),
                    Some("mypy") => passes(rest, &MYPY, None),
                    Some("unittest") => passes(rest, &UNITTEST, None),
                    _ => false,
                }
        }
        "deno" => match first {
            Some("test" | "lint" | "check") => passes(rest, &DENO, None),
            Some("fmt") => has("--check") && passes(rest, &DENO, None),
            _ => false,
        },
        "git" => {
            matches!(first, Some("diff" | "status" | "log" | "show" | "ls-files"))
                && passes(rest, &GIT, Some(&PATHS))
        }
        "grep" => passes(args, &GREP, None),
        // `head -20`.
        "head" | "tail" => {
            args.iter().all(|a| {
                a.strip_prefix('-')
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            }) || passes(args, &HEAD_TAIL, None)
        }
        "wc" => passes(args, &WC, None),
        "sort" => passes(args, &SORT, None),
        "cat" => args.is_empty(),
        _ => false,
    }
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

/// What a fixer (`php-cs-fixer`, `rector`) is asked to do.
enum Fixer {
    /// `fix`, `process`, or no subcommand: fixes unless `--dry-run`.
    Fixes,
    /// Writes in any case (`self-update`, `init`, …).
    Writes,
    /// Only reads (`check`, `list-files`, `describe`, …).
    Reads,
}

/// The mode of a fixer run as `rest` (the program first).
fn fixer_mode(rest: &[&str]) -> Fixer {
    match rest.get(1).copied() {
        None | Some("fix" | "process") => Fixer::Fixes,
        // A path or a flag: the default command, which fixes.
        Some(w) if w.starts_with('-') || w.contains('/') || w.contains('.') => Fixer::Fixes,
        Some("self-update" | "selfupdate" | "init" | "setup-ci" | "custom-rule") => Fixer::Writes,
        Some(_) => Fixer::Reads,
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

/// Whether the script `line` runs (and its `pre`/`post` scripts) would run
/// a command [`allowed`] does not take, followed into the scripts it calls;
/// deeper than a few levels counts as such. A script the project does not
/// have runs nothing.
pub fn script_writes(files: &Files, line: &str) -> bool {
    fn down(files: &Files, command: &str, depth: usize) -> bool {
        let Some(body) = script_body(files, command) else {
            return false;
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
/// of a line (`a && b`, `a | b`) must be [`allowed`] as written; flags are
/// put into single commands only.
pub fn check_form(line: &str) -> Option<(String, Option<&'static str>)> {
    let line = without_comment(line.trim().trim_start_matches("$ ")).trim();
    let commands = commands_in(line);
    let first = commands.first()?;
    // A line that starts by reading a file checks nothing.
    let reads = words_of(first)
        .as_deref()
        .and_then(tool_of)
        .is_some_and(|(tool, _)| FILTERS.contains(&tool));
    if reads {
        return None;
    }
    if commands.len() < 2 {
        let (out, why) = checking_form(line);
        return allowed(&out).then_some((out, why));
    }
    commands
        .iter()
        .all(|c| allowed(c))
        .then(|| (line.to_owned(), None))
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
    // Before a `--` that hands the rest on, else at the end.
    let add = |flag: &str| {
        let mut out: Vec<&str> = Vec::new();
        let mut put = false;
        for w in &words {
            if *w == "--" && !put {
                out.push(flag);
                put = true;
            }
            out.push(w);
        }
        if !put {
            out.push(flag);
        }
        (out.join(" "), Some(WHY))
    };
    match tool {
        "prettier" => {
            let write = |w: &str| matches!(w, "--write" | "-w");
            if words.iter().any(|w| write(w)) {
                let out: Vec<&str> = words
                    .iter()
                    .map(|w| if write(w) { "--check" } else { w })
                    .collect();
                (out.join(" "), Some(WHY))
            } else if ["--check", "-c", "--list-different", "-l"]
                .iter()
                .any(|f| has(f))
            {
                as_is
            } else {
                add("--check")
            }
        }
        "cargo" if first == Some("fmt") && !has("--check") => add("--check"),
        "ruff" if first == Some("format") && !has("--check") => add("--check"),
        "deno" if first == Some("fmt") && !has("--check") => add("--check"),
        "pint" if !has("--test") => {
            let mut out: Vec<&str> = words.iter().copied().filter(|w| *w != "--dirty").collect();
            out.push("--test");
            (out.join(" "), Some(WHY))
        }
        "php-cs-fixer" | "rector" if !has("--dry-run") => {
            let mut rest = vec![tool];
            rest.extend(args.iter().map(String::as_str));
            match fixer_mode(&rest) {
                Fixer::Fixes => add("--dry-run"),
                _ => as_is,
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
    for file in ["Makefile", "justfile"] {
        if let Some(text) = files.read(file) {
            let tool = if file == "Makefile" { "make" } else { "just" };
            for target in ["test", "check", "lint"] {
                let starts = |l: &str| {
                    l.strip_prefix(target)
                        .is_some_and(|r| r.trim_start().starts_with(':'))
                };
                if text.lines().any(starts) {
                    put(format!("{tool} {target}"), file);
                }
            }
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
            let mut line = format!("- `{}` — aus {}", c.line, c.source);
            if let Some(changed) = &c.changed {
                line.push_str(&format!(" (geändert, {changed})"));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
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
        assert_eq!(
            form("cargo fmt --all -- --edition 2021"),
            Some(("cargo fmt --all --check -- --edition 2021".into(), true))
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
            form("ruff format src"),
            Some(("ruff format src --check".into(), true))
        );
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
        assert_eq!(
            form("vendor/bin/php-cs-fixer fix src"),
            Some(("vendor/bin/php-cs-fixer fix src --dry-run".into(), true))
        );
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
        assert_eq!(
            form("prettier --write src"),
            Some(("prettier --check src".into(), true))
        );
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
            ("vendor/bin/rector src/", "vendor/bin/rector src/ --dry-run"),
        ] {
            assert_eq!(form(line), Some((out.into(), true)), "{line}");
        }
        // Subcommands that only read stay as they are.
        for line in [
            "vendor/bin/php-cs-fixer check",
            "vendor/bin/php-cs-fixer list-files",
            "vendor/bin/php-cs-fixer describe @PSR12",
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
        assert_eq!(
            form("cargo test 2>&1 | grep -v warning"),
            Some(("cargo test 2>&1 | grep -v warning".into(), false))
        );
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
        assert_eq!(
            check_form("cargo test -- 'a;b'"),
            Some(("cargo test -- 'a;b'".into(), None))
        );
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
            "npm run missing",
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
            r#"{"scripts":{"dev":"vite","test":"vitest","lint":"eslint .","check:fix":"x"}}"#,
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
                "make test",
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
            "cargo test 2>&1 | grep -v warning",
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
            "./vendor/bin/pest --filter=Orders",
            "php artisan test --compact",
            "composer test",
            "vendor/bin/pint --test",
            "vendor/bin/phpstan analyse --memory-limit=2G",
            "npx --no eslint .",
            "npx --no eslint . --max-warnings 0",
            "pnpm exec tsc --noEmit",
            "tsc --noEmit -p tsconfig.json",
            "npx --no prettier --check .",
            "go test ./...",
            "git diff --exit-code",
            "make test",
        ] {
            assert_eq!(check_form(line), Some((line.into(), None)), "{line}");
        }
        // And the bodies those scripts usually have.
        let f = pkg(r#"{"scripts":{
            "pretest":"npm run lint",
            "test":"vitest run",
            "lint":"eslint . && prettier --check .",
            "types":"vue-tsc --noEmit",
            "build":"vite build",
            "check":"cross-env NODE_ENV=test npm run types && npm test"}}"#);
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
        let dir = std::env::temp_dir().join(format!("imkr-kp4-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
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
            Some("vendor/bin/pint --format agent --test".into())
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
