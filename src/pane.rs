//! A pane: one child process running in a pseudo terminal, plus the VT state
//! its output has produced.

use crate::locks::Recover;
use std::cell::Cell;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::agent::{self, AgentState};
use crate::app::AppEvent;
use crate::graphics::{Advance, Chunk, PaneGraphics, Scanner};
use crate::layout::PaneId;

const SCROLLBACK_LINES: usize = 10_000;

/// What bytes the user typed mean for the line they are writing (#9379):
/// `Some(true)` begins or carries one on, `Some(false)` ends it, `None`
/// leaves it as it was.
///
/// Enter sends the line. Esc, Ctrl+C and Ctrl+U throw it away in every
/// shell and agent we know of, so they end it too. Everything else is
/// taken for writing — we cannot see the program's input line, so erring
/// towards "a line is going" is the safe side: it only ever delays a
/// message, while the other way round garbles what somebody wrote.
pub fn draft_after(bytes: &[u8]) -> Option<bool> {
    if bytes.is_empty() {
        return None;
    }
    if bytes.iter().any(|b| matches!(b, b'\r' | b'\n')) {
        return Some(false);
    }
    match bytes {
        b"\x1b" | b"\x03" | b"\x15" => Some(false),
        _ => Some(true),
    }
}

/// How many characters the line being written holds after `bytes`, from
/// `before` of them (#1367): `None` when that cannot be told any more.
///
/// Counted are the characters typed and the ones Backspace takes back, so
/// that a line written and deleted again to its start ends the draft. Before,
/// it held the pane's mail for half an hour (`DRAFT_HOLDS`) where imkr
/// cannot see the input line. Anything that moves the cursor or deletes more
/// than one character (an arrow, Ctrl+W, a bracketed paste) makes the count
/// unknown, and then only the old rules end the draft: wrongly taking a line
/// for empty would type a message into the middle of it.
pub fn draft_length(before: Option<usize>, bytes: &[u8]) -> Option<usize> {
    let mut length = before?;
    for &byte in bytes {
        match byte {
            0x7f | 0x08 => length = length.saturating_sub(1),
            // UTF-8 continuation bytes belong to the character before.
            0x80..=0xbf => {}
            0x20.. => length += 1,
            _ => return None,
        }
    }
    Some(length)
}

/// How long a line the user began but never sent holds messages back
/// (#9379). Half an hour is far longer than anybody writes a sentence, and
/// short enough that a stray key does not cut a pane off from its mail for
/// the rest of the day.
const DRAFT_HOLDS: Duration = Duration::from_secs(30 * 60);

/// How long after a key the screen of a pane is not taken at its word
/// about its input line (idea #641): the program has not drawn it yet.
/// Measured in the test world: a paste typed in and an `imkr send` right
/// after it, and the second saw an empty line — Claude Code had not drawn
/// the paste — and sent both. Two seconds is far longer than any redraw
/// and far shorter than anybody waits between two deliberate sends.
const KEYS_SETTLE: Duration = Duration::from_secs(2);

/// How many characters of what was typed in have to be on the screen for
/// it to count as still standing in the input line (`shows_text`).
const SHOWN_TAIL: usize = 40;

/// How many of the prompts an agent took are kept per pane (#1307). Only
/// the ones since a message was typed in matter, and between two ticks an
/// agent takes one or two: a handful is plenty, and they are never read
/// after the message they prove has been answered for.
const PROMPTS_KEPT: usize = 8;

/// Whether the end of `typed` still stands in `screen`, a piece of the
/// screen: that is what an Enter the program swallowed looks like (#9379).
///
/// Compared with neither whitespace nor box drawing, because the input
/// line of an agent is a framed box that wraps long text: the end of a
/// path can come out as `keeper-post.m│` and `│d` on the next line.
/// Anything less forgiving finds nothing, and then a stuck message stays
/// stuck. The other way round costs nothing: a wrong match only sends one
/// more Enter into an agent whose input line nobody has touched.
pub fn shows_text(screen: &str, typed: &str) -> bool {
    let bare = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '\u{2500}'..='\u{257f}' | '>'))
            .collect()
    };
    let all = bare(typed);
    let from = all.chars().count().saturating_sub(SHOWN_TAIL);
    let tail: String = all.chars().skip(from).collect();
    !tail.is_empty() && bare(screen).contains(&tail)
}

/// Whether `typed` still stands in the input line on `screen` (#1373):
/// in the framed input box where the agent draws one (`input_box`), else in
/// its bottom `lines` rows.
///
/// Only the box, because the rows above it are the conversation: Claude
/// Code echoes a prompt it took right there (`❯ [imkr message …] …`), and
/// its dim suggestion of a next prompt stands in the box itself. Both
/// were taken for the message still waiting to be sent, and an idle agent
/// that fires no hook then got no mail all night (10.11.2026, the bee
/// mail-klassifizierung, 7.5 hours).
pub fn still_shown(screen: &crate::term::Parser, typed: &str, lines: usize) -> bool {
    match input_box(screen) {
        Some(standing) => shows_text(&standing, typed),
        None => shows_text(&agent::tail(screen, lines), typed),
    }
}

/// The characters an agent puts in front of its input line: Claude Code
/// `❯` (older versions `>`), Codex `›`.
const INPUT_PROMPTS: &[char] = &['❯', '>', '›'];

/// Box drawing around an agent's input line, cut off its rows.
const INPUT_FRAME: &[char] = &['│', '┃'];

/// What stands in the framed input line an agent draws at the bottom of
/// its screen (idea #641), `None` where there is none to be seen.
///
/// Claude Code draws it between two rules (`────`, older versions a box
/// `╭──╮ … ╰──╯`), the first row starting with `❯`. Measured on Claude
/// Code in a terminal: what somebody wrote there comes in plain cells,
/// the suggestion an empty line shows (`Try "write a test for app.rs"`)
/// in dim ones (SGR 2) — so dim cells do not count, or every fresh agent
/// would look as if somebody had written in it.
///
/// `None` is "cannot tell", not "empty": a program that draws no such box
/// (vim, a question dialog, an agent we do not know) is left to whoever
/// asks. The bottom-most box wins, the one being written in.
pub fn input_box(screen: &crate::term::Parser) -> Option<String> {
    input_box_in(&screen_rows(screen, true)).map(|(_, _, written)| written)
}

/// Each row of `screen` as written, dim cells as blanks when `dim_blank`.
fn screen_rows(screen: &crate::term::Parser, dim_blank: bool) -> Vec<String> {
    let (rows, cols) = screen.size();
    (0..rows)
        .map(|row| {
            (0..cols)
                .filter_map(|col| screen.cell(row, col))
                .filter(|cell| !cell.is_wide_continuation())
                .map(|cell| {
                    if dim_blank && cell.dim() {
                        " ".to_owned()
                    } else {
                        cell.contents()
                    }
                })
                .collect::<String>()
                .replace('\u{a0}', " ")
        })
        .collect()
}

/// The bottom-most framed input line in `text` (`input_box`): the row of
/// its upper rule and what stands in it.
fn input_box_in(text: &[String]) -> Option<(usize, usize, String)> {
    let rule = |row: &str| {
        let row = row.trim();
        row.chars().filter(|&c| c == '─').count() >= 10
            && row
                .chars()
                .all(|c| matches!(c, '─' | '╭' | '╮' | '╰' | '╯'))
    };
    let rules: Vec<usize> = (0..text.len()).filter(|&i| rule(&text[i])).collect();
    let unframed = |row: &str| -> String {
        row.trim()
            .trim_start_matches(INPUT_FRAME)
            .trim_end_matches(INPUT_FRAME)
            .trim()
            .to_owned()
    };
    rules.windows(2).rev().find_map(|pair| {
        let (top, bottom) = (pair[0], pair[1]);
        let inside: Vec<String> = text[top + 1..bottom].iter().map(|r| unframed(r)).collect();
        let first = inside.first()?;
        let written = first.strip_prefix(INPUT_PROMPTS)?;
        let mut lines = vec![written.trim().to_owned()];
        lines.extend(inside[1..].iter().cloned());
        Some((top, bottom, lines.join("\n").trim().to_owned()))
    })
}

/// How much of what an agent last said `last_said` passes on.
const LAST_SAID: usize = 240;

/// The rows `last_said` joins at most: the end of a paragraph, not a page.
const LAST_SAID_ROWS: usize = 4;

/// What the agent on `screen` said last, on one line (#1538): the last
/// paragraph above its input line, for a keeper told that a bee stopped.
///
/// Above the input line, not the bottom of the screen: under Claude Code's
/// box stand only its footer rows (`⏵⏵ bypass permissions on`), which say
/// nothing about the work. The status paragraph Claude Code leaves above
/// the box (`✻ Crunched for 1m 32s · done 2:59 PM · 1 shell still
/// running`, with `⎿ Tip:` rows under it) is skipped whole: in a narrow
/// pane it wraps, and skipping its rows one by one let the wrapped end
/// through as if the agent had said it (found on the first real report).
/// Where there is no box, the bottom of the screen it is.
pub fn last_said(screen: &crate::term::Parser) -> Option<String> {
    let (paragraphs, _) = above_and_below(screen);
    let said = paragraphs.into_iter().find(|p| !status_row(&p[0]))?;
    let tail = &said[said.len().saturating_sub(LAST_SAID_ROWS)..];
    let line = tail.join(" ");
    let line = line
        .trim_start_matches(['●', '⏺'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if line.is_empty() {
        return None;
    }
    let mut cut: String = line.chars().take(LAST_SAID).collect();
    if line.chars().count() > LAST_SAID {
        cut.push('…');
    }
    Some(cut)
}

/// The background jobs an agent on `screen` still has running (#1538),
/// as it names them: `1 shell, 1 monitor`. Claude Code says so in its
/// status paragraph (`· 1 shell, 1 monitor still running`) and in its
/// footer (`· 1 shell, 1 monito`, cut to the width). An agent with one
/// waits for it and goes on by itself; it is not done.
pub fn background_jobs(screen: &crate::term::Parser) -> Option<String> {
    let (paragraphs, footer) = above_and_below(screen);
    let status = paragraphs
        .first()
        .filter(|p| status_row(&p[0]))
        .map(|p| p.join(" "));
    status
        .into_iter()
        .chain(footer)
        .find_map(|text| jobs_in(&text))
}

/// Whether `screen` shows the agent at work (#1538): Claude Code's
/// spinner row, a word and `…` (`✢ Finagling… (10s)`), right above its
/// input line. A turn it takes up by itself — a background job ended —
/// fires no hook until it calls a tool, so its reported state still says
/// idle while it works; its keeper was told "done" with an old line.
pub fn shows_working(screen: &crate::term::Parser) -> bool {
    let (paragraphs, _) = above_and_below(screen);
    paragraphs
        .first()
        .and_then(|p| status_rest(&p[0]))
        .is_some_and(|rest| rest.starts_with('…') || rest.starts_with("..."))
}

/// The paragraphs above the input box, the nearest first, each as its
/// rows without frame; and the rows under the box (its footer).
fn above_and_below(screen: &crate::term::Parser) -> (Vec<Vec<String>>, Vec<String>) {
    let rows = screen_rows(screen, false);
    let boxed = input_box_in(&screen_rows(screen, true));
    let (end, footer) = boxed.map_or((rows.len(), Vec::new()), |(top, bottom, _)| {
        (top, rows[bottom + 1..].to_vec())
    });
    let frame: &[char] = &['│', '╭', '╮', '╰', '╯', '─', '┃'];
    let bare = |row: &str| row.trim().trim_matches(frame).trim().to_owned();
    // A row the terminal wrapped goes on in the next: one line, joined
    // without a space (`backgrou` `nd agent`). A row only as wide as the
    // pane does not.
    let last = screen.size().1.saturating_sub(1);
    let mut lines: Vec<String> = Vec::new();
    let mut goes_on = false;
    for (i, row) in rows[..end].iter().enumerate() {
        match lines.last_mut() {
            Some(line) if goes_on => line.push_str(row),
            _ => lines.push(row.clone()),
        }
        goes_on = screen.cell(i as u16, last).is_some_and(|c| c.wraps());
    }
    let mut paragraphs = Vec::new();
    let mut block: Vec<String> = Vec::new();
    for row in lines.iter().rev().map(|r| bare(r)) {
        if row.is_empty() || row.chars().all(|c| frame.contains(&c)) {
            if !block.is_empty() {
                block.reverse();
                paragraphs.push(std::mem::take(&mut block));
            }
            continue;
        }
        block.push(row);
    }
    if !block.is_empty() {
        block.reverse();
        paragraphs.push(block);
    }
    (paragraphs, footer)
}

/// Whether `row` begins Claude Code's status paragraph: a spinner glyph,
/// one word, then `…` while it works or ` for <time>` when it is done
/// (`✢ Finagling… (10s)`, `✻ Crunched for 1m 32s`) — any verb, it picks
/// a new one each turn.
fn status_row(row: &str) -> bool {
    status_rest(row).is_some_and(|rest| {
        rest.starts_with('…') || rest.starts_with("...") || rest.starts_with(" for ")
    })
}

/// What follows the glyph and the verb of a row that may be Claude
/// Code's status row: `… (10s)` or ` for 1m 32s`.
fn status_rest(row: &str) -> Option<&str> {
    let mut chars = row.chars();
    if !chars
        .next()
        .is_some_and(|c| ['✻', '✽', '✢', '✳', '✶', '✺', '·', '*'].contains(&c))
    {
        return None;
    }
    let rest = chars.as_str().trim_start();
    let word = rest
        .find(|c: char| !c.is_alphabetic())
        .unwrap_or(rest.len());
    (word > 0).then(|| &rest[word..])
}

/// The jobs named in one of Claude Code's `·`-separated status texts:
/// the part that begins with a count and names a shell, monitor, task,
/// agent or job.
fn jobs_in(text: &str) -> Option<String> {
    text.split('·').find_map(|part| {
        let part = part.split_whitespace().collect::<Vec<_>>().join(" ");
        // `still running` may be split by the wrap: `st` `ill running`.
        let end = part
            .char_indices()
            .find(|&(i, _)| part[i..].replace(' ', "").starts_with("stillrunning"))
            .map_or(part.len(), |(i, _)| i);
        let part = part[..end].trim();
        let counted = part.starts_with(|c: char| c.is_ascii_digit());
        let named = ["shell", "monitor", "task", "agent", "job"]
            .iter()
            .any(|w| part.contains(w));
        (counted && named).then(|| part.to_owned())
    })
}

pub struct Pane {
    id: PaneId,
    parser: Arc<Mutex<crate::term::Parser>>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    size: (u16, u16),
    last_output: Arc<Mutex<Instant>>,
    /// Images the program shows with the kitty graphics protocol.
    pub graphics: Arc<Mutex<PaneGraphics>>,
    /// Hyperlinks the program marked with OSC 8, the newest last.
    links: Arc<Mutex<Vec<crate::links::Link>>>,
    /// What the shell's integration (OSC 133) told about its commands.
    shell: Arc<Mutex<Shell>>,
    /// The agent state the program reported with `imkr status`.
    pub reported: Option<AgentState>,
    /// How often the agent has said it took an input line (its
    /// `UserPromptSubmit` hook). Counts up only; the one proof that what
    /// imkr typed here really went off (#9379).
    pub prompts: u64,
    /// The prompts the agent said it took, newest last, with the count it
    /// had when it took each. `Pane::prompts` alone cannot say whether a
    /// *particular* message went off — an agent raises it with
    /// continuations of its own (#1307) — so what it took is kept here and
    /// compared against what was typed. Only the newest `PROMPTS_KEPT`.
    pub submitted: Vec<(u64, String)>,
    /// Why its hook said the agent failed, e.g. "limit reached".
    pub failure: Option<String>,
    /// The agent's session id from its hooks, e.g. for `claude --resume`.
    pub session: Option<String>,
    /// The agent's transcript, from its hooks, and what it tells (read
    /// again whenever the file changed, at that time).
    pub transcript: Option<PathBuf>,
    pub meta: Option<(crate::agent::Meta, std::time::SystemTime)>,
    /// A name the user gave the pane, shown instead of the program.
    pub name: Option<String>,
    /// Whether the question on the screen was answered: input came while it
    /// was shown. Cleared once no question is shown anymore.
    answered: Cell<bool>,
    /// When the user last typed here without having sent the line yet
    /// (`note_typed`): while a line is begun, a message typed in would end
    /// up in the middle of it and the Enter after it would send the lot
    /// (#9379).
    draft: Cell<Option<Instant>>,
    /// How many characters that line holds, as far as the keys tell
    /// (`draft_length`); `None` once they no longer do.
    draft_length: Cell<Option<usize>>,
    /// When imkr last typed text in here without Enter (`imkr send
    /// --no-enter`, the tmux shim), see `typed_lately`.
    keyed: Cell<Option<Instant>>,
    /// When the user last typed anything here at all, Enter included: a
    /// second Enter must never go into a pane somebody has touched since
    /// (#9379).
    typed: Cell<Option<Instant>>,
    /// When imkr last typed into this pane's input line while what stood
    /// there was its own: seen empty, or filled by imkr before (idea #641,
    /// `note_filled`). With `typed` it is what lets `imkr send --clear`
    /// tell a line imkr filled from one a person wrote. Kept only while
    /// this server runs: after a restart or `imkr update` it is gone, and
    /// a line counts as nobody's — not cleared.
    filled: Cell<Option<Instant>>,
    /// Whether this pane came over from another server process — `imkr
    /// update` or a window moved here (`from_handover`): what imkr typed
    /// into it before that, this process does not know (`filled` does not
    /// travel), and `imkr send --clear` has to say so (idea #641).
    came_over: bool,
    /// Whether this pane's agent fetches its messages itself through its
    /// own hook (`Request::TakeMail`): then nothing is ever typed in. Set
    /// by the first hook call that asked, cleared when its session ends.
    pub takes_mail: bool,
    /// Messages handed to this pane's agent through its own hook that it
    /// has not yet shown it acted on (#1313). `take_mail` takes them out
    /// of the mailbox — that is what makes the delivery exactly once — so
    /// until the agent has reported anything at all after the hand-over,
    /// this is the only copy there is. Whoever ends the agent on purpose
    /// puts them back.
    pub handed: Vec<crate::protocol::Mail>,
    events: Sender<AppEvent>,
    /// The thread reading the pty, while it runs.
    reader: Option<Reader>,
    /// The process went to another session with the pty: it is not ended
    /// with the pane.
    released: bool,
    /// Connections showing this pane elsewhere (`imkr attach-pane`): they
    /// get its output as read, unchanged.
    taps: Taps,
    /// For a pane showing one of another machine: the agent running there
    /// and its state, as imkr there tells (`links::Piece::Remote`).
    remote: Arc<Mutex<Option<(String, AgentState)>>>,
    /// The accounts its agents use, by agent (`claude`, `codex`), when not
    /// `standard`: what its shell started with, or switched to since.
    pub accounts: std::collections::BTreeMap<String, String>,
    /// Which subscription or provider its agent runs on, for its frame:
    /// `alice`, `Ollama`; set by `App::name_accounts`.
    pub shown_account: Option<String>,
    /// Its notepad (`Ctrl+B t`), saved with the pane.
    pub notes: Vec<crate::persist::Note>,
}

/// How much of its history a tapped pane sends first.
const TAPPED_HISTORY: usize = 2000;

/// See `Pane::taps`. Bounded: a tap that falls this far behind is cut off,
/// rather than holding up the pane or filling memory.
type Taps = Arc<Mutex<Vec<Tap>>>;

/// See `Pane::tap`.
struct Tap {
    /// The connection, see `Pane::untap`.
    id: u64,
    out: std::sync::mpsc::SyncSender<Vec<u8>>,
    /// Only watches: the pane keeps its size and answers its program.
    watch: bool,
}

impl Tap {
    fn send(&self, bytes: &[u8]) -> bool {
        self.out.try_send(bytes.to_vec()).is_ok()
    }
}
const TAP_BACKLOG: usize = 1024;

/// A finished command: where its output starts and ends, its exit code.
type Finished = ((usize, u16), (usize, u16), Option<i32>);

/// The commands of a shell with integration (OSC 133): whether one runs,
/// and where the output of the last one is, as (absolute row, column).
#[derive(Default)]
struct Shell {
    /// The shell sends marks at all.
    seen: bool,
    /// Commands finished so far.
    finished: u64,
    /// Where the output of the command running now starts.
    running: Option<(usize, u16)>,
    /// The last finished: its output and exit code.
    last: Option<Finished>,
    /// Where the prompt ends and the command line begins (`B`), while the
    /// shell waits for one: what stands from here to the cursor is what
    /// somebody wrote and has not sent (idea #641).
    prompt: Option<(usize, u16)>,
}

impl Shell {
    fn mark(&mut self, mark: char, exit: Option<i32>, at: (usize, u16)) {
        self.seen = true;
        match mark {
            'A' => self.prompt = None,
            'B' => self.prompt = Some(at),
            'C' => {
                self.prompt = None;
                self.running = Some(at);
            }
            'D' => {
                // A `D` without `C` is the first prompt's: no command ran.
                if let Some(from) = self.running.take() {
                    self.last = Some((from, at, exit));
                    self.finished += 1;
                }
            }
            _ => {}
        }
    }
}

/// The thread reading a pane's pty, and the way to stop it.
struct Reader {
    /// Written to, or closed, to stop the thread.
    stop: File,
    thread: JoinHandle<()>,
}

/// What to run in a new pane and where.
pub struct Spawn<'a> {
    pub id: PaneId,
    pub rows: u16,
    pub cols: u16,
    /// Start here, or in the server's directory without it.
    pub cwd: Option<&'a Path>,
    /// Run this, or the user's shell when empty.
    pub command: &'a [String],
    /// The server socket, handed to the program so `imkr` finds it.
    pub socket: &'a Path,
    /// The accounts its agents use, see `account`: their environment is
    /// the shell's.
    pub accounts: &'a std::collections::BTreeMap<String, String>,
}

/// Where `tmux` for the panes lives while the tmux shim is on, see `tmux`.
static TMUX_SHIM: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

pub fn set_tmux_shim(dir: Option<PathBuf>) {
    *TMUX_SHIM.lock_ok() = dir;
}

impl Pane {
    /// Starts `spawn.command` in a new pty. Output is fed into the VT parser
    /// on a background thread, which sends `AppEvent::PtyOutput` after every
    /// chunk and `AppEvent::PtyExited(id)` at EOF.
    pub fn spawn(spawn: Spawn, events: Sender<AppEvent>) -> Result<Self> {
        Self::spawn_after(spawn, &[], events)
    }

    /// `spawn` with `before` fed into the terminal first, e.g. the history
    /// from before a restart.
    pub fn spawn_after(spawn: Spawn, before: &[u8], events: Sender<AppEvent>) -> Result<Self> {
        let id = spawn.id;
        let rows = spawn.rows.max(1);
        let cols = spawn.cols.max(1);

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("failed to open pty")?;

        let mut cmd = if spawn.command.is_empty() {
            CommandBuilder::new_default_prog()
        } else {
            CommandBuilder::from_argv(spawn.command.iter().map(Into::into).collect())
        };
        match spawn.cwd {
            Some(cwd) => {
                anyhow::ensure!(
                    cwd.is_dir(),
                    "pane directory {} does not exist or is not a directory",
                    cwd.display()
                );
                cmd.cwd(cwd);
            }
            _ => {
                if let Ok(cwd) = std::env::current_dir() {
                    cmd.cwd(cwd);
                }
            }
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("IMKR", "1");
        cmd.env("IMKR_PANE", id.to_string());
        cmd.env("IMKR_SOCKET", spawn.socket);
        // Each agent's account: the one chosen for this session, else the
        // default (`imkr account default`). Noted in the pane as it started,
        // so a default set later does not rename what already runs. One
        // logged out since gives way to the default, so that an agent
        // resumed here does not start at a login screen.
        let mut accounts = spawn.accounts.clone();
        if let Ok(store) = crate::account::Store::here() {
            for tool in crate::account::TOOLS {
                let name = accounts
                    .get(*tool)
                    .filter(|name| !store.find(tool, name).is_some_and(|a| store.login_dead(&a)))
                    .cloned()
                    .unwrap_or_else(|| store.default_of(tool));
                if let Some(account) = store.find(tool, &name) {
                    // Claude Code's "belongs to another account" answered
                    // ahead for the user's own accounts (#11110). Not from
                    // unit tests: their panes see the user's real store.
                    if !cfg!(test) {
                        let _ = store.approve_moves(&account);
                    }
                    for (key, value) in store.env(&account) {
                        cmd.env(key, value);
                    }
                }
                if name == crate::account::STANDARD {
                    accounts.remove(*tool);
                } else {
                    accounts.insert((*tool).to_owned(), name);
                }
            }
        }
        if let Some(dir) = TMUX_SHIM.lock_ok().clone() {
            // What tmux sets: its socket, server pid and session.
            let tmux = format!("{},{},0", spawn.socket.display(), std::process::id());
            cmd.env("TMUX", tmux);
            cmd.env("TMUX_PANE", format!("%{id}"));
            let path = std::env::var("PATH").unwrap_or_default();
            cmd.env("PATH", format!("{}:{path}", dir.display()));
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .context("failed to spawn shell")?;
        // Drop our copy of the slave side, so the reader sees EOF once the
        // child exits.
        drop(pair.slave);
        let mut pane = Self::start(id, (rows, cols), pair.master, child, before, events)?;
        pane.accounts = accounts;
        Ok(pane)
    }

    /// Takes over the pane the server before `imkr update` ran, see
    /// `upgrade`.
    pub fn adopt(
        id: PaneId,
        from: &crate::upgrade::HandoverPane,
        events: Sender<AppEvent>,
    ) -> Result<Self> {
        let child = crate::upgrade::AdoptedChild::new(from.pid);
        Self::from_handover(id, from, Box::new(child), events)
    }

    /// Takes over a pane another session moved here, whose process stays
    /// that session's child.
    pub fn take_over(
        id: PaneId,
        from: &crate::upgrade::HandoverPane,
        events: Sender<AppEvent>,
    ) -> Result<Self> {
        let child = crate::upgrade::ForeignChild::new(from.pid);
        Self::from_handover(id, from, Box::new(child), events)
    }

    fn from_handover(
        id: PaneId,
        from: &crate::upgrade::HandoverPane,
        child: Box<dyn Child + Send + Sync>,
        events: Sender<AppEvent>,
    ) -> Result<Self> {
        use crate::upgrade::{AdoptedMaster, replay};
        // SAFETY: the descriptor was handed over for this pane only.
        let master = unsafe { AdoptedMaster::from_raw_fd(from.fd) };
        let size = (from.rows.max(1), from.cols.max(1));
        let before = replay(&from.history, &from.screen, size.0);
        let mut pane = Self::start(id, size, Box::new(master), child, &before, events)?;
        pane.reported = from.reported;
        pane.failure = from.failure.clone();
        pane.transcript = from.transcript.clone();
        // Mail its agent has not shown it acted on travels, unlike
        // `takes_mail`: dropping it would drop a message (#1313).
        pane.handed = from.handed.clone();
        pane.came_over = true;
        pane.parser.lock_ok().set_title(from.title.clone());
        *pane.remote.lock_ok() = from.remote.clone();
        // What it wrote was read before the handover: the pane is not busy
        // just because it was taken over.
        if let Some(long_ago) = Instant::now().checked_sub(Duration::from_secs(60)) {
            *pane.last_output.lock_ok() = long_ago;
        }
        Ok(pane)
    }

    /// What `imkr update` hands over for this pane: the pty, the process
    /// and what the screen shows. `None` if the pty has no descriptor.
    pub fn handover(&self) -> Option<crate::upgrade::HandoverPane> {
        let fd = self.master.as_raw_fd()?;
        let pid = self.child.process_id()?;
        let history_len = self.history_len();
        let (rows, cols) = self.size;
        let history = if history_len == 0 {
            String::new()
        } else {
            self.text((0, 0), (history_len - 1, cols))
        };
        let mut parser = self.parser.lock_ok();
        let offset = parser.screen().scrollback();
        parser.screen_mut().set_scrollback(0);
        let screen = parser.screen().state_formatted();
        parser.screen_mut().set_scrollback(offset);
        Some(crate::upgrade::HandoverPane {
            fd,
            pid,
            rows,
            cols,
            history,
            screen,
            reported: self.reported,
            failure: self.failure.clone(),
            transcript: self.transcript.clone(),
            title: parser.screen().title(),
            remote: self.remote_agent(),
            takes_mail: self.takes_mail,
            handed: self.handed.clone(),
        })
    }

    /// Reads the pty in the background into the terminal state, which starts
    /// with `before` fed in.
    fn start(
        id: PaneId,
        (rows, cols): (u16, u16),
        master: Box<dyn MasterPty + Send>,
        child: Box<dyn Child + Send + Sync>,
        before: &[u8],
        events: Sender<AppEvent>,
    ) -> Result<Self> {
        // A copy of the master rather than portable-pty's writer: that one
        // types Ctrl+D when dropped, which ends a shell whose pane moved to
        // another session. Closing a pane ends its process with SIGHUP anyway.
        let writer: Box<dyn Write + Send> = match master.as_raw_fd() {
            // SAFETY: the master stays open while it is borrowed here.
            Some(fd) => Box::new(File::from(
                unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?,
            )),
            None => master.take_writer()?,
        };
        let mut parser = crate::term::Parser::new(rows, cols, SCROLLBACK_LINES);
        parser.process(before);
        let mut pane = Self {
            id,
            parser: Arc::new(Mutex::new(parser)),
            master,
            writer,
            child,
            size: (rows, cols),
            last_output: Arc::new(Mutex::new(Instant::now())),
            graphics: Arc::new(Mutex::new(PaneGraphics::default())),
            links: Arc::new(Mutex::new(Vec::new())),
            shell: Arc::new(Mutex::new(Shell::default())),
            reported: None,
            failure: None,
            session: None,
            transcript: None,
            meta: None,
            name: None,
            answered: Cell::new(false),
            prompts: 0,
            submitted: Vec::new(),
            draft: Cell::new(None),
            draft_length: Cell::new(Some(0)),
            keyed: Cell::new(None),
            typed: Cell::new(None),
            filled: Cell::new(None),
            came_over: false,
            takes_mail: false,
            handed: Vec::new(),
            events,
            reader: None,
            released: false,
            taps: Arc::default(),
            remote: Arc::default(),
            accounts: Default::default(),
            shown_account: None,
            notes: Vec::new(),
        };
        pane.read_on()?;
        Ok(pane)
    }

    /// Starts the thread that reads the pty into the terminal state. It
    /// sends `AppEvent::PtyOutput` after every chunk and
    /// `AppEvent::PtyExited` at the end, unless `stop_reading` stopped it.
    pub fn read_on(&mut self) -> Result<()> {
        if self.reader.is_some() {
            return Ok(());
        }
        let id = self.id;
        let mut reader = self.master.try_clone_reader()?;
        let pty = self.master.as_raw_fd();
        // Where the terminal's answers to the program go: the cursor
        // position, colours or size it asked for.
        let mut answer_to: Option<File> = pty.and_then(|fd| {
            // SAFETY: the master stays open while the reader runs.
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
            fd.try_clone_to_owned().ok().map(File::from)
        });
        let (wake, stop) = stop_pipe()?;
        let reader_parser = Arc::clone(&self.parser);
        let reader_last_output = Arc::clone(&self.last_output);
        let reader_graphics = Arc::clone(&self.graphics);
        let reader_links = Arc::clone(&self.links);
        let reader_shell = Arc::clone(&self.shell);
        let reader_taps = Arc::clone(&self.taps);
        let reader_remote = Arc::clone(&self.remote);
        let events = self.events.clone();
        let thread = thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                let mut scanner = Scanner::default();
                let mut copies = crate::clipboard::Osc52Scanner::default();
                let mut hyperlinks = crate::links::LinkScanner::default();
                let mut open: Option<(String, (usize, u16))> = None;
                loop {
                    // Stopped: the pty is someone else's from here on, not a
                    // byte more is read.
                    if let Some(pty) = pty
                        && !wait_readable(pty, wake.as_raw_fd())
                    {
                        return;
                    }
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            for copy in copies.feed(&buf[..n]) {
                                let _ = events.send(AppEvent::Clipboard(copy));
                            }
                            let mut parser = reader_parser.lock_ok();
                            for chunk in scanner.feed(&buf[..n]) {
                                match chunk {
                                    Chunk::Text(text) => {
                                        // Clearing the screen clears its images.
                                        let all = find_bytes(&text, b"\x1b[3J");
                                        if all || find_bytes(&text, b"\x1b[2J") {
                                            let history = history_len(&mut parser);
                                            reader_graphics
                                                .lock()
                                                .unwrap()
                                                .clear_screen(history, all);
                                        }
                                        for piece in hyperlinks.feed(&text) {
                                            let cursor = |parser: &mut crate::term::Parser| {
                                                let history = history_len(parser);
                                                let (row, col) = parser.screen().cursor_position();
                                                (history + usize::from(row), col)
                                            };
                                            match piece {
                                                crate::links::Piece::Text(text) => {
                                                    parser.process(&text);
                                                }
                                                crate::links::Piece::Start(url) => {
                                                    open = Some((url, cursor(&mut parser)));
                                                }
                                                crate::links::Piece::End => {
                                                    let Some((url, from)) = open.take() else {
                                                        continue;
                                                    };
                                                    let to = cursor(&mut parser);
                                                    let mut links = reader_links.lock_ok();
                                                    links.push(crate::links::Link {
                                                        url,
                                                        from,
                                                        to,
                                                    });
                                                    let over = links
                                                        .len()
                                                        .saturating_sub(crate::links::KEPT);
                                                    links.drain(..over);
                                                }
                                                crate::links::Piece::Remote { agent, state } => {
                                                    *reader_remote.lock_ok() =
                                                        AgentState::from_name(&state)
                                                            .filter(|_| !agent.is_empty())
                                                            .map(|state| (agent, state));
                                                }
                                                crate::links::Piece::Mark(mark, exit) => {
                                                    let at = cursor(&mut parser);
                                                    reader_shell
                                                        .lock()
                                                        .unwrap()
                                                        .mark(mark, exit, at);
                                                }
                                            }
                                        }
                                    }
                                    Chunk::Graphics(body) => {
                                        let history = history_len(&mut parser);
                                        let (row, col) = parser.screen().cursor_position();
                                        let cursor = (history + usize::from(row), col);
                                        let advance =
                                            reader_graphics.lock_ok().handle(&body, cursor);
                                        // The cursor moves past a shown image, as it
                                        // does in the terminals that draw it.
                                        if let Some(Advance { cols, rows }) = advance {
                                            let down =
                                                "\n".repeat(usize::from(rows.saturating_sub(1)));
                                            parser
                                                .process(format!("{down}\x1b[{cols}C").as_bytes());
                                        }
                                    }
                                }
                            }
                            let answers = parser.answers();
                            // Under the parser's lock, so a new tap gets
                            // everything after the screen it was sent.
                            let tapped = {
                                let mut taps = reader_taps.lock_ok();
                                taps.retain(|tap| tap.send(&buf[..n]));
                                taps.iter().any(|tap| !tap.watch)
                            };
                            drop(parser);
                            // A tapped pane's terminal is the one showing it,
                            // which answers itself.
                            if !answers.is_empty()
                                && !tapped
                                && let Some(out) = &mut answer_to
                            {
                                let _ = out.write_all(&answers);
                            }
                            *reader_last_output.lock_ok() = Instant::now();
                            if events.send(AppEvent::PtyOutput).is_err() {
                                return;
                            }
                        }
                    }
                }
                // An empty chunk tells taps the pane ended, rather than
                // that they were cut off.
                for tap in reader_taps.lock_ok().drain(..) {
                    let _ = tap.send(&[]);
                }
                let _ = events.send(AppEvent::PtyExited(id));
            })?;
        self.reader = Some(Reader { stop, thread });
        Ok(())
    }

    /// Shows the pane elsewhere: the bytes that draw its history and
    /// screen as they are now, and a receiver for everything it outputs
    /// from then on.
    /// See `Tap::watch`.
    pub fn tap(&self, id: u64, watch: bool) -> (Vec<u8>, std::sync::mpsc::Receiver<Vec<u8>>) {
        let (tx, rx) = std::sync::mpsc::sync_channel(TAP_BACKLOG);
        let parser = self.parser.lock_ok();
        let mut out = Vec::new();
        let history = parser.history_len();
        let (_, cols) = parser.size();
        for abs in history.saturating_sub(TAPPED_HISTORY)..history {
            if let Some((text, wrapped)) = parser.abs_row(abs, 0, cols) {
                out.extend_from_slice(text.trim_end().as_bytes());
                if !wrapped {
                    out.extend_from_slice(b"\r\n");
                }
            }
        }
        out.extend_from_slice(&parser.state_formatted());
        self.taps.lock_ok().push(Tap { id, out: tx, watch });
        drop(parser);
        (out, rx)
    }

    /// Whether the pane is shown elsewhere, see `tap`; its size is then
    /// that of the terminal showing it.
    pub fn tapped(&self) -> bool {
        self.taps.lock_ok().iter().any(|tap| !tap.watch)
    }

    /// Drops the tap of connection `id` once it is gone, rather than when
    /// the next output finds no one listening: until then the pane would
    /// keep the size of a terminal that no longer shows it.
    pub fn untap(&self, id: u64) {
        self.taps.lock_ok().retain(|tap| tap.id != id);
    }

    /// Rows and columns.
    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Stops reading the pty and waits until the reader is done, so the
    /// terminal state holds everything read and nothing more comes in.
    pub fn stop_reading(&mut self) {
        if let Some(Reader { mut stop, thread }) = self.reader.take() {
            let _ = stop.write_all(&[1]);
            let _ = thread.join();
        }
    }

    /// Lets the process go on without this pane: it is not ended when the
    /// pane is dropped, but still waited for, so it does not linger as a
    /// zombie once it exits.
    pub fn release(&mut self) {
        self.stop_reading();
        self.released = true;
        let mut child = std::mem::replace(
            &mut self.child,
            Box::new(crate::upgrade::AdoptedChild::new(0)),
        );
        let _ = thread::Builder::new()
            .name("released-child".into())
            .spawn(move || {
                let _ = child.wait();
            });
    }

    /// The process in the foreground of this pane, e.g. the shell, or nvim
    /// started from it.
    pub(crate) fn foreground_pid(&self) -> Option<u32> {
        self.master
            .process_group_leader()
            .map(|pid| pid as u32)
            .or_else(|| self.child.process_id())
    }

    /// Whether the pane's own shell is in front, nothing started from it.
    pub fn shell_in_front(&self) -> bool {
        self.child.process_id().is_some() && self.foreground_pid() == self.child.process_id()
    }

    /// Ends what runs in front of the shell (SIGTERM to its process
    /// group), e.g. an agent to start again in another account. False when
    /// the shell itself is in front.
    pub fn stop_foreground(&self) -> bool {
        let (Some(group), Some(shell)) = (self.foreground_pid(), self.child.process_id()) else {
            return false;
        };
        if group == shell {
            return false;
        }
        // SAFETY: kill only sends a signal.
        unsafe { libc::kill(-(group as libc::pid_t), libc::SIGTERM) == 0 }
    }

    /// The command line of the foreground process.
    pub fn foreground_argv(&self) -> Vec<String> {
        let Some(pid) = self.foreground_pid() else {
            return Vec::new();
        };
        std::fs::read(format!("/proc/{pid}/cmdline"))
            .map(|raw| {
                raw.split(|b| *b == 0)
                    .filter(|arg| !arg.is_empty())
                    .map(|arg| String::from_utf8_lossy(arg).into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// What the agent in this pane is doing, `None` without an agent.
    pub fn agent_state(&self) -> Option<AgentState> {
        if let Some((_, state)) = self.remote_agent() {
            return Some(state);
        }
        let argv = self.foreground_argv();
        let since = self.last_output.lock_ok().elapsed();
        let asking = agent::question_for(&argv, self.screen().screen()).is_some();
        if !asking {
            self.answered.set(false);
        }
        let failed =
            since >= agent::QUIET_ERROR && agent::failure(self.screen().screen()).is_some();
        agent::state(
            &argv,
            self.reported,
            since,
            asking
                && (agent::agent_name(&argv).as_deref() == Some("codex") || !self.answered.get()),
            failed,
        )
    }

    /// The shell's commands as its integration tells them: whether it has
    /// one, how many finished, whether one runs, and the output and exit
    /// code of the last.
    pub fn last_command(&self) -> serde_json::Value {
        let (seen, finished, running, last) = {
            let shell = self.shell.lock_ok();
            (
                shell.seen,
                shell.finished,
                shell.running.is_some(),
                shell.last,
            )
        };
        let (output, exit) = match last {
            // Up to the cell before the mark: `text` takes its end with it.
            Some((from, (row, col), exit)) if (row, col) > from => {
                let end = match col {
                    0 => (row - 1, self.size.1),
                    col => (row, col - 1),
                };
                (self.text(from, end).trim_end().to_owned(), exit)
            }
            Some((_, _, exit)) => (String::new(), exit),
            None => (String::new(), None),
        };
        serde_json::json!({
            "integration": seen,
            "finished": finished,
            "running": running,
            "exit": exit,
            "output": output,
        })
    }

    /// Why the pane counts as an agent in its state, or as none, step by
    /// step, for `imkr explain`.
    pub fn explain(&self) -> serde_json::Value {
        let argv = self.foreground_argv();
        let found = agent::agent_match(&argv);
        let since = self.last_output.lock_ok().elapsed();
        let phrase = agent::question_for(&argv, self.screen().screen());
        let state = self.agent_state();
        let why = if argv.is_empty() {
            "no foreground process found".to_owned()
        } else if found.is_none() && agent::is_shell(&argv) {
            match argv.get(1).filter(|arg| !arg.starts_with('-')) {
                Some(script) => {
                    let name = script.rsplit('/').next().unwrap_or(script);
                    format!(
                        "a shell runs the script {name}, which is no agent imkr knows; \
                         add \"{name}\" to `extra_agents` in the config if it is one"
                    )
                }
                None => "a shell runs in the foreground: no agent".to_owned(),
            }
        } else if found.as_ref().is_some_and(|(name, _)| name == "codex") && phrase.is_some() {
            "Codex shows live dialog controls: blocked, including while redrawing".to_owned()
        } else if let Some(reported) = self.reported {
            format!(
                "its hooks reported {} (`imkr status`), that wins",
                reported.name()
            )
        } else if found.is_none() {
            let name = argv[0].rsplit('/').next().unwrap_or(&argv[0]);
            format!(
                "{name} is no agent imkr knows; add \"{name}\" to `extra_agents` in the config if it is one"
            )
        } else if since < agent::ACTIVE {
            format!("it wrote output {} ms ago: working", since.as_millis())
        } else if phrase.is_some() && !self.answered.get() {
            "quiet, and a question is on the screen: blocked".to_owned()
        } else if phrase.is_some() {
            "quiet; the question on the screen was answered already: idle".to_owned()
        } else {
            "quiet, no question on the screen: idle".to_owned()
        };
        serde_json::json!({
            "argv": argv,
            "agent": found.as_ref().map(|(name, _)| name),
            "known_by": found.map(|(_, by)| by),
            "reported": self.reported.map(AgentState::name),
            "quiet_ms": since.as_millis() as u64,
            "question": phrase,
            "answered": self.answered.get(),
            "session": self.session,
            "transcript": self.transcript,
            "state": state.map(AgentState::name),
            "why": why,
        })
    }

    /// Notes input from the user or another agent: a question on the screen
    /// counts as answered.
    pub fn note_input(&self) {
        if agent::asks_question(self.screen().screen()) {
            self.answered.set(true);
        }
    }

    /// Notes what the user typed here, to hold messages back while a line
    /// is begun and not sent (`draft_after`, #9379).
    pub fn note_typed(&self, bytes: &[u8]) {
        match draft_after(bytes) {
            Some(true) => {
                let before = if self.drafting() {
                    self.draft_length.get()
                } else {
                    Some(0)
                };
                let length = draft_length(before, bytes);
                self.draft_length.set(length);
                // Deleted back to its start: no line is being written.
                if length == Some(0) {
                    self.draft.set(None);
                } else {
                    self.draft.set(Some(Instant::now()));
                }
            }
            Some(false) => {
                self.draft.set(None);
                self.draft_length.set(Some(0));
            }
            None => return,
        }
        self.typed.set(Some(Instant::now()));
    }

    /// Notes a prompt the agent said it took (`UserPromptSubmit`), so that
    /// a typed message can be proven to have gone off (#1307).
    pub fn note_prompt(&mut self, prompt: Option<String>) {
        self.prompts += 1;
        if let Some(prompt) = prompt {
            let seen = self.prompts;
            self.submitted.push((seen, prompt));
            let over = self.submitted.len().saturating_sub(PROMPTS_KEPT);
            self.submitted.drain(..over);
        }
    }

    /// Whether this pane's agent says what it takes, so that the prompts
    /// themselves can be compared instead of only counted (#1307). An
    /// agent that only ever raised the count cannot be asked that way.
    pub fn says_prompts(&self) -> bool {
        !self.submitted.is_empty()
    }

    /// When the user last typed anything here, Enter included.
    pub fn last_typed(&self) -> Option<Instant> {
        self.typed.get()
    }

    /// Notes that imkr typed into the input line here (idea #641): `ours`
    /// when what stood there before was its own (seen empty, or filled by
    /// imkr itself), so that the line is still nothing but imkr's.
    /// Otherwise — typed after somebody's text with `--append`, or into a
    /// line imkr cannot see — the line is nobody's any more.
    pub fn note_filled(&self, ours: bool) {
        self.filled.set(ours.then(Instant::now));
    }

    /// When imkr last filled the input line here while it was its own
    /// (`note_filled`), `None` when it did not or the line stopped being
    /// its own.
    pub fn filled(&self) -> Option<Instant> {
        self.filled.get()
    }

    /// Whether this pane came over from another server process (`imkr
    /// update`, a moved window), see `came_over`.
    pub fn came_over(&self) -> bool {
        self.came_over
    }

    /// Whether the end of `text` still stands at the bottom of the screen,
    /// in the program's input line: that is what an Enter the program
    /// swallowed looks like (#9379). Compared without any whitespace, so a
    /// line the program wrapped still matches.
    pub fn shows_tail(&self, text: &str, lines: usize) -> bool {
        still_shown(self.screen().screen(), text, lines)
    }

    /// Notes that imkr typed `text` in here, sent with Enter or not, for
    /// `typed_lately`.
    pub fn note_keyed(&self, text: &str, enter: bool) {
        if enter {
            self.keyed.set(None);
        } else if !text.is_empty() {
            self.keyed.set(Some(Instant::now()));
        }
    }

    /// Whether keys that may have left something in the input line came in
    /// so lately that the screen may not show them yet (`KEYS_SETTLE`):
    /// typed by imkr without Enter, or by hand in a line not sent.
    pub fn typed_lately(&self) -> bool {
        let lately = |at: Option<Instant>| at.is_some_and(|at| at.elapsed() < KEYS_SETTLE);
        lately(self.keyed.get()) || (self.drafting() && lately(self.typed.get()))
    }

    /// What stands, unsent, in the input line of the program here (idea
    /// #641): `Some("")` when it is seen to be empty, `None` when imkr
    /// cannot see it.
    ///
    /// A shell waiting at its prompt goes first, from its own marks (OSC
    /// 133 `B` to the cursor): the box an agent drew before it ended may
    /// still stand above the prompt and says nothing any more. Up to the
    /// cursor, not the end of the row — zsh shows a suggestion after it
    /// that nobody has taken. Otherwise the framed box of an agent
    /// (`input_box`).
    ///
    /// `None` lets `imkr send` through unchecked (`app::send_hold`).
    /// Measured on 19.11.2026 in a test world on top of v0.21.112, each
    /// with text typed into it and then `send --clear`:
    ///
    /// | program                                   | seen? |
    /// |-------------------------------------------|-------|
    /// | Claude Code 2.1.328                       | yes   |
    /// | zsh with the user's own config            | NO: sends no OSC 133 at all in a pane, only OSC 2 and 7 |
    /// | zsh with `imkr shell-integration zsh`     | yes since 0.21.140 (B at the end of `PS1`, #642), measured 09.12.2026; before NO: A, C and D, never B |
    /// | bash with `imkr shell-integration bash`    | yes since 0.21.140, measured 09.12.2026 |
    /// | bash without config                       | NO: no marks |
    /// | nvim                                      | NO: no input line to find |
    /// | Codex 0.170.0                             | NOT HERE: no rules; `app::input_standing` reads it with `codex_composer` (#1339) — measured yes, also `--clear` |
    ///
    /// Claude Code's older box (`╭─ │ > │ ╰─`) is a
    /// unit test from its old look, not measured live. pi: not measured.
    pub fn input_line(&self) -> Option<String> {
        let prompt = self.shell.lock_ok().prompt;
        if let Some(from) = prompt {
            let mut parser = self.parser.lock_ok();
            let history = history_len(&mut parser);
            let (row, col) = parser.screen().cursor_position();
            let cursor = (history + usize::from(row), col);
            if cursor <= from {
                return Some(String::new());
            }
            // `text_between` takes its end cell with it.
            let end = match cursor.1 {
                0 => (cursor.0 - 1, parser.size().1),
                col => (cursor.0, col - 1),
            };
            return Some(text_between(&mut parser, from, end).trim().to_owned());
        }
        input_box(&self.screen())
    }

    /// Whether the user began a line here and has not sent it yet, so that
    /// a message must wait. A line nobody has touched for `DRAFT_HOLDS`
    /// does not hold anything back any more: a single stray key must not
    /// stop an agent from ever being reached again.
    pub fn drafting(&self) -> bool {
        self.draft
            .get()
            .is_some_and(|at| at.elapsed() < DRAFT_HOLDS)
    }

    /// The name to show for this pane: the agent, else the foreground program.
    /// The agent running on another machine that this pane shows, see
    /// The account its agent runs in, when not `standard`.
    pub fn account(&self) -> Option<String> {
        self.accounts.get(&self.program()?).cloned()
    }

    /// What the sidebar tells about its agent: model and context, and the
    /// account when not `standard`.
    /// What the program says it does, from its terminal title: Claude
    /// Code puts a summary of its task there. Spinners and the like in
    /// front are cut off; a title that only names the program is none.
    pub fn title(&self) -> String {
        let title = self.parser.lock_ok().title().unwrap_or_default();
        clean_title(&title, self.program().as_deref())
    }

    pub fn meta_label(&self) -> String {
        let parts: Vec<String> = self
            .meta()
            .map(crate::agent::Meta::label)
            .into_iter()
            .chain(self.account())
            .collect();
        parts.join(" · ")
    }

    /// `remote`.
    pub fn remote_agent(&self) -> Option<(String, AgentState)> {
        self.remote.lock_ok().clone()
    }

    /// Tells the terminals showing this pane elsewhere what runs in it.
    pub fn tell_taps(&self, bytes: &[u8]) {
        let _parser = self.parser.lock_ok();
        self.taps.lock_ok().retain(|tap| tap.send(bytes));
    }

    pub fn program(&self) -> Option<String> {
        if let Some((agent, _)) = self.remote_agent() {
            return Some(agent);
        }
        let argv = self.foreground_argv();
        if let Some(agent) = agent::agent_name(&argv) {
            return Some(agent);
        }
        let first = argv.first()?;
        Some(
            first
                .rsplit('/')
                .next()
                .unwrap_or(first)
                .trim_start_matches('-')
                .to_owned(),
        )
    }

    /// Why the agent stopped: what its hook said, or the error at the
    /// bottom of its screen.
    pub fn failure_reason(&self) -> &str {
        self.failure
            .as_deref()
            .or_else(|| agent::failure(self.screen().screen()))
            .unwrap_or("error")
    }

    /// The working directory of the program in the foreground of this pane,
    /// e.g. the shell, or nvim started from it. Read from `/proc`, so Linux
    /// only. `None` when that directory is gone: `/proc` then names it
    /// `… (deleted)`, and a popup or pane started there failed with "pane
    /// directory … does not exist".
    pub fn cwd(&self) -> Option<PathBuf> {
        let pid = self.foreground_pid()?;
        std::fs::read_link(format!("/proc/{pid}/cwd"))
            .ok()
            .filter(|dir| dir.is_dir())
    }

    /// How far the view is scrolled back into the history, 0 when the live
    /// screen is shown.
    pub fn scroll_offset(&self) -> usize {
        self.parser.lock_ok().screen().scrollback()
    }

    /// Scrolls the view by `lines`, positive into the history. The offset is
    /// clamped to the history there is.
    pub fn scroll(&mut self, lines: isize) {
        let mut parser = self.parser.lock_ok();
        let screen = parser.screen_mut();
        let offset = screen.scrollback().saturating_add_signed(lines);
        screen.set_scrollback(offset);
    }

    pub fn scroll_to(&mut self, offset: usize) {
        self.parser
            .lock()
            .unwrap()
            .screen_mut()
            .set_scrollback(offset);
    }

    /// The number of lines in the history above the live screen.
    pub fn history_len(&self) -> usize {
        history_len(&mut self.parser.lock_ok())
    }

    /// The text from `start` to `end` inclusive, both as (absolute row,
    /// column), where absolute row 0 is the oldest line of the history.
    /// Lines wrapped by the terminal are joined, trailing spaces dropped.
    pub fn text(&self, start: (usize, u16), end: (usize, u16)) -> String {
        text_between(&mut self.parser.lock_ok(), start, end)
    }

    /// The text of `count` rows from absolute row `first` on, trailing
    /// blanks cut: what a view of the pane shows.
    pub fn rows_from(&self, first: usize, count: usize) -> Vec<String> {
        let parser = self.parser.lock_ok();
        let (_, cols) = parser.size();
        (first..first + count)
            .map(|abs| {
                parser
                    .abs_row(abs, 0, cols)
                    .map(|(text, _)| text.trim_end().to_owned())
                    .unwrap_or_default()
            })
            .collect()
    }

    /// Every row of history and screen as text, by absolute row, for search.
    pub fn rows_text(&self) -> Vec<String> {
        let parser = self.parser.lock_ok();
        let (rows, cols) = parser.size();
        let total = parser.history_len() + usize::from(rows);
        (0..total)
            .map(|abs| {
                parser
                    .abs_row(abs, 0, cols)
                    .map(|(text, _)| text.trim_end().to_owned())
                    .unwrap_or_default()
            })
            .collect()
    }

    /// The visible screen as text, or the last `lines` lines of history and
    /// screen together.
    pub fn read(&self, lines: Option<usize>) -> String {
        let Some(lines) = lines else {
            return self.screen().screen().contents();
        };
        let history = self.history_len();
        let (rows, cols) = self.screen().screen().size();
        let total = history + usize::from(rows);
        // The last lines with something on them: the empty rows under the
        // prompt do not count.
        let all = self.text((0, 0), (total - 1, cols));
        let all: Vec<&str> = all.trim_end().lines().collect();
        all[all.len().saturating_sub(lines)..].join("\n")
    }

    /// The link at absolute cell `at`: a hyperlink the program marked, else
    /// a URL written there as text, also one that wraps onto the next row.
    pub fn link_at(&self, at: (usize, u16)) -> Option<String> {
        if let Some(url) = crate::links::link_at(&self.links.lock_ok(), at) {
            return crate::links::openable(url).then(|| url.to_owned());
        }
        let cols = self.size.1;
        let (row, col) = at;
        let mut line = self.text((row, 0), (row, cols));
        // A URL to the end of the row may go on in the next.
        if line.chars().count() >= usize::from(cols) && !line.ends_with(' ') {
            let next = self.text((row + 1, 0), (row + 1, cols));
            line.extend(next.chars().take_while(|c| !c.is_whitespace()));
        }
        crate::links::url_in(&line, usize::from(col))
    }

    /// Reads the transcript again if it changed since, and returns what it
    /// tells.
    pub fn refresh_meta(&mut self) -> Option<&crate::agent::Meta> {
        let path = self.transcript.as_ref()?;
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
        if self.meta.as_ref().is_none_or(|(_, at)| *at != modified)
            && let Some(meta) = crate::agent::transcript_meta(path)
        {
            self.meta = Some((meta, modified));
        }
        self.meta.as_ref().map(|(meta, _)| meta)
    }

    /// What the agent's transcript told last.
    pub fn meta(&self) -> Option<&crate::agent::Meta> {
        self.meta.as_ref().map(|(meta, _)| meta)
    }

    /// When the program last wrote something.
    pub fn last_output(&self) -> Instant {
        *self.last_output.lock_ok()
    }

    pub fn screen(&self) -> MutexGuard<'_, crate::term::Parser> {
        self.parser.lock_ok()
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()?;
        Ok(())
    }

    /// Resizes the pty and the VT screen. A no-op when the size is unchanged.
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if self.size == (rows, cols) {
            return Ok(());
        }
        self.size = (rows, cols);
        let mut parser = self.parser.lock_ok();
        parser.screen_mut().set_size(rows, cols);
        // What watches sees the old size: it connects again for the new.
        self.taps.lock_ok().retain(|tap| !tap.watch);
        drop(parser);
        self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(())
    }
}

/// See `Pane::text`.
fn text_between(
    parser: &mut crate::term::Parser,
    start: (usize, u16),
    end: (usize, u16),
) -> String {
    let (start, end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let (_, cols) = parser.size();
    let mut out = String::new();
    for abs in start.0..=end.0 {
        let from = if abs == start.0 { start.1 } else { 0 };
        let to = if abs == end.0 {
            end.1.saturating_add(1).min(cols)
        } else {
            cols
        };
        let Some((line, wrapped)) = parser.abs_row(abs, from, to) else {
            continue;
        };
        if abs != end.0 && wrapped {
            out.push_str(&line);
        } else {
            out.push_str(line.trim_end());
            if abs != end.0 {
                out.push('\n');
            }
        }
    }
    out
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// The number of lines in the history above the screen.
fn history_len(parser: &mut crate::term::Parser) -> usize {
    parser.history_len()
}

impl Drop for Pane {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A pipe whose write end stops a reader thread waiting on the read end.
/// Both ends are closed on exec.
fn stop_pipe() -> Result<(OwnedFd, File)> {
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills both descriptors, which are then ours.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: as above.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) })
}

/// Waits until the pty has something to read, or has ended. False when
/// `wake` became readable instead, i.e. the reader is to stop.
fn wait_readable(pty: RawFd, wake: RawFd) -> bool {
    let mut fds = [
        libc::pollfd {
            fd: pty,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        // SAFETY: fds is a valid array of two pollfds.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            // Reading tells what is wrong.
            return true;
        }
        if fds[1].revents != 0 {
            return false;
        }
        if fds[0].revents != 0 {
            return true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen of `cols` columns showing `bytes`.
    fn shown(bytes: &str, cols: u16) -> crate::term::Parser {
        let mut parser = crate::term::Parser::new(12, cols, 0);
        parser.process(bytes.as_bytes());
        parser
    }

    /// Claude Code's input line as measured on 19.11.2026: a grey rule, the
    /// row with `❯` and a no-break space, a grey rule, the footer.
    fn claude_box(inside: &str) -> String {
        let rule = "─".repeat(40);
        format!(
            "● done\r\n\r\n\x1b[38;5;244m{rule}\x1b[39m\r\n{inside}\r\n\
             \x1b[38;5;244m{rule}\x1b[39m\r\n  \x1b[38;5;220m⏵⏵ auto mode on\x1b[39m"
        )
    }

    /// A message the agent took stands above its input box, and a dim
    /// suggestion in it: neither is the message still waiting (#1373).
    #[test]
    fn a_message_is_still_there_only_in_the_input_box() {
        let typed =
            "[imkr message from laptop:imker/0] Migration ist durch, mach weiter ab dem Spalt";
        let echoed = format!(
            "❯ {typed}\r\n{}",
            claude_box("❯\u{a0}\x1b[2mMigration ist durch, mach weiter ab dem Spalt\x1b[0m")
        );
        let screen = shown(&echoed, 120);
        assert!(!still_shown(&screen, typed, 8));
        // Standing in the box in plain letters: still there.
        let stuck = shown(&claude_box(&format!("❯\u{a0}{typed}")), 120);
        assert!(still_shown(&stuck, typed, 8));
        // No box to be seen: the bottom rows, as before.
        let bare = shown(&format!("$ {typed}"), 120);
        assert!(still_shown(&bare, typed, 8));
    }

    /// What somebody wrote and did not send is read off the screen (idea
    /// #641), also over several rows, and the suggestion an empty line
    /// shows in dim letters is nobody's text.
    #[test]
    fn the_input_line_of_an_agent_is_read_off_its_screen() {
        // The sentence from 19.11.2026, standing unsent.
        let written = shown(&claude_box("❯\u{a0}Variante B, bau es im Paket"), 60);
        assert_eq!(
            input_box(&written).as_deref(),
            Some("Variante B, bau es im Paket")
        );
        // Empty, with the suggestion of a fresh agent: SGR 2.
        let fresh = shown(
            &claude_box("❯\u{a0}\x1b[2mTry \"write a test for app.rs\"\x1b[0m"),
            60,
        );
        assert_eq!(input_box(&fresh).as_deref(), Some(""));
        // Empty without suggestion, as after the first prompt.
        assert_eq!(
            input_box(&shown(&claude_box("❯\u{a0}"), 60)).as_deref(),
            Some("")
        );
        // Wrapped and over two lines: all of it counts.
        let long = shown(&claude_box("❯\u{a0}zeile eins\r\n  zeile zwei"), 60);
        assert_eq!(input_box(&long).as_deref(), Some("zeile eins\nzeile zwei"));
        // The older box of Claude Code.
        let older = "╭────────────────────────────────╮\r\n\
                     │ > /exit                        │\r\n\
                     ╰────────────────────────────────╯";
        assert_eq!(input_box(&shown(older, 60)).as_deref(), Some("/exit"));
        // Two boxes on the screen: the lower one is being written in.
        let both = format!(
            "{}\r\n{}",
            claude_box("❯\u{a0}old"),
            claude_box("❯\u{a0}new")
        );
        assert_eq!(input_box(&shown(&both, 60)).as_deref(), Some("new"));
    }

    /// A keeper told that a bee stopped gets what the bee said last, not
    /// its footer (#1538, the keeper's condition): under Claude Code's box
    /// stand only `⏵⏵ bypass permissions on` and the like, and above it the
    /// timer row it leaves after a turn.
    #[test]
    fn what_an_agent_said_last_is_read_above_its_input_line() {
        let rule = "─".repeat(40);
        let screen = format!(
            "● Erste Antwort\r\n\r\n● FERTIG. Commit 40ece9c7, 12 Tests\r\n  gruen, nicht gepusht.\r\n\r\n\
             ✻ Cooked for 2m 3s\r\n\r\n{rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ bypass permissions on"
        );
        assert_eq!(
            last_said(&shown(&screen, 60)).as_deref(),
            Some("FERTIG. Commit 40ece9c7, 12 Tests gruen, nicht gepusht.")
        );
        // Without a box: the bottom of the screen.
        assert_eq!(
            last_said(&shown("$ make\r\nall done\r\n", 60)).as_deref(),
            Some("$ make all done")
        );
        // Nothing said at all.
        assert_eq!(last_said(&shown("", 60)), None);
        // A long paragraph is cut, not passed on whole.
        let long = "wort ".repeat(100);
        let said = last_said(&shown(
            &format!("{long}\r\n{rule}\r\n❯\u{a0}\r\n{rule}"),
            60,
        ))
        .unwrap();
        assert!(said.chars().count() <= LAST_SAID + 1, "{said}");
    }

    /// The first real report (#1538) passed on Claude Code's own status
    /// row: in a pane 50 columns wide `✻ Crunched for 1m 32s · done …
    /// still running` wraps, and its second row read as said. The whole
    /// status paragraph is skipped, whatever the verb, tip rows and all —
    /// and the jobs it names are what the agent waits for.
    #[test]
    fn a_wrapped_status_row_is_not_what_an_agent_said() {
        let rule = "─".repeat(50);
        let screen = format!(
            "● Ich warte auf die CI-Meldung.\r\n\r\n\
             ✻ Crunched for 1m 32s · done 2:59 PM · 1 shell, 1 monitor still running\r\n\r\n\
             {rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ bypass permissions on · 1 shell, 1 monito"
        );
        let screen = shown(&screen, 50);
        assert_eq!(
            last_said(&screen).as_deref(),
            Some("Ich warte auf die CI-Meldung.")
        );
        assert_eq!(
            background_jobs(&screen).as_deref(),
            Some("1 shell, 1 monitor")
        );
        // Wrapped inside a word, as at 80 columns with three jobs.
        let split = format!(
            "● Fertig.\r\n\r\n✻ Crunched for 1m 32s · done 2:59 PM · 1 shell, 1 monitor, \
             1 background agent still running\r\n{rule}\r\n❯\u{a0}\r\n{rule}"
        );
        assert_eq!(
            background_jobs(&shown(&split, 80)).as_deref(),
            Some("1 shell, 1 monitor, 1 background agent")
        );
        // A row exactly as wide as the pane is no wrap.
        let full = format!("{}\r\nnext\r\n{rule}\r\n❯\u{a0}\r\n{rule}", "x".repeat(50));
        assert_eq!(
            last_said(&shown(&full, 50)).map(|s| s.ends_with("x next")),
            Some(true)
        );
        // While it works: another verb, a tip under it.
        let working = format!(
            "● Ich lese den Code.\r\n\r\n✢ Finagling… (10s · thought for 5s)\r\n  \
             ⎿  Tip: Share Claude Code and earn usage credits\r\n\r\n\
             {rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ bypass permissions on"
        );
        let working = shown(&working, 50);
        assert_eq!(last_said(&working).as_deref(), Some("Ich lese den Code."));
        assert_eq!(background_jobs(&working), None);
        assert!(shows_working(&working));
        assert!(!shows_working(&screen));
        // Only the footer still names a job, cut to the width.
        let footer = format!(
            "● Fertig.\r\n\r\n{rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ bypass permissions on · 2 shells"
        );
        assert_eq!(
            background_jobs(&shown(&footer, 50)).as_deref(),
            Some("2 shells")
        );
        // A sentence that only begins like one is said, not status.
        let star = format!("* Note (draft): read it\r\n\r\n{rule}\r\n❯\u{a0}\r\n{rule}");
        assert_eq!(
            last_said(&shown(&star, 50)).as_deref(),
            Some("* Note (draft): read it")
        );
    }

    /// Where no agent draws an input line, imkr cannot tell — and says
    /// so with `None` rather than "empty", which would let `send` type
    /// into a line it has never seen.
    #[test]
    fn no_input_line_is_not_an_empty_one() {
        assert_eq!(input_box(&shown("$ ls\r\nsrc target\r\n$ ", 60)), None);
        // Rules alone, as in a table or a markdown view: no prompt, no line.
        let rule = "─".repeat(40);
        let table = format!("{rule}\r\n a  b\r\n{rule}");
        assert_eq!(input_box(&shown(&table, 60)), None);
        // A dialog of the agent instead of its input line.
        let dialog = format!("{rule}\r\n Do you want to proceed?\r\n ❯ 1. Yes\r\n{rule}");
        assert_eq!(input_box(&shown(&dialog, 60)), None);
    }

    /// Text still standing in the input line is found again even where the
    /// program wrapped it over several lines (#9379).
    #[test]
    fn text_still_in_the_input_line_is_found() {
        let message = "Read your briefing and work through it: \
                       /home/x/.local/state/imkr/bees/keeper-post.md";
        // As an agent's input box shows it: framed, and wrapped mid-word.
        let waiting = "╭─────────────────────────────────────────────╮\n\
                       │ > Read your briefing and work through it:   │\n\
                       │ /home/x/.local/state/imkr/bees/keeper-post.m│\n\
                       │ d                                           │\n\
                       ╰─────────────────────────────────────────────╯";
        assert!(shows_text(waiting, message));
        // Sent off: the input box is empty again.
        let empty = "╭─────────────────────────────────────────────╮\n\
                     │ >                                           │\n\
                     ╰─────────────────────────────────────────────╯";
        assert!(!shows_text(empty, message));
        // Only the start of it is left on the screen, not the end.
        assert!(!shows_text("│ > Read your briefing and work   │", message));
        // Nothing was typed: nothing to find.
        assert!(!shows_text(waiting, ""));
    }

    /// While the user writes a line, a message must not be typed in: the
    /// Enter after it would send their half-finished text along (#9379).
    #[test]
    fn a_line_being_written_holds_mail_back() {
        // Writing begins and carries on.
        assert_eq!(draft_after(b"h"), Some(true));
        assert_eq!(draft_after(b"\x7f"), Some(true));
        assert_eq!(draft_after(b"a long pasted text"), Some(true));
        // Enter sends it, however it arrives.
        assert_eq!(draft_after(b"\r"), Some(false));
        assert_eq!(draft_after(b"\n"), Some(false));
        assert_eq!(draft_after(b"two lines\nat once"), Some(false));
        // Esc, Ctrl+C and Ctrl+U throw the line away.
        assert_eq!(draft_after(b"\x1b"), Some(false));
        assert_eq!(draft_after(b"\x03"), Some(false));
        assert_eq!(draft_after(b"\x15"), Some(false));
        // An arrow key (Esc with more) is still writing, not throwing away.
        assert_eq!(draft_after(b"\x1b[D"), Some(true));
        // Nothing typed changes nothing.
        assert_eq!(draft_after(b""), None);
    }

    /// A line written and deleted again with Backspace is no draft (#1367).
    #[test]
    fn a_line_deleted_back_to_its_start_holds_nothing() {
        assert_eq!(draft_length(Some(0), b"hi"), Some(2));
        assert_eq!(draft_length(Some(2), b"\x7f"), Some(1));
        assert_eq!(draft_length(Some(1), b"\x7f\x7f"), Some(0));
        assert_eq!(draft_length(Some(1), b"\x08"), Some(0));
        // A character of more than one byte is one character.
        assert_eq!(draft_length(Some(0), "ä€".as_bytes()), Some(2));
        // Cursor moves, word deletes and pastes cannot be counted.
        assert_eq!(draft_length(Some(3), b"\x1b[D"), None);
        assert_eq!(draft_length(Some(3), b"\x17"), None);
        assert_eq!(draft_length(Some(0), b"\x1b[200~text\x1b[201~"), None);
        // Once unknown, it stays unknown until the line ends.
        assert_eq!(draft_length(None, b"\x7f"), None);
    }

    /// 3 rows of screen, lines "line 0" .. "line 9" written, so 7 lines
    /// went into the history.
    fn parser_with_history() -> crate::term::Parser {
        let mut parser = crate::term::Parser::new(3, 20, 100);
        for i in 0..10 {
            parser.process(format!("line {i}").as_bytes());
            if i < 9 {
                parser.process(b"\r\n");
            }
        }
        parser
    }

    #[test]
    fn history_length_counts_scrolled_off_lines() {
        let mut parser = parser_with_history();
        assert_eq!(history_len(&mut parser), 7);
        assert_eq!(parser.screen().scrollback(), 0);
    }

    #[test]
    fn text_reaches_into_the_history() {
        let mut parser = parser_with_history();
        assert_eq!(text_between(&mut parser, (0, 0), (1, 19)), "line 0\nline 1");
        assert_eq!(
            text_between(&mut parser, (6, 5), (9, 5)),
            "6\nline 7\nline 8\nline 9"
        );
        // Reversed order works too, and the view stays where it was.
        assert_eq!(text_between(&mut parser, (2, 3), (2, 0)), "line");
        assert_eq!(parser.screen().scrollback(), 0);
    }
}

#[cfg(test)]
mod bench {
    #[test]
    #[ignore]
    fn reading_costs() {
        use std::time::Instant;
        let mut data = Vec::new();
        for i in 0..400_000 {
            data.extend_from_slice(
                format!("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx {i}\r\n")
                    .as_bytes(),
            );
        }
        let chunks: Vec<&[u8]> = data.chunks(8192).collect();
        let t = Instant::now();
        let mut parser = crate::term::Parser::new(50, 200, super::SCROLLBACK_LINES);
        for c in &chunks {
            parser.process(c);
        }
        eprintln!(
            "terminal {:?} for {} MB",
            t.elapsed(),
            data.len() / 1_000_000
        );
        let t = Instant::now();
        let mut s = crate::clipboard::Osc52Scanner::default();
        for c in &chunks {
            let _ = s.feed(c);
        }
        eprintln!("osc52 {:?}", t.elapsed());
        let t = Instant::now();
        let mut s = crate::graphics::Scanner::default();
        for c in &chunks {
            let _ = s.feed(c);
        }
        eprintln!("graphics {:?}", t.elapsed());
        let t = Instant::now();
        let mut s = crate::links::LinkScanner::default();
        for c in &chunks {
            let _ = s.feed(c);
        }
        eprintln!("links {:?}", t.elapsed());
        let mut short = Vec::new();
        for i in 0..2_000_000 {
            short.extend_from_slice(format!("{i}\r\n").as_bytes());
        }
        for scrollback in [super::SCROLLBACK_LINES, 1000] {
            let t = Instant::now();
            let mut parser = crate::term::Parser::new(48, 170, scrollback);
            for c in short.chunks(4096) {
                parser.process(c);
            }
            eprintln!(
                "terminal 2M short lines, scrollback {scrollback}: {:?}",
                t.elapsed()
            );
        }
    }
}

/// `title` without what is not words in front (spinners, ✳), empty when
/// all that is left names the program (`Claude Code`, `claude`).
pub fn clean_title(title: &str, program: Option<&str>) -> String {
    let text = title
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim()
        .to_owned();
    let plain = text.to_lowercase();
    let names_program = program.is_some_and(|p| {
        let p = p.to_lowercase();
        plain == p
            || plain
                .strip_prefix(&p)
                .is_some_and(|rest| rest.trim() == "code")
    });
    if names_program || plain == "claude code" {
        String::new()
    } else {
        text
    }
}

#[cfg(test)]
mod title_tests {
    use super::clean_title;

    #[test]
    fn cleans_agent_titles() {
        assert_eq!(
            clean_title("⠐ Fix the archive bug", Some("claude")),
            "Fix the archive bug"
        );
        assert_eq!(clean_title("✳ Claude Code", Some("claude")), "");
        assert_eq!(clean_title("codex", Some("codex")), "");
        assert_eq!(clean_title("  ", Some("claude")), "");
        assert_eq!(clean_title("✶ 3 tests failing", None), "3 tests failing");
    }
}
