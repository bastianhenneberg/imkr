//! A pane: one child process running in a pseudo terminal, plus the VT state
//! its output has produced.

use crate::locks::Recover;
use std::cell::Cell;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::agent::{self, AgentState};
use crate::app::AppEvent;
use crate::codex_turn::{self, Turns};
use crate::conversation::{Asks, Live};
use crate::feed::unix_now;
use crate::graphics::{Advance, Chunk, PaneGraphics};
use crate::layout::PaneId;

mod cut;
mod input;

pub use self::cut::Cut;
pub use input::NotTaken;

const SCROLLBACK_LINES: usize = 10_000;

/// How long a key typed apart (`Pane::write_apart`) waits after the
/// program read what went into the pty before it.
pub const KEY_APART: Duration = Duration::from_millis(20);

/// What bytes the user typed mean for the line they are writing:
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
/// `before` of them: `None` when that cannot be told any more.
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
///. Half an hour is far longer than anybody writes a sentence, and
/// short enough that a stray key does not cut a pane off from its mail for
/// the rest of the day.
const DRAFT_HOLDS: Duration = Duration::from_mins(30);

/// How long after a key the screen of a pane is not taken at its word
/// about its input line: the program has not drawn it yet.
/// Measured in the test world: a paste typed in and an `imkr send` right
/// after it, and the second saw an empty line — Claude Code had not drawn
/// the paste — and sent both. Two seconds is far longer than any redraw
/// and far shorter than anybody waits between two deliberate sends.
const KEYS_SETTLE: Duration = Duration::from_secs(2);

/// How many characters of what was typed in have to be on the screen for
/// it to count as still standing in the input line (`shows_text`).
const SHOWN_TAIL: usize = 40;

/// How many of the prompts an agent took are kept per pane. Only
/// the ones since a message was typed in matter, and between two ticks an
/// agent takes one or two: a handful is plenty, and they are never read
/// after the message they prove has been answered for.
const PROMPTS_KEPT: usize = 8;

/// A prompt an agent said it took.
pub struct Submitted {
    /// `Pane::prompts` with it.
    pub count: u64,
    /// `Pane::turns` when it was taken.
    pub turns: u64,
    pub text: String,
}

/// Whether the end of `typed` still stands in `screen`, a piece of the
/// screen: that is what an Enter the program swallowed looks like.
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

/// Whether `typed` still stands in the input line on `screen`:
/// in the framed input box where the agent draws one (`input_box`), else in
/// its bottom `lines` rows.
///
/// Only the box, because the rows above it are the conversation: Claude
/// Code echoes a prompt it took right there (`❯ [imkr message …] …`), and
/// its dim suggestion of a next prompt stands in the box itself. Both
/// were taken for the message still waiting to be sent, and an idle agent
/// that fires no hook then got no mail all night (one bee waited 7.5 hours).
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
/// its screen, `None` where there is none to be seen.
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
    input_box_in(screen).map(|(_, _, written)| written)
}

/// What stands in Claude Code's own input line, `None` where `screen` shows
/// none, a dialog below it or the line to one of its helpers (`own_box_in`).
pub fn own_input_line(screen: &crate::term::Parser) -> Option<String> {
    own_box_in(screen).map(|(_, _, written)| written)
}

/// Each row of `screen` as its program has written it, also while the user
/// has scrolled up. Dim cells are blanks when `dim_blank`.
fn screen_rows(screen: &crate::term::Parser, dim_blank: bool) -> Vec<String> {
    let (rows, cols) = screen.size();
    (0..rows)
        .map(|row| {
            (0..cols)
                .filter_map(|col| screen.live_cell(row, col))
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

/// Whether `row` is the upper or lower end of a frame.
fn is_rule(row: &str) -> bool {
    let row = row.trim();
    row.chars().filter(|&c| c == '─').count() >= 10
        && row
            .chars()
            .all(|c| matches!(c, '─' | '╭' | '╮' | '╰' | '╯'))
}

/// Whether `row` can be the upper end of Claude Code's input line in a session
/// with a name (`--name`, `/rename`): that stands in it at the right, with one
/// line behind it in 2.1.358 and two in 2.1.233. A long name leaves nothing of
/// the rule before it, and 2.1.233 breaks it: this is then its last row.
fn is_named_rule(row: &str) -> bool {
    let row = row.trim_end();
    let name = row.trim_end_matches('─');
    name.len() < row.len() && name.ends_with(' ') && !name.trim().is_empty()
}

/// Whether the input line between the rows `top` and `bottom` of `text` goes to
/// a helper the user looks at, and not to the agent: Claude Code names the helper
/// in its upper end then, as it does a session. 2.1.358 says so in the empty line
/// (`Message @general-purpose…`), and every version marks another than `main` in
/// its list below. Of more than five helpers it says there how many are not shown:
/// `◯ main    ↑ 2 more`.
fn goes_to_a_helper(text: &[String], top: usize, bottom: usize) -> bool {
    let hint = text[top + 1].trim_start_matches(INPUT_PROMPTS).trim_start();
    let other = |row: &String| {
        let after = row.trim_matches([' ', '❯']).strip_prefix("◯ main");
        after.is_some_and(|rest| rest.is_empty() || rest.trim_start().starts_with('↑'))
    };
    hint.starts_with("Message @") || text[bottom + 1..].iter().any(other)
}

/// The framed input line on `screen` (`input_box`): the rows of its ends and what
/// stands in it. Claude Code's own (`own_box_in`) before any other, for a status
/// line of the user's can look like one; else the bottom-most.
fn input_box_in(screen: &crate::term::Parser) -> Option<(usize, usize, String)> {
    own_box_in(screen).or_else(|| {
        let text = screen_rows(screen, true);
        let rules: Vec<usize> = (0..text.len()).filter(|&i| is_rule(&text[i])).collect();
        let mut pairs = rules.windows(2).rev();
        pairs.find_map(|pair| Some((pair[0], pair[1], written_between(&text, pair[0], pair[1])?)))
    })
}

/// Claude Code's own input line on `screen`, as `input_box_in`. Its ends begin in
/// the first column, and the lower one is the last that does. What the agent or
/// an MCP server draws is indented, as is the status line of the user's that
/// stands below, and a dialog has such an end of its own.
fn own_box_in(screen: &crate::term::Parser) -> Option<(usize, usize, String)> {
    let text = screen_rows(screen, true);
    // The second of each pair is the frame of older versions.
    let upper = |row: &String| row.starts_with(['─', '╭']) && is_rule(row);
    let lower = |row: &String| row.starts_with(['─', '╰']) && is_rule(row);
    let prompts = |row: &str| row.starts_with(INPUT_PROMPTS) || row.starts_with(INPUT_FRAME);
    let last = text.iter().rposition(lower)?;
    // 2.1.233 breaks it too, when it broke the name.
    let broken = text[..last].iter().rev().take_while(|row| lower(row));
    let bottom = last - broken.count();
    let top = (0..bottom)
        .rev()
        .find(|&i| upper(&text[i]) || (is_named_rule(&text[i]) && prompts(&text[i + 1])))?;
    let named = is_named_rule(&text[top]);
    if !prompts(&text[top + 1])
        || (named && goes_to_a_helper(&screen_rows(screen, false), top, bottom))
    {
        return None;
    }
    Some((top, bottom, written_between(&text, top, bottom)?))
}

/// What stands in the input line between the rows `top` and `bottom`, `None`
/// where none begins there.
fn written_between(text: &[String], top: usize, bottom: usize) -> Option<String> {
    let unframed = |row: &String| -> String {
        row.trim()
            .trim_start_matches(INPUT_FRAME)
            .trim_end_matches(INPUT_FRAME)
            .trim()
            .to_owned()
    };
    let inside: Vec<String> = text[top + 1..bottom].iter().map(unframed).collect();
    let mut lines = vec![inside.first()?.strip_prefix(INPUT_PROMPTS)?.trim()];
    lines.extend(inside[1..].iter().map(String::as_str));
    Some(lines.join("\n").trim().to_owned())
}

/// What `shows_its_question` saw last, how long ago, and what was so then: after
/// which output, with which state by the hooks.
#[derive(Clone, Copy)]
struct Looked {
    at: Instant,
    output: Instant,
    reported: Option<AgentState>,
    shows: bool,
}

/// How long that holds while the screen changes. An agent at work draws all the
/// time, and a look at a pane of 200x50 takes over a millisecond: ten times a
/// second in each of ten panes is more than a tenth of a processor.
const LOOK_AGAIN: Duration = Duration::from_millis(500);

/// How many questions of a turn are kept: more than ever wait at once.
const ASKED_KEPT: usize = 16;

/// How much of what an agent last said `last_said` passes on.
const LAST_SAID: usize = 240;

/// The rows `last_said` joins at most: the end of a paragraph, not a page.
const LAST_SAID_ROWS: usize = 4;

/// What the agent on `screen` said last, on one line: the last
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
    in_a_line(tail.join(" ").trim_start_matches(['●', '⏺']))
}

/// `text` in one line, as much of it as a note to a keeper has room for.
pub fn in_a_line(text: &str) -> Option<String> {
    let line = crate::plain::line(text);
    if line.is_empty() {
        return None;
    }
    let mut cut: String = line.chars().take(LAST_SAID).collect();
    if line.chars().count() > LAST_SAID {
        cut.push('…');
    }
    Some(cut)
}

/// The background jobs an agent on `screen` still has running,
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

/// Whether `screen` shows the agent at work: Claude Code's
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

/// Whether Claude Code holds a dialog back right over its input line, as a
/// line is begun there: nothing in it is chosen yet, and it takes the keys as
/// soon as that line is sent or emptied. Its last row says so, `Send or clear
/// your message to answer · ctrl+s to stash`, also where a low pane shows no
/// more of it than that (2.1.358).
pub fn holds_a_dialog_back(screen: &crate::term::Parser) -> bool {
    const SAYS: &str = "clear your message to answer";
    /// Room behind it for the key of `to stash`, which can be another.
    const KEY: usize = 40;
    let boxed = input_box_in(screen);
    if boxed.is_none() {
        return false;
    }
    let (paragraphs, _) = around(screen, boxed);
    let Some(nearest) = paragraphs.first() else {
        return false;
    };
    let words = nearest.join(" ");
    let end = words.rfind(SAYS).map(|at| &words[at + SAYS.len()..]);
    end.is_some_and(|rest| rest.chars().count() <= KEY)
}

/// What stands in a composer, without its mark.
fn bare(composer: &str) -> &str {
    composer.strip_prefix('›').unwrap_or(composer).trim()
}

/// Whether a blocked agent on `screen` works again: its spinner runs
/// (`shows_working`) and nothing on its screen asks — no question, no
/// dialog for rights. A spinner never outweighs a dialog that shows
/// (Bug #1820).
pub fn works_unasked(screen: &crate::term::Parser) -> bool {
    shows_working(screen)
        && !agent::asks_question(screen)
        && agent::asks_for_rights(screen).is_none()
}

/// `imkr explain`'s reason for an agent whose hooks reported `reported`
/// and that is shown `state`: the hooks win unless its screen says
/// otherwise (`agent::past_its_turn`). `ended_unsaid`: its screen did already
/// (`Pane::end_question`).
fn hooks_why(reported: AgentState, state: Option<AgentState>, ended_unsaid: bool) -> String {
    if ended_unsaid && state == Some(AgentState::Idle) {
        return "its hooks reported blocked (`imkr status`), but its input line is empty and no \
                dialog is open: idle"
            .into();
    }
    let said = format!("its hooks reported {} (`imkr status`)", reported.name());
    match state {
        Some(AgentState::Working) if reported != AgentState::Working => {
            format!("{said}, but its spinner runs above its input line: working")
        }
        Some(AgentState::Blocked) if reported != AgentState::Blocked => {
            format!("{said}, but a question of its own is open on its screen: blocked")
        }
        Some(AgentState::Background) => {
            format!("{said}, but it names jobs of its own still running: background")
        }
        _ => format!("{said}, that wins"),
    }
}

/// The paragraphs above the input box, the nearest first, each as its
/// rows without frame; and the rows under the box (its footer).
fn above_and_below(screen: &crate::term::Parser) -> (Vec<Vec<String>>, Vec<String>) {
    around(screen, input_box_in(screen))
}

/// `above_and_below` for the input box that is there (`input_box_in`).
fn around(
    screen: &crate::term::Parser,
    boxed: Option<(usize, usize, String)>,
) -> (Vec<Vec<String>>, Vec<String>) {
    let rows = screen_rows(screen, false);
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
        goes_on = u16::try_from(i)
            .ok()
            .and_then(|i| screen.cell(i, last))
            .is_some_and(|c| c.wraps());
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
    /// What waits to be written to the program, see `input`.
    input: Arc<input::Input>,
    /// The thread writing it, while the pty is this pane's.
    writer: Option<input::Writer>,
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
    /// Since when its agent, blocked by what its hooks said, is seen with
    /// nothing open and nothing begun (`App::end_questions`).
    pub rests_since: Option<Instant>,
    /// It is not its hooks that said idle, but its screen (`end_question`).
    pub ended_unsaid: bool,
    /// How often the agent has said it took an input line (its
    /// `UserPromptSubmit` hook). Counts up only; the one proof that what
    /// imkr typed here really went off.
    pub prompts: u64,
    /// Its agent said it started (`SessionStart`) and has taken no prompt
    /// since. What it showed before — the shell, an update check, its
    /// first screen — looked like work and was none: an agent that goes
    /// quiet now has started, it is not done (`App::no_turn_yet`).
    pub fresh_start: bool,
    /// Something reached its agent: a prompt it said it took, input imkr
    /// typed in that it took (`App::check_entered`), Enter from the user
    /// while it was in front, or it came over from another server and its
    /// past is not known here. Until then, going quiet after output is no
    /// turn ending — a bee whose briefing never arrived was reported
    /// done (`App::no_turn_yet`).
    addressed: Cell<bool>,
    /// The prompts the agent said it took, newest last. `Pane::prompts`
    /// alone cannot say whether a *particular* message went off — an agent
    /// raises it with continuations of its own — so what it took is kept
    /// here and compared against what was typed. Only the newest
    /// `PROMPTS_KEPT`.
    pub submitted: Vec<Submitted>,
    /// How many turns the agent has said it ended (its `Stop` and
    /// `StopFailure` hooks). Counts up only: whoever waits for the end of a
    /// turn sees one that was over before they looked (`imkr msg --wait`).
    pub turns: u64,
    /// Which of them ended last in a failure, counted by `turns`: the state
    /// shown may be the next turn's.
    pub failed_turn: Option<u64>,
    /// Why its hook said the agent failed, e.g. "limit reached".
    pub failure: Option<String>,
    /// The agent's session id from its hooks, e.g. for `claude --resume`.
    pub session: Option<String>,
    /// How many hook reports named a session so far: a report of the same
    /// id as before is still news, e.g. after `claude --resume` (the Wabe).
    pub session_reports: u64,
    /// The agent's transcript, from its hooks, and what it tells.
    pub transcript: Option<PathBuf>,
    pub conversation: Live,
    meta: Option<crate::agent::Meta>,
    /// What its agent asked in this turn, by its hooks, the last one last;
    /// `conversation::shown` has the one that waits.
    pub asked: Vec<Asks>,
    looked: Cell<Option<Looked>>,
    /// A name the user gave the pane, shown instead of the program.
    pub name: Option<String>,
    /// Whether the question on the screen was answered: input came while it
    /// was shown. Cleared once no question is shown anymore.
    answered: Cell<bool>,
    /// When the user last typed here without having sent the line yet
    /// (`note_typed`): while a line is begun, a message typed in would end
    /// up in the middle of it and the Enter after it would send the lot
    ///.
    draft: Cell<Option<Instant>>,
    /// How many characters that line holds, as far as the keys tell
    /// (`draft_length`); `None` once they no longer do.
    draft_length: Cell<Option<usize>>,
    /// When imkr last typed text in here without Enter (`imkr send
    /// --no-enter`, the tmux shim), see `typed_lately`.
    keyed: Cell<Option<Instant>>,
    /// When the user last typed anything here at all, Enter included: a
    /// second Enter must never go into a pane somebody has touched since
    ///.
    typed: Cell<Option<Instant>>,
    /// See `touched`.
    touched: Cell<Option<Instant>>,
    /// When imkr last typed into this pane's input line while what stood
    /// there was its own: seen empty, or filled by imkr before (`note_filled`). With `typed` it is what lets `imkr send --clear`
    /// tell a line imkr filled from one a person wrote. Kept only while
    /// this server runs: after a restart or `imkr update` it is gone, and
    /// a line counts as nobody's — not cleared.
    filled: Cell<Option<Instant>>,
    /// Whether this pane came over from another server process — `imkr
    /// update` or a window moved here (`from_handover`): what imkr typed
    /// into it before that, this process does not know (`filled` does not
    /// travel), and `imkr send --clear` has to say so.
    came_over: bool,
    /// Whether this pane's agent fetches its messages itself through its
    /// own hook (`Request::TakeMail`): then nothing is ever typed in. Set
    /// by the first hook call that asked, cleared when its session ends.
    pub takes_mail: bool,
    /// What it sent to a Codex in it, and the turn that is its own.
    pub codex: Turns,
    /// Messages handed to this pane's agent through its own hook that it
    /// has not yet shown it acted on. `take_mail` takes them out
    /// of the mailbox — that is what makes the delivery exactly once — so
    /// until the agent has reported anything at all after the hand-over,
    /// this is the only copy there is. Whoever ends the agent on purpose
    /// puts them back.
    pub handed: Vec<crate::protocol::Mail>,
    events: Sender<AppEvent>,
    /// The thread reading the pty, while it runs.
    reader: Option<Reader>,
    /// Where the last reader stopped.
    cut: Cut,
    /// The process went to another session with the pty: it is not ended
    /// with the pane.
    released: bool,
    /// Connections showing this pane elsewhere (`imkr attach-pane`): they
    /// get its output as read, unchanged.
    taps: Taps,
    /// Phones showing this pane at their own size (`Request::Fit`), each
    /// until its lease runs out; see `hold`.
    holds: Vec<Hold>,
    /// The size the pane had before the first hold, given back when the
    /// last one goes.
    held_from: Option<(u16, u16)>,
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

/// A phone showing the pane at its size, see `Pane::hold`.
struct Hold {
    holder: String,
    rows: u16,
    cols: u16,
    until: Instant,
}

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
    /// somebody wrote and has not sent.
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

/// Whether a pane's shell waits for a command line (`Pane::at_prompt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    /// It does: its line editor or integration shows it.
    Shown,
    /// It asks for a key or a password: nothing typed may go there.
    Asks,
    /// Its terminal reads lines: a shell still starting, or one without a
    /// line editor at its prompt.
    Unknown,
}

/// The thread reading a pane's pty, and the way to stop it.
struct Reader {
    /// Written to, or closed, to stop the thread.
    stop: File,
    thread: JoinHandle<Cut>,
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
        let (rows, cols) = crate::term::at_least(spawn.rows, spawn.cols);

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
                    // ahead for the user's own accounts. Not from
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
        let mut pane = Self::new(id, (rows, cols), pair.master, child, before, events)?;
        pane.accounts = accounts;
        pane.read_on()?;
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
        let size = crate::term::at_least(from.rows, from.cols);
        let before = replay(&from.history, &from.screen, size.0);
        let mut pane = Self::new(id, size, Box::new(master), child, &before, events)?;
        if size != (from.rows, from.cols) {
            pane.fit_pty()?;
        }
        pane.cut = from.cut.clone().unwrap_or_else(Cut::unknown);
        pane.go_on_within(from.history_rows);
        if let Some(images) = &from.images {
            let history = pane.history_len();
            pane.graphics = Arc::new(Mutex::new(images.graphics(from.history_rows, history)));
        }
        pane.reported = from.reported;
        pane.failure.clone_from(&from.failure);
        pane.asked = from.asked();
        pane.transcript.clone_from(&from.transcript);
        pane.turns = from.turns;
        pane.failed_turn = from.failed_turn;
        // Mail its agent has not shown it acted on travels, unlike
        // `takes_mail`: dropping it would drop a message.
        pane.handed.clone_from(&from.handed);
        pane.came_over = true;
        match &from.codex {
            Some(codex) => pane.codex.clone_from(codex),
            None if pane.shows_codex() => pane.forget_reports(),
            None => {}
        }
        pane.addressed.set(true);
        pane.parser.lock_ok().set_title(from.title.clone());
        (*pane.remote.lock_ok()).clone_from(&from.remote);
        // What it wrote was read before the handover: the pane is not busy
        // just because it was taken over.
        if let Some(long_ago) = Instant::now().checked_sub(Duration::from_secs(60)) {
            *pane.last_output.lock_ok() = long_ago;
        }
        // Last: what it reads goes on from all of the above.
        pane.read_on()?;
        Ok(pane)
    }

    /// Takes the session `from`'s server knew. Before 0.21.229 a Codex's could
    /// be that of another pane (#2079): its next prompt tells the right one.
    pub fn keep_session(&mut self, session: Option<String>, from: &crate::upgrade::HandoverPane) {
        self.session = session.filter(|_| from.codex.is_some() || !self.shows_codex());
    }

    /// Brings the terminal state to where `cut` left off. That counted its
    /// rows with `history_rows` above the screen.
    fn go_on_within(&mut self, history_rows: usize) {
        let mut parser = self.parser.lock_ok();
        parser.process(self.cut.sequence.bytes());
        let now = history_len(&mut parser);
        if let Some((url, (row, _))) = &mut self.cut.open {
            parser.set_link(Some(url));
            *row = (*row + now).saturating_sub(history_rows);
        }
    }

    /// What `imkr update` hands over for this pane: the pty, the process
    /// and what the screen shows. `None` if the pty has no descriptor.
    ///
    /// Stops reading and writing first (`read_on` starts both again if the
    /// handover does not happen): what was read after the screen was taken
    /// would be lost, left in the pty it is the next server's to read. Gives
    /// the descriptor back blocking, the way older servers read it.
    pub fn handover(&mut self) -> Option<crate::upgrade::HandoverPane> {
        let fd = self.master.as_raw_fd()?;
        let pid = self.child.process_id()?;
        self.stop_reading();
        if let Err(e) = input::set_nonblocking(fd, false) {
            eprintln!("pane {}: its pty stays non-blocking: {e}", self.id);
        }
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
            asks: None,
            asked: self.asked.clone(),
            transcript: self.transcript.clone(),
            turns: self.turns,
            failed_turn: self.failed_turn,
            title: parser.screen().title(),
            remote: self.remote_agent(),
            takes_mail: self.takes_mail,
            handed: self.handed.clone(),
            codex: Some(self.codex.clone()),
            cut: Some(self.cut.clone()),
            history_rows: history_len,
            images: None,
        })
    }

    /// A pane whose terminal state starts with `before` fed in. Nothing
    /// reads its pty until `read_on`.
    fn new(
        id: PaneId,
        (rows, cols): (u16, u16),
        master: Box<dyn MasterPty + Send>,
        child: Box<dyn Child + Send + Sync>,
        before: &[u8],
        events: Sender<AppEvent>,
    ) -> Result<Self> {
        let mut parser = crate::term::Parser::new(rows, cols, SCROLLBACK_LINES);
        parser.process(before);
        Ok(Self {
            id,
            parser: Arc::new(Mutex::new(parser)),
            master,
            input: input::Input::new()?,
            writer: None,
            child,
            size: (rows, cols),
            last_output: Arc::new(Mutex::new(Instant::now())),
            graphics: Arc::new(Mutex::new(PaneGraphics::default())),
            links: Arc::new(Mutex::new(Vec::new())),
            shell: Arc::new(Mutex::new(Shell::default())),
            reported: None,
            rests_since: None,
            ended_unsaid: false,
            failure: None,
            session: None,
            session_reports: 0,
            transcript: None,
            conversation: Live::default(),
            meta: None,
            asked: Vec::new(),
            name: None,
            answered: Cell::new(false),
            looked: Cell::new(None),
            prompts: 0,
            fresh_start: false,
            addressed: Cell::new(false),
            submitted: Vec::new(),
            turns: 0,
            failed_turn: None,
            draft: Cell::new(None),
            draft_length: Cell::new(Some(0)),
            keyed: Cell::new(None),
            typed: Cell::new(None),
            touched: Cell::new(None),
            filled: Cell::new(None),
            came_over: false,
            takes_mail: false,
            codex: Turns::default(),
            handed: Vec::new(),
            events,
            reader: None,
            cut: Cut::default(),
            released: false,
            taps: Arc::default(),
            holds: Vec::new(),
            held_from: None,
            remote: Arc::default(),
            accounts: std::collections::BTreeMap::default(),
            shown_account: None,
            notes: Vec::new(),
        })
    }

    /// Starts the thread that reads the pty into the terminal state. It
    /// sends `AppEvent::PtyOutput` after every chunk and
    /// `AppEvent::PtyExited` at the end, unless `stop_reading` stopped it.
    /// Also starts the thread that writes its input, see `input`.
    pub fn read_on(&mut self) -> Result<()> {
        if self.writer.is_none() {
            // A copy of the master rather than portable-pty's writer: that
            // one types Ctrl+D when dropped, which ends a shell whose pane
            // moved to another session. Closing a pane ends its process
            // with SIGHUP anyway.
            let sink = match self.master.as_raw_fd() {
                // SAFETY: the master stays open while it is borrowed here.
                Some(fd) => input::Sink::Pty(File::from(
                    unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?,
                )),
                None => input::Sink::Plain(self.master.take_writer()?),
            };
            self.writer = Some(input::Writer::start(Arc::clone(&self.input), sink)?);
        }
        if self.reader.is_some() {
            return Ok(());
        }
        let id = self.id;
        let mut reader = self.master.try_clone_reader()?;
        let pty = self.master.as_raw_fd();
        // Where the terminal's answers to the program go (the cursor
        // position, colours or size it asked for): after what was typed.
        let answer_to = Arc::clone(&self.input);
        let (wake, stop) = stop_pipe()?;
        let reader_parser = Arc::clone(&self.parser);
        let reader_last_output = Arc::clone(&self.last_output);
        let reader_graphics = Arc::clone(&self.graphics);
        let reader_links = Arc::clone(&self.links);
        let reader_shell = Arc::clone(&self.shell);
        let reader_taps = Arc::clone(&self.taps);
        let reader_remote = Arc::clone(&self.remote);
        let events = self.events.clone();
        let mut cut = std::mem::take(&mut self.cut);
        let thread = thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    // Stopped: the pty is someone else's from here on, not a
                    // byte more is read.
                    if let Some(pty) = pty
                        && !wait_readable(pty, wake.as_raw_fd())
                    {
                        return cut;
                    }
                    match reader.read(&mut buf) {
                        // The master does not block (see `input`): there
                        // was nothing after all.
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                            ) => {}
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let read = cut.leftover.strip(&buf[..n]);
                            for copy in cut.copies.feed(read) {
                                let _ = events.send(AppEvent::Clipboard(copy));
                            }
                            let mut parser = reader_parser.lock_ok();
                            for chunk in cut.graphics.feed(read) {
                                match chunk {
                                    Chunk::Text(text) => {
                                        // Clearing the screen clears its images.
                                        let all = find_bytes(&text, b"\x1b[3J");
                                        if all || find_bytes(&text, b"\x1b[2J") {
                                            let history = history_len(&mut parser);
                                            reader_graphics.lock_ok().clear_screen(history, all);
                                        }
                                        for piece in cut.hyperlinks.feed(&text) {
                                            let cursor = |parser: &mut crate::term::Parser| {
                                                let history = history_len(parser);
                                                let (row, col) = parser.screen().cursor_position();
                                                (history + usize::from(row), col)
                                            };
                                            match piece {
                                                crate::links::Piece::Text(text) => {
                                                    cut.sequence.feed(&text);
                                                    parser.process(&text);
                                                }
                                                crate::links::Piece::Start(url) => {
                                                    // The cells keep it too: the apps read it there.
                                                    parser.set_link(Some(&url));
                                                    cut.open = Some((url, cursor(&mut parser)));
                                                }
                                                crate::links::Piece::End => {
                                                    parser.set_link(None);
                                                    let Some((url, from)) = cut.open.take() else {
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
                                                    reader_shell.lock_ok().mark(mark, exit, at);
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
                                            let moves = format!("{down}\x1b[{cols}C");
                                            // It breaks off what had begun.
                                            cut.sequence.feed(moves.as_bytes());
                                            parser.process(moves.as_bytes());
                                        }
                                    }
                                }
                            }
                            let answers = parser.answers();
                            // Under the parser's lock, so a new tap gets
                            // everything after the screen it was sent.
                            let tapped = {
                                let mut taps = reader_taps.lock_ok();
                                // Empty would tell them that the pane ended.
                                taps.retain(|tap| read.is_empty() || tap.send(read));
                                taps.iter().any(|tap| !tap.watch)
                            };
                            drop(parser);
                            // A tapped pane's terminal is the one showing it,
                            // which answers itself.
                            if !answers.is_empty() && !tapped {
                                // Not taken: the program reads nothing, it
                                // will not miss the answer.
                                let _ = answer_to.push(&answers);
                            }
                            *reader_last_output.lock_ok() = Instant::now();
                            if events.send(AppEvent::PtyOutput).is_err() {
                                return cut;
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
                cut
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

    /// Shows the pane on `holder`'s screen at `size` (rows, columns) until
    /// `until`, or with `None` stops showing it there. While held the pane
    /// takes the smallest size held, as the screen takes the smallest
    /// client's; once no hold is left it gets back the size it had before.
    /// A phone can vanish without a word: its hold lasts only as long as it
    /// keeps renewing it, see `expire_holds`.
    pub fn hold(&mut self, holder: &str, size: Option<(u16, u16)>, until: Instant) -> Result<()> {
        self.holds.retain(|hold| hold.holder != holder);
        if let Some((rows, cols)) = size {
            self.holds.push(Hold {
                holder: holder.to_owned(),
                rows,
                cols,
                until,
            });
        }
        self.fit_holds()
    }

    /// Drops the holds whose lease ran out by `now`.
    pub fn expire_holds(&mut self, now: Instant) -> Result<()> {
        let before = self.holds.len();
        self.holds.retain(|hold| hold.until > now);
        if self.holds.len() == before {
            return Ok(());
        }
        self.fit_holds()
    }

    /// Gives the pane the size its place in the layout has: now, or while
    /// a phone holds it, once the last hold goes, so it comes back at the
    /// size the layout has by then (a client's window grew meanwhile).
    pub fn lay_out(&mut self, rows: u16, cols: u16) -> Result<()> {
        match &mut self.held_from {
            Some(own) => {
                *own = crate::term::at_least(rows, cols);
                Ok(())
            }
            None => self.resize(rows, cols),
        }
    }

    fn fit_holds(&mut self) -> Result<()> {
        let rows = self.holds.iter().map(|hold| hold.rows).min();
        let cols = self.holds.iter().map(|hold| hold.cols).min();
        match rows.zip(cols) {
            Some((rows, cols)) => {
                let size = self.size;
                self.held_from.get_or_insert(size);
                self.resize(rows, cols)
            }
            None => match self.held_from.take() {
                Some((rows, cols)) => self.resize(rows, cols),
                None => Ok(()),
            },
        }
    }

    /// Rows and columns.
    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Stops reading the pty and waits until the reader is done, so the
    /// terminal state holds everything read and nothing more comes in.
    /// The input still waiting is written for a moment (`input::DRAIN`),
    /// then the writer stops too; what is left waits for `read_on`.
    pub fn stop_reading(&mut self) {
        if let Some(Reader { mut stop, thread }) = self.reader.take() {
            let _ = stop.write_all(&[1]);
            self.cut = thread.join().unwrap_or_default();
            self.show_held();
        }
        self.stop_writing();
    }

    /// Shows what the program held back for the end of a screen update, and
    /// answers what it asked there.
    fn show_held(&mut self) {
        let mut parser = self.parser.lock_ok();
        parser.show_held();
        let answers = parser.answers();
        drop(parser);
        // As the reader does: a tapped pane's terminal answers itself, and a
        // program that reads nothing misses nothing.
        if !self.tapped() {
            let _ = self.input.push(&answers);
        }
    }

    /// Stops writing the pane's input, see `stop_reading`.
    fn stop_writing(&mut self) {
        if let Some(mut writer) = self.writer.take() {
            writer.stop(input::DRAIN);
        }
    }

    /// Makes the pane refuse all input, as when its pty is gone.
    #[cfg(test)]
    pub fn break_input(&self) {
        self.input.break_for_test();
    }

    /// Bytes typed into the pane its program has not read yet.
    pub fn input_waiting(&self) -> usize {
        self.input.queued()
    }

    /// Lets the process go on without this pane: it is not ended when the
    /// pane is dropped, but still waited for, so it does not linger as a
    /// zombie once it exits.
    pub fn release(&mut self) {
        self.stop_reading();
        let dropped = self.input.drop_all();
        if dropped > 0 {
            eprintln!(
                "pane {}: {dropped} bytes of input its program never read are dropped",
                self.id
            );
        }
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
            .and_then(|pid| u32::try_from(pid).ok())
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
        crate::platform::cmdline(pid).map_or_default(|raw| {
            crate::platform::parts(&raw)
                .map(|arg| String::from_utf8_lossy(arg).into_owned())
                .collect()
        })
    }

    /// The question its hooks told of is over, and none of them said so: what
    /// they reported last counts no more.
    pub fn end_question(&mut self) {
        self.reported = Some(AgentState::Idle);
        self.ended_unsaid = true;
        self.rests_since = None;
    }

    /// Whether a question of its agent is on the screen, whatever its hooks
    /// said since they told of one: of two helper agents one asks and the other
    /// goes on, or the agent itself stops. A menu the user opened is none.
    ///
    /// Which question it is need not be told here (`conversation::shown`): a
    /// file to change, an MCP tool and a dialog of another version count too.
    fn shows_its_question(&self) -> bool {
        if self.asked.is_empty() {
            return false;
        }
        let (output, reported) = (self.last_output(), self.reported);
        if let Some(last) = self.looked.get()
            && last.reported == reported
            && (last.output == output || last.at.elapsed() < LOOK_AGAIN)
        {
            return last.shows;
        }
        let program = self.program();
        let screen = self.screen();
        let shows = agent::asks_yes_or_no(program.as_deref(), &screen)
            || holds_a_dialog_back(&screen)
            || crate::conversation::shown(&self.asked, &screen).is_some();
        self.looked.set(Some(Looked {
            at: Instant::now(),
            output,
            reported,
            shows,
        }));
        shows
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
        let name = agent::agent_name(&argv);
        let state = agent::state(
            &argv,
            self.reported,
            since,
            asking && (name.as_deref() == Some("codex") || !self.answered.get()),
            failed,
        )?;
        if self.shows_its_question() {
            return Some(AgentState::Blocked);
        }
        let state = agent::quiet_codex(state, self.reported, name.as_deref(), || {
            agent::codex_works(&self.screen())
        });
        // Only an idle or blocked one is looked at again: reading its
        // screen costs.
        if !matches!(state, AgentState::Idle | AgentState::Blocked) {
            return Some(state);
        }
        let screen = self.screen();
        Some(agent::past_its_turn(
            state,
            name.as_deref(),
            || match state {
                _ if name.as_deref() == Some("codex") => agent::codex_works(&screen),
                AgentState::Blocked => works_unasked(&screen),
                _ => shows_working(&screen),
            },
            || background_jobs(&screen).is_some(),
        ))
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
            hooks_why(reported, state, self.ended_unsaid)
        } else if found.is_none() {
            let name = argv[0].rsplit('/').next().unwrap_or(&argv[0]);
            format!(
                "{name} is no agent imkr knows; add \"{name}\" to `extra_agents` in the config if it is one"
            )
        } else if since < agent::ACTIVE {
            format!("it wrote output {} ms ago: working", since.as_millis())
        } else if state == Some(AgentState::Working) {
            "quiet, but Codex's screen says `esc to interrupt`: working".to_owned()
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
            "quiet_ms": u64::try_from(since.as_millis()).unwrap_or(u64::MAX),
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

    /// Whether something has reached its agent, see `addressed`.
    pub fn addressed(&self) -> bool {
        self.addressed.get()
    }

    /// Notes that input reached its agent, see `addressed`.
    pub fn note_addressed(&self) {
        self.addressed.set(true);
    }

    /// Notes what the user typed here, to hold messages back while a line
    /// is begun and not sent (`draft_after`), and that it reached the agent
    /// with Enter (`addressed`).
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
                if bytes.iter().any(|b| matches!(b, b'\r' | b'\n'))
                    && agent::agent_name(&self.foreground_argv()).is_some()
                {
                    self.addressed.set(true);
                }
            }
            None => return,
        }
        self.typed.set(Some(Instant::now()));
    }

    /// Notes a prompt the agent said it took (`UserPromptSubmit`), so that
    /// a typed message can be proven to have gone off.
    pub fn note_prompt(&mut self, prompt: Option<String>) {
        self.prompts += 1;
        self.fresh_start = false;
        self.addressed.set(true);
        if let Some(prompt) = prompt {
            self.submitted.push(Submitted {
                count: self.prompts,
                turns: self.turns,
                text: prompt,
            });
            let over = self.submitted.len().saturating_sub(PROMPTS_KEPT);
            self.submitted.drain(..over);
        }
    }

    /// Whether this pane's agent says what it takes, so that the prompts
    /// themselves can be compared instead of only counted. An
    /// agent that only ever raised the count cannot be asked that way.
    pub fn says_prompts(&self) -> bool {
        !self.submitted.is_empty()
    }

    /// When the user last typed anything here, Enter included.
    pub fn last_typed(&self) -> Option<Instant> {
        self.typed.get()
    }

    /// Notes that imkr typed into the input line here: `ours`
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
    /// swallowed looks like. Compared without any whitespace, so a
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

    /// What stands, unsent, in the input line of the program here:
    /// `Some("")` when it is seen to be empty, `None` when imkr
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
    /// Measured in a test world on top of v0.21.112, each
    /// with text typed into it and then `send --clear`:
    ///
    /// | program                                   | seen? |
    /// |-------------------------------------------|-------|
    /// | Claude Code 2.1.328                       | yes   |
    /// | zsh with the user's own config            | NO: sends no OSC 133 at all in a pane, only OSC 2 and 7 |
    /// | zsh with `imkr shell-integration zsh`     | yes since 0.21.140 (B at the end of `PS1`); before NO: A, C and D, never B |
    /// | bash with `imkr shell-integration bash`    | yes since 0.21.140 |
    /// | bash without config                       | NO: no marks |
    /// | nvim                                      | NO: no input line to find |
    /// | Codex 0.170.0                             | NOT HERE: no rules; `app::input_standing` reads it with `codex_composer` — measured yes, also `--clear` |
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

    /// Whether the shell in this pane waits for a command line now: its
    /// line editor is on (zsh, bash 5.1+ and fish switch bracketed paste
    /// on for it, and off again as a command starts), or its integration
    /// marked where the command line begins.
    ///
    /// Not a question its rc file asks first: oh-my-zsh's "update? [Y/n]"
    /// or compinit's "insecure directories" read a key with the line
    /// editor off. A command line typed into one lost its first character
    /// to it (bug #1857: "command not found: d").
    pub fn at_prompt(&self) -> Prompt {
        if self.shell.lock_ok().prompt.is_some() || self.screen().screen().bracketed_paste() {
            return Prompt::Shown;
        }
        match self.master.as_raw_fd().and_then(crate::platform::tty_mode) {
            // Keys one by one, not echoed: a line editor that echoes for
            // itself, without bracketed paste (bash with it off, an old zsh).
            Some((false, false)) => Prompt::Shown,
            // Keys one by one, echoed by the terminal: a question for one
            // key (zsh's `read -k`/`read -q`), never a line editor. Or
            // lines, unechoed: a password.
            Some((false, true) | (true, false)) => Prompt::Asks,
            // Line by line, echoed: as a shell starts, while its rc file
            // runs, and the prompt of a shell without a line editor (dash):
            // they cannot be told apart.
            Some((true, true)) | None => Prompt::Unknown,
        }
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

    /// The account its agent runs in, when not `standard`.
    pub fn account(&self) -> Option<String> {
        self.account_for(self.program().as_deref())
    }

    /// `account` for the `program` running, as `program` found it: that
    /// reads /proc, and a pane list asks for it more than once per pane.
    pub fn account_for(&self, program: Option<&str>) -> Option<String> {
        self.accounts.get(program?).cloned()
    }

    /// Notes in `accounts` the account its agent `tool`, in front, really
    /// runs in, from the agent's own environment: one started by hand
    /// runs in another account than imkr noted when it started the shell
    /// or switched (#1973). A directory that is no account here leaves the
    /// note as it was.
    pub fn follow_account(&mut self, tool: &str, store: &crate::account::Store) {
        let Some(name) = self
            .foreground_pid()
            .and_then(crate::platform::environ)
            .and_then(|environ| store.in_environ(tool, &environ))
        else {
            return;
        };
        if name == crate::account::STANDARD {
            self.accounts.remove(tool);
        } else {
            self.accounts.insert(tool.to_owned(), name);
        }
    }

    /// What the program says it does, from its terminal title: Claude
    /// Code puts a summary of its task there. Spinners and the like in
    /// front are cut off; a title that only names the program is none.
    pub fn title(&self) -> String {
        self.title_for(self.program().as_deref())
    }

    /// `title` for the `program` running, as `program` found it.
    pub fn title_for(&self, program: Option<&str>) -> String {
        let title = self.parser.lock_ok().title().unwrap_or_default();
        clean_title(&title, program)
    }

    /// What the sidebar tells about its agent: model and context, and the
    /// account when not `standard`.
    pub fn meta_label(&self) -> String {
        let parts: Vec<String> = self
            .meta()
            .map(crate::agent::Meta::label)
            .into_iter()
            .chain(self.account())
            .collect();
        parts.join(" · ")
    }

    /// The agent running on another machine that this pane shows, see
    /// `remote`.
    pub fn remote_agent(&self) -> Option<(String, AgentState)> {
        self.remote.lock_ok().clone()
    }

    /// Tells the terminals showing this pane elsewhere what runs in it.
    pub fn tell_taps(&self, bytes: &[u8]) {
        let _parser = self.parser.lock_ok();
        self.taps.lock_ok().retain(|tap| tap.send(bytes));
    }

    /// The name to show for this pane: the agent, else the foreground program.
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
    /// e.g. the shell, or nvim started from it. `None` when that directory
    /// is gone (Linux names it `… (deleted)`), else a popup or pane started
    /// there failed with "pane directory … does not exist".
    pub fn cwd(&self) -> Option<PathBuf> {
        let pid = self.foreground_pid()?;
        crate::platform::cwd(pid).filter(|dir| dir.is_dir())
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
        self.parser.lock_ok().screen_mut().set_scrollback(offset);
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
                    .map_or_default(|(text, _)| text.trim_end().to_owned())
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
                    .map_or_default(|(text, _)| text.trim_end().to_owned())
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

    /// Has the transcript read if it changed, and takes over what it told
    /// of the model since the last look.
    pub fn refresh_meta(&mut self) -> Option<&crate::agent::Meta> {
        self.conversation.look(self.transcript.as_ref()?);
        if let Some(meta) = self.conversation.meta() {
            self.meta = Some(meta);
        }
        self.meta.as_ref()
    }

    /// Forgets the transcript and what it told: its session ended.
    pub fn forget_transcript(&mut self) {
        self.transcript = None;
        self.conversation = Live::default();
        self.meta = None;
        self.asked.clear();
    }

    /// Notes what a hook of its agent says it asks, the last one last.
    pub fn note_asked(&mut self, asks: Asks) {
        self.looked.set(None);
        self.asked.retain(|known| *known != asks);
        self.asked.push(asks);
        let over = self.asked.len().saturating_sub(ASKED_KEPT);
        self.asked.drain(..over);
    }

    /// What the agent's transcript told last.
    pub fn meta(&self) -> Option<&crate::agent::Meta> {
        self.meta.as_ref()
    }

    /// When the program last wrote something.
    pub fn last_output(&self) -> Instant {
        *self.last_output.lock_ok()
    }

    pub fn screen(&self) -> MutexGuard<'_, crate::term::Parser> {
        self.parser.lock_ok()
    }

    /// Puts `bytes` on the screen as if its program had written them.
    #[cfg(test)]
    pub fn show(&self, bytes: &[u8]) {
        self.parser.lock_ok().process(bytes);
        self.looked.set(None);
    }

    /// Types `bytes` into the pane: queued for its program, all or
    /// nothing, never waiting for it to read (see `input`).
    pub fn write(&mut self, bytes: &[u8]) -> std::result::Result<(), NotTaken> {
        self.touched.set(Some(Instant::now()));
        self.note_sent(bytes);
        self.input.push(bytes)
    }

    /// `write` for what answers nothing its program asks, whatever that is:
    /// what the terminal itself tells it, where the pointer is, the wheel.
    pub fn write_aside(&mut self, bytes: &[u8]) -> std::result::Result<(), NotTaken> {
        self.input.push(bytes)
    }

    /// When something that may answer its program last went in, whoever
    /// typed it: keys, a paste, a click, `imkr send`, a message.
    pub fn touched(&self) -> Option<Instant> {
        self.touched.get()
    }

    /// `write`, but `bytes` go into the pty in a write of their own, `KEY_APART`
    /// after the program read the last byte queued before them (#1974), or
    /// after it was written where that cannot be asked: an Enter after a paste is a key
    /// to the program, not the paste's last line — however long the paste or
    /// however slowly the program reads it (#9379).
    pub fn write_apart(&mut self, bytes: &[u8]) -> std::result::Result<(), NotTaken> {
        self.touched.set(Some(Instant::now()));
        self.note_sent(bytes);
        self.input.push_apart(bytes, KEY_APART)
    }

    /// Enter, apart, after `text` was typed: what goes off is known, while
    /// the screen may not show all of it yet.
    pub fn submit(&mut self, text: &str) -> std::result::Result<(), NotTaken> {
        if let Some(group) = self.codex_group() {
            self.codex.sent(group, text, unix_now());
        }
        self.touched.set(Some(Instant::now()));
        self.input.push_apart(b"\r", KEY_APART)
    }

    fn shows_codex(&self) -> bool {
        self.program().as_deref() == Some("codex")
    }

    /// The Codex in front, by its process group.
    fn codex_group(&self) -> Option<u32> {
        self.foreground_pid().filter(|_| self.shows_codex())
    }

    /// Notes what `bytes` send off from Codex's composer, if they do. An
    /// Enter where no composer is, nor a dialog of the turn, may open another
    /// session ("← for agents"): what the turn says is no longer this
    /// pane's.
    fn note_sent(&mut self, bytes: &[u8]) {
        let queues = bytes == b"\t";
        let typed = codex_turn::before_enter(bytes);
        if typed.is_none() && !queues {
            return;
        }
        let Some(group) = self.codex_group() else {
            return;
        };
        let (composer, asks, queues) = {
            let screen = self.screen();
            (
                crate::app::codex_sends(&screen),
                agent::codex_dialog(&screen).is_some(),
                queues && agent::tail(&screen, 4).contains("tab to queue message"),
            )
        };
        let now = unix_now();
        match (composer, typed) {
            (Some(text), Some(typed)) => {
                self.codex
                    .sent(group, &format!("{}{typed}", bare(&text)), now);
            }
            (Some(text), None) if queues => self.codex.sent(group, bare(&text), now),
            (None, Some(_)) if !asks && self.codex.left() => self.forget_reports(),
            _ => {}
        }
    }

    /// Its Codex begins a turn that is this pane's own.
    pub fn begin_codex_turn(&mut self, session: &str, turn: &str, prompt: &str) {
        if let Some(group) = self.foreground_pid() {
            self.codex.begins(group, session, turn, prompt);
        }
    }

    /// The Codex whose turn was this pane's is not in front any more: its
    /// turn may run on unseen, and says nothing about what is here now.
    pub fn forget_closed_codex(&mut self) {
        if self.codex.is_of_another(self.foreground_pid()) && self.codex.left() {
            self.forget_reports();
        }
    }

    /// Goes by the screen again, as without hooks.
    fn forget_reports(&mut self) {
        self.reported = None;
        self.failure = None;
        self.asked.clear();
        self.takes_mail = false;
    }

    /// Resizes the pty and the VT screen. A no-op when the size is unchanged.
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        let (rows, cols) = crate::term::at_least(rows, cols);
        if self.size == (rows, cols) {
            return Ok(());
        }
        self.size = (rows, cols);
        let mut parser = self.parser.lock_ok();
        parser.screen_mut().set_size(rows, cols);
        // What watches sees the old size: it connects again for the new.
        self.taps.lock_ok().retain(|tap| !tap.watch);
        drop(parser);
        self.fit_pty()
    }

    /// Gives the pty the pane's size.
    fn fit_pty(&self) -> Result<()> {
        let (rows, cols) = self.size;
        self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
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
    let (read, write) = std::io::pipe()?;
    Ok((read.into(), OwnedFd::from(write).into()))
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
pub(crate) mod tests {
    use super::*;

    /// A pane of 12 rows and 60 columns running `cat`.
    fn cat_pane() -> Pane {
        let (events, rx) = std::sync::mpsc::channel();
        // Kept alive by the reader thread for as long as the pane reads.
        std::mem::forget(rx);
        let command = ["cat".to_owned()];
        Pane::spawn(
            Spawn {
                id: 3,
                rows: 12,
                cols: 60,
                cwd: None,
                command: &command,
                socket: Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
            },
            events,
        )
        .unwrap()
    }

    /// What the agent's transcript tells is read again when the file grew,
    /// also with the time it had, and once more for the same session taken
    /// up again.
    #[test]
    fn a_transcript_that_grew_in_the_same_tick_is_read() {
        let path = crate::testdir::root().join("transcript-tick.jsonl");
        let line = |context: u32| {
            format!(
                r#"{{"type":"assistant","message":{{"model":"claude-opus-5-5","usage":{{"input_tokens":{context}}}}}}}"#
            ) + "\n"
        };
        std::fs::write(&path, line(1000)).unwrap();
        let mut pane = cat_pane();
        let context = |pane: &mut Pane| pane.refresh_meta().map(|meta| meta.context);
        // Another thread reads it: looked at every tick until it did.
        let tells = |pane: &mut Pane, expected: u64| {
            let until = Instant::now() + Duration::from_secs(10);
            while context(pane) != Some(expected) {
                assert!(Instant::now() < until, "never told of {expected}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        assert_eq!(context(&mut pane), None);
        pane.transcript = Some(path.clone());
        tells(&mut pane, 1000);
        crate::seen::rewrite_unnoticed(&path, &(line(1000) + &line(2000)));
        tells(&mut pane, 2000);
        pane.forget_transcript();
        assert_eq!(context(&mut pane), None);
        pane.transcript = Some(path);
        tells(&mut pane, 2000);
    }

    /// A pane running `sh -c script`, once it printed `ready`.
    fn ready_pane(script: &str) -> Pane {
        ready_pane_of("sh", script)
    }

    /// The same with `shell`, a link to `sh` that names the agent it plays.
    fn ready_pane_of(shell: &str, script: &str) -> Pane {
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        let command = [shell.to_owned(), "-c".to_owned(), script.to_owned()];
        let pane = Pane::spawn(
            Spawn {
                id: 3,
                rows: 12,
                cols: 60,
                cwd: None,
                command: &command,
                socket: Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
            },
            events,
        )
        .unwrap();
        let start = Instant::now();
        while !pane.read(None).contains("ready") {
            assert!(start.elapsed().as_secs() < 10, "the pane never got ready");
            thread::sleep(Duration::from_millis(10));
        }
        pane
    }

    /// Bug #1933: a program that reads no input let the pty fill, and the
    /// write into it held the server's main loop — every pane, client and
    /// CLI request — until it read again. Writing returns at once now,
    /// what waits is bounded, and input that does not fit is refused whole.
    #[test]
    fn a_pane_that_reads_nothing_holds_no_writer_and_its_input_is_bounded() {
        let pane = ready_pane("stty raw -echo; printf ready; exec sleep 60");
        let (back, done) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut pane = pane;
            let piece = vec![b'x'; 64 << 10];
            // 4 MiB: far past what any pty buffers.
            for _ in 0..64 {
                pane.write(&piece).unwrap();
            }
            let _ = back.send(pane);
        });
        let mut pane = done
            .recv_timeout(Duration::from_secs(5))
            .expect("writing into a pane that reads nothing blocked");
        let waiting = pane.input_waiting();
        assert!(
            waiting > (3 << 20) && waiting <= 4 << 20,
            "{waiting} bytes wait"
        );
        // Up to the limit, and not a byte more: refused whole. Filled again
        // until refused: the writer may still be filling the pty meanwhile
        // (it takes 15 KiB here, measured: at first 0, 1 ms later all of it).
        let mut tries = 0;
        let refused = loop {
            let waiting = pane.input_waiting();
            if waiting < input::LIMIT {
                pane.write(&vec![b'y'; input::LIMIT - waiting]).unwrap();
            }
            if let Err(refused) = pane.write(b"z") {
                break refused;
            }
            tries += 1;
            assert!(tries < 100, "never refused: no limit");
        };
        // Refused only at the limit, which it never passes.
        assert_eq!(
            refused,
            NotTaken {
                queued: input::LIMIT
            }
        );
        assert!(pane.input_waiting() <= input::LIMIT);
        // Stopping does not wait for the program either.
        let start = Instant::now();
        pane.stop_reading();
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    /// Input reaches a program that reads it, all of it and in order, also
    /// a paste far larger than the pty buffers.
    #[test]
    fn a_pane_that_reads_gets_all_of_its_input_in_order() {
        let file = crate::testdir::root().join("pane-input-in-order");
        let script = format!(
            "stty raw -echo; printf ready; exec cat > '{}'",
            file.display()
        );
        let mut pane = ready_pane(&script);
        let mut sent = Vec::new();
        for i in 0..200u32 {
            let piece = format!("{i:05}:").repeat(1000 + (i as usize % 7) * 300);
            pane.write(piece.as_bytes()).unwrap();
            sent.extend_from_slice(piece.as_bytes());
        }
        let start = Instant::now();
        loop {
            let got = std::fs::metadata(&file).map_or(0, |m| m.len());
            if usize::try_from(got).unwrap() >= sent.len() {
                break;
            }
            assert!(
                start.elapsed().as_secs() < 20,
                "{got} of {} bytes",
                sent.len()
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert!(std::fs::read(&file).unwrap() == sent, "not the bytes sent");
        assert_eq!(pane.input_waiting(), 0);
    }

    /// Once a pane stopped reading (its window moves to another session or
    /// server) not a byte more is written to its pty from here; what still
    /// waits goes in once it reads on, e.g. after a move that failed.
    #[test]
    fn a_stopped_pane_writes_nothing_more_and_goes_on_after_read_on() {
        let file = crate::testdir::root().join("pane-input-stopped");
        // Reads nothing for a second, longer than a stop waits for it.
        let script = format!(
            "stty raw -echo; printf ready; sleep 1; exec cat > '{}'",
            file.display()
        );
        let mut pane = ready_pane(&script);
        let sent = vec![b'q'; 1 << 20];
        pane.write(&sent).unwrap();
        pane.stop_reading();
        let waiting = pane.input_waiting();
        assert!(waiting > 0, "all written before the program read");
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(pane.input_waiting(), waiting, "written after the stop");
        let written = sent.len() - waiting;
        let got = std::fs::metadata(&file).map_or(0, |m| m.len());
        assert_eq!(usize::try_from(got).unwrap(), written);
        pane.read_on().unwrap();
        let start = Instant::now();
        while std::fs::metadata(&file).map_or(0, |m| m.len()) < sent.len() as u64 {
            assert!(start.elapsed().as_secs() < 10, "the rest never came");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(std::fs::read(&file).unwrap(), sent);
    }

    /// A program that ends while its pty is full: the writer sees the
    /// pty hang up, drops what waits and refuses more, rather than wait
    /// for room that never comes (a hang-up wakes `poll` at once: it would
    /// spin).
    #[test]
    fn input_for_a_program_that_ended_is_dropped_and_refused() {
        let mut pane = ready_pane("stty raw -echo; printf ready; exec sleep 1");
        pane.write(&vec![b'x'; 1 << 20]).unwrap();
        let start = Instant::now();
        while pane.write(b"x").is_ok() {
            assert!(
                start.elapsed().as_secs() < 10,
                "still taken, {} bytes wait",
                pane.input_waiting()
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(pane.input_waiting(), 0);
    }

    /// The pty goes on to the next server blocking, as servers before this
    /// one read it: theirs would take a read without data for its end.
    #[test]
    fn a_handed_over_pty_blocks_again() {
        let mut pane = ready_pane("stty raw -echo; printf ready; exec sleep 60");
        let fd = pane.master.as_raw_fd().unwrap();
        // SAFETY: F_GETFL only reads the flags of an open descriptor.
        let flags = || unsafe { libc::fcntl(fd, libc::F_GETFL) };
        assert_ne!(flags() & libc::O_NONBLOCK, 0, "written blocking");
        pane.stop_reading();
        let handed = pane.handover().unwrap();
        assert_eq!(handed.fd, fd);
        assert_eq!(flags() & libc::O_NONBLOCK, 0, "handed over non-blocking");
    }

    /// A Codex that waits for a prompt and never shows what it is typed.
    pub(crate) fn idle_codex(name: &str) -> Pane {
        codex_showing(name, "\\033[2mready to ask\\033[0m", 3, &[])
    }

    /// A Codex with a draft that shows `screens`, each after a key.
    fn codex_pane(name: &str, screens: &[&str]) -> Pane {
        codex_showing(name, "ready go", 11, screens)
    }

    /// A Codex with `composer` in its input line, the cursor in `column`.
    fn codex_showing(name: &str, composer: &str, column: u16, screens: &[&str]) -> Pane {
        let dir = crate::testdir::root().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let codex = dir.join("codex");
        std::os::unix::fs::symlink("/bin/sh", &codex).unwrap();
        let next: Vec<String> = screens
            .iter()
            .map(|screen| format!("head -c1 >/dev/null; printf '\\033[2J\\033[H{screen}'; "))
            .collect();
        let script = format!(
            "stty raw -echo; \
             printf '\\033[?2004h› {composer}\\r\\n\\r\\n  test · /w\\033[1;{column}H'; \
             {} while :; do sleep 0.1; done",
            next.concat()
        );
        let pane = ready_pane_of(codex.to_str().unwrap(), &script);
        // It writes line by line, and puts the cursor there last.
        let start = Instant::now();
        while pane.screen().cursor_position() != (0, column - 1) {
            assert!(start.elapsed().as_secs() < 10, "never drew itself");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(pane.shows_codex());
        pane
    }

    /// An agent at work draws all the time, and each look costs: it is looked at
    /// again when half a second is over, or its hooks say something new.
    #[test]
    fn a_question_is_looked_for_twice_a_second() {
        let mut pane = ready_pane_of("sh", "printf 'ready'; read x");
        let draws = |pane: &Pane, screen: &str| {
            let screen = format!("\x1b[2J\x1b[H{}", screen.trim_end().replace('\n', "\r\n"));
            pane.parser.lock_ok().process(screen.as_bytes());
            *pane.last_output.lock_ok() = Instant::now();
        };
        let asks = include_str!("fixtures/claude-2.1.233/helper-narrow.txt");
        pane.reported = Some(AgentState::Working);
        draws(&pane, asks);
        assert!(!pane.shows_its_question(), "its hooks told of none");
        pane.note_asked(Asks::default());
        assert!(pane.shows_its_question());
        draws(&pane, "at work");
        assert!(pane.shows_its_question(), "not looked at again yet");
        pane.reported = Some(AgentState::Idle);
        assert!(!pane.shows_its_question(), "a hook said something");
        draws(&pane, asks);
        assert!(!pane.shows_its_question());
        let long_ago = |pane: &Pane| {
            let mut looked = pane.looked.get().unwrap();
            looked.at = looked.at.checked_sub(LOOK_AGAIN).unwrap();
            pane.looked.set(Some(looked));
        };
        long_ago(&pane);
        assert!(pane.shows_its_question(), "half a second is over");
        // Not drawn since: nothing can be new.
        pane.parser.lock_ok().process(b"\x1b[2J");
        long_ago(&pane);
        assert!(pane.shows_its_question());
    }

    /// Writes an Enter and waits until the pane shows `next`, the last of
    /// what it draws.
    fn enter_shows(pane: &mut Pane, next: &str) {
        pane.write(b"\r").unwrap();
        let start = Instant::now();
        while !pane.read(None).contains(next) {
            assert!(start.elapsed().as_secs() < 10, "never showed {next}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// A Codex whose turn `T` of session `S` is known, as of its hooks.
    fn known(pane: &mut Pane) -> u32 {
        let group = pane.foreground_pid().unwrap();
        pane.begin_codex_turn("S", "T", "ready go");
        pane.reported = Some(AgentState::Working);
        pane.takes_mail = true;
        pane.note_asked(Asks::default());
        group
    }

    /// What goes off from a Codex's composer proves whose turn it begins. An Enter
    /// on a dialog of the turn changes nothing; one on a list, as Codex's
    /// "← for agents" shows, may have opened another session: the turn runs
    /// on unseen, and is not of what the pane shows now.
    #[test]
    fn a_codex_turn_is_the_panes_until_it_shows_something_else() {
        let mut pane = codex_pane(
            "codex-left",
            &[
                "Run it?\\r\\nPress enter to confirm or esc to cancel",
                "Agents\\r\\n  other session",
                "opened",
            ],
        );
        enter_shows(&mut pane, "esc to cancel");
        let group = pane.foreground_pid().unwrap();
        assert!(pane.codex.has_sent(group, "ready go", false));
        assert!(!pane.codex.has_sent(group, "something else", false));
        known(&mut pane);
        let own = |pane: &Pane| pane.codex.is_own(group, &["S".to_owned()], Some("T"));
        assert!(own(&pane));
        enter_shows(&mut pane, "other session");
        assert!(own(&pane) && pane.takes_mail, "a dialog's answer left it");
        enter_shows(&mut pane, "opened");
        assert!(!own(&pane));
        assert_eq!((pane.reported, pane.takes_mail), (None, false));
        assert!(pane.asked.is_empty(), "asked by what is not shown any more");
    }

    /// Servers before 0.21.229 told a Codex's reports and session by its
    /// environment, which may have been another pane's (#2079).
    #[test]
    fn what_an_older_server_knew_of_a_codex_is_not_taken_over() {
        for (name, older) in [("codex-older", true), ("codex-same", false)] {
            let mut pane = codex_pane(name, &[]);
            known(&mut pane);
            pane.stop_reading();
            let mut handed = pane.handover().unwrap();
            if older {
                handed.codex = None;
            }
            let (events, rx) = std::sync::mpsc::channel();
            std::mem::forget(rx);
            let mut next = Pane::adopt(4, &handed, events).unwrap();
            next.keep_session(Some("S".into()), &handed);
            let expected = (!older).then_some(AgentState::Working);
            assert_eq!(next.reported, expected, "{name}");
            assert_eq!(next.session.is_some(), !older, "{name}");
            // The process and its pty are the next one's now.
            std::mem::forget(pane);
        }
    }

    /// Where a turn cannot be told to be this pane's its hooks say nothing, and
    /// the idle they reported for the one before is old.
    #[test]
    fn a_codex_its_hooks_called_idle_works_while_its_screen_says_so() {
        for (name, screen, cols, state) in [
            (
                "pause",
                include_str!("fixtures/codex-0.175.0/pause-48.txt"),
                48,
                AgentState::Working,
            ),
            (
                "thinking",
                include_str!("fixtures/codex-0.175.0/thinking-200.txt"),
                200,
                AgentState::Working,
            ),
            (
                "queue",
                include_str!("fixtures/codex-0.175.0/queue-48.txt"),
                48,
                AgentState::Working,
            ),
            (
                "done",
                include_str!("fixtures/codex-0.175.0/done-200.txt"),
                200,
                AgentState::Idle,
            ),
        ] {
            let mut pane = codex_pane(&format!("codex-idle-{name}"), &[]);
            pane.reported = Some(AgentState::Idle);
            let mut parser = crate::term::Parser::new(40, cols, 0);
            parser.process(agent::tests::drawn(screen).as_bytes());
            *pane.parser.lock_ok() = parser;
            assert_eq!(pane.agent_state(), Some(state), "{name}");
        }
    }

    /// `pane` as the next server takes it over, after all a server does
    /// between the handover and that. `old` goes on as it would until then.
    fn taken_over(pane: &mut Pane) -> Pane {
        taken_over_with(pane, |_| {})
    }

    fn taken_over_with(
        pane: &mut Pane,
        change: impl Fn(&mut crate::upgrade::HandoverPane),
    ) -> Pane {
        let mut handed = pane.handover().unwrap();
        change(&mut handed);
        // SAFETY: an open descriptor; the copy is the new pane's own.
        handed.fd = unsafe { libc::dup(handed.fd) };
        assert!(handed.fd >= 0);
        thread::sleep(Duration::from_millis(200));
        // The exec ends whatever still reads.
        pane.stop_reading();
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        Pane::adopt(1, &handed, events).unwrap()
    }

    fn wait_for(pane: &Pane, text: &str) -> Vec<String> {
        let start = Instant::now();
        loop {
            let rows = pane.rows_text();
            if rows.iter().any(|row| row.contains(text)) {
                return rows;
            }
            assert!(start.elapsed().as_secs() < 20, "no {text}: {rows:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// What a program writes while an update goes on is the next server's to
    /// read (#2083): of every 1200 lines up to 21 were missing.
    #[test]
    fn nothing_written_during_a_handover_is_lost() {
        let script = "stty -echo; printf ready; read go; i=0; while [ $i -lt 1500 ]; do echo \"line $i.\"; i=$((i+1)); \
                      [ $((i % 5)) = 0 ] && sleep 0.002; done; echo over; exec sleep 60";
        let mut pane = ready_pane(script);
        pane.write(b"\n").unwrap();
        wait_for(&pane, "line 300.");
        let next = taken_over(&mut pane);
        let rows = wait_for(&next, "over");
        let missing: Vec<u32> = (0..1500)
            .filter(|n| !rows.iter().any(|row| row.ends_with(&format!("line {n}."))))
            .collect();
        assert_eq!(missing, Vec::<u32>::new());
    }

    /// An update in the middle of a sequence: the next server goes on with
    /// it, where it showed the rest as text before, or never what was held
    /// back for the end of a synchronized update.
    #[test]
    fn the_next_server_goes_on_within_a_sequence() {
        let cases = [
            (r"\033[3", r"1mred\033[m", "readyred"),
            (r"\033]0;tit", r"le\007text", "readytext"),
            (r"\033_Ga=t,f=24;QUJD", r"REVG\033\\text", "readytext"),
            (
                r"\033]8;;https://a",
                r".example\007link\033]8;;\007",
                "readylink",
            ),
            (r"\342\202", r"\254", "ready€"),
            (r"\033[?2026hheld", r" back\033[?2026l", "readyheld back"),
        ];
        for (before, after, shown) in cases {
            let script = format!(
                "stty -echo; printf 'ready{before}'; read go; printf '{after}\\nover'; \
                 exec sleep 60"
            );
            let mut pane = ready_pane(&script);
            thread::sleep(Duration::from_millis(100));
            let mut next = taken_over(&mut pane);
            next.write(b"\n").unwrap();
            let rows = wait_for(&next, "over");
            let text: Vec<_> = rows.iter().filter(|row| !row.is_empty()).collect();
            assert_eq!(text, [shown, "over"], "{before}");
        }
    }

    /// The program is in the middle of sending an image, and sends the rest
    /// at once: the next server has to know of it before it reads.
    #[test]
    fn an_image_sent_in_part_is_whole_after_a_handover() {
        let script = r"stty -echo; i=0; while [ $i -lt 30 ]; do echo $i; i=$((i+1)); done
                       printf 'ready'; read go
                       printf '\033_Ga=T,f=24,s=1,v=1,c=2,r=1,i=6;QUJD\033\\'
                       printf '\033_Ga=T,f=24,s=1,v=1,c=2,r=1,i=7,m=1;QUJD\033\\half'; read go
                       printf '\033_Gm=0;REVG\033\\over'; exec sleep 60";
        let mut pane = ready_pane(script);
        pane.graphics.lock_ok().enabled = true;
        pane.write(b"\n").unwrap();
        wait_for(&pane, "half");
        pane.write(b"\n").unwrap();
        pane.stop_reading();
        let graphics = std::mem::take(&mut *pane.graphics.lock_ok());
        let next = taken_over_with(&mut pane, |handed| {
            handed.history = "one".into();
            let of_all = crate::graphics::handed::hand_over(
                &[crate::graphics::handed::Source {
                    graphics: &graphics,
                    history: handed.history_rows,
                    broken_off: false,
                }],
                crate::graphics::handed::MOST,
            );
            handed.images = of_all.0.into_iter().next();
        });
        wait_for(&next, "over");
        let row = next.history_len() + 11;
        let graphics = next.graphics.lock_ok();
        assert_eq!(graphics.kept.len(), 2);
        let places: Vec<_> = graphics.placements.iter().map(|p| (p.row, p.col)).collect();
        assert_eq!(places, [(row, 5), (row, 11)]);
        let answers = [6, 7].map(|i| format!("\x1b_Gi={i};OK\x1b\\").into_bytes());
        assert_eq!(graphics.replies, answers);
    }

    /// An update from a version that did not say where it stopped, in the
    /// middle of an image: its rest is no text, and who watches the pane is
    /// not told that it ended.
    #[test]
    fn the_rest_of_an_image_from_a_version_before_is_dropped() {
        let handed_over = crate::testdir::root().join("rest-of-an-image-handed-over");
        let written = crate::testdir::root().join("rest-of-an-image-written");
        // Nobody reads the first of it: less than a pty holds on macOS, 1 KiB.
        let data = "QUJD".repeat(150);
        let script = format!(
            r"stty -echo; printf 'ready\033_Ga=t,f=24;QUJD'
              while [ ! -e '{}' ]; do sleep 0.02; done; printf {data}; : > '{}'
              read go; printf {data}; read go; printf 'QQ==\033\\over'; exec sleep 60",
            handed_over.display(),
            written.display()
        );
        let mut pane = ready_pane(&script);
        thread::sleep(Duration::from_millis(100));
        let mut next = taken_over_with(&mut pane, |handed| {
            handed.cut = None;
            std::fs::write(&handed_over, "").unwrap();
            let start = Instant::now();
            while !written.exists() {
                assert!(start.elapsed().as_secs() < 20, "the rest was not written");
                thread::sleep(Duration::from_millis(10));
            }
        });
        let (_, watching) = next.tap(1, true);
        for _ in 0..2 {
            thread::sleep(Duration::from_millis(200));
            next.write(b"\n").unwrap();
        }
        wait_for(&next, "over");
        let mut watched = Vec::new();
        while !watched.ends_with(b"over") {
            let chunk = watching.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(!chunk.is_empty(), "told that the pane ended");
            watched.extend(chunk);
        }
        assert_eq!(watched, b"over");
        assert_eq!(next.rows_text().concat(), "readyover");
    }

    /// A title broken off by an image is none that goes on after an update.
    #[test]
    fn what_an_image_broke_off_does_not_swallow_text_after_a_handover() {
        let mut pane = ready_pane(
            r"stty -echo; printf ready; read go
              printf '\033]0;abc\033_Ga=T,f=24,s=1,v=1;AAAA\033\\'
              read go; printf text; exec sleep 60",
        );
        {
            let mut graphics = pane.graphics.lock_ok();
            graphics.enabled = true;
            graphics.cell = (10, 20);
        }
        pane.write(b"\n").unwrap();
        let start = Instant::now();
        while pane.graphics.lock_ok().placements.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
        let mut next = taken_over(&mut pane);
        next.write(b"\n").unwrap();
        wait_for(&next, "text");
    }

    /// A hyperlink opened before an update and closed after it is one.
    #[test]
    fn a_hyperlink_goes_on_over_a_handover() {
        let script = r"stty -echo; i=0; while [ $i -lt 30 ]; do echo $i; i=$((i+1)); done
                       printf 'ready \033]8;;https://a.example\007li'; read go
                       printf 'nk\033]8;;\007 over'; exec sleep 60";
        let mut pane = ready_pane(script);
        // The next server may make fewer rows of the history.
        let mut next = taken_over_with(&mut pane, |handed| handed.history = "one".into());
        next.write(b"\n").unwrap();
        wait_for(&next, "over");
        let row = next.history_len() + 11;
        let links = next.links.lock_ok();
        let found: Vec<_> = links
            .iter()
            .map(|l| (l.url.as_str(), l.from, l.to))
            .collect();
        assert_eq!(found, [("https://a.example", (row, 6), (row, 10))]);
        // The cells have it too.
        let (mut text, mut cells) = (String::new(), Vec::new());
        next.screen().abs_row_styled(row, &mut text, &mut cells);
        let linked = |col: usize| cells[col].2.as_ref().map(crate::term::Link::uri);
        assert_eq!((linked(9), linked(11)), (Some("https://a.example"), None));
    }

    /// What a program asks within a screen update that is not over yet is
    /// answered once that is shown, and then the pane is handed over.
    #[test]
    fn a_question_held_back_is_answered_before_a_handover() {
        let script = r"stty raw -echo; printf 'ready\033[?2026h\033[6n'
                       head -c 6 | tr '\033' E; printf over; exec sleep 60";
        let mut pane = ready_pane(script);
        thread::sleep(Duration::from_millis(100));
        let next = taken_over(&mut pane);
        let rows = wait_for(&next, "over");
        assert!(
            rows.iter().any(|row| row.contains("E[1;6Rover")),
            "{rows:?}"
        );
    }

    /// An update that did not happen, in the middle of an image: what comes
    /// then is the rest of it and no text.
    #[test]
    fn a_pane_that_reads_on_goes_on_within_a_command() {
        let script = "stty -echo; printf 'ready\\033_Ga=t,f=24,i=1;QUJD'; read go; \
                      printf 'REVG\\033\\\\over'; exec sleep 60";
        let mut pane = ready_pane(script);
        thread::sleep(Duration::from_millis(100));
        pane.handover().unwrap();
        pane.read_on().unwrap();
        pane.write(b"\n").unwrap();
        let rows = wait_for(&pane, "over");
        assert_eq!(rows[0].trim_end(), "readyover");
    }

    /// No hook tells of an open question again while the agent waits.
    #[test]
    fn an_open_question_goes_on_to_the_next_server() {
        let mut pane = ready_pane("printf ready; exec sleep 60");
        let asks = Asks {
            tool: "Bash".into(),
            ..Asks::default()
        };
        pane.asked = vec![asks.clone()];
        pane.stop_reading();
        let handed = serde_json::to_value(pane.handover().unwrap()).unwrap();
        // A server from before says nothing of it.
        let mut before = handed.clone();
        before.as_object_mut().unwrap().remove("asked");
        let taken = |handed| {
            let handed: crate::upgrade::HandoverPane = serde_json::from_value(handed).unwrap();
            handed.asked()
        };
        assert_eq!((taken(handed), taken(before.clone())), (vec![asks], vec![]));
        // 0.21.228 has one, and does not say when it cut it: then the
        // screen alone tells.
        let mut told = |length: usize| {
            before["asks"] = serde_json::json!({"kind": "permission", "tool": "Bash",
                "title": "Test", "input": "x".repeat(length)});
            taken(before.clone()).len()
        };
        assert_eq!((told(1999), told(2000)), (1, 0));
    }

    /// A phone's size holds the pane while its lease lasts; two phones
    /// give the smaller one; when the last goes, by leaving or by its
    /// lease running out, the pane has its own size again.
    #[test]
    fn a_phone_holds_its_size_until_it_leaves_or_its_lease_ends() {
        let mut pane = cat_pane();
        let now = Instant::now();
        let lease = Duration::from_secs(12);
        pane.hold("phone", Some((40, 48)), now + lease).unwrap();
        assert_eq!(pane.size(), (40, 48));
        // The pty itself, as the program asks it.
        let pty = pane.master.get_size().unwrap();
        assert_eq!((pty.rows, pty.cols), (40, 48));
        // Turned: the same phone, a new size, no second hold.
        pane.hold("phone", Some((20, 90)), now + lease).unwrap();
        assert_eq!(pane.size(), (20, 90));
        // A second phone: each side the smaller.
        pane.hold("tablet", Some((30, 70)), now + lease * 2)
            .unwrap();
        assert_eq!(pane.size(), (20, 70));
        // The first leaves: the second's size.
        pane.hold("phone", None, now).unwrap();
        assert_eq!(pane.size(), (30, 70));
        // Not yet run out.
        pane.expire_holds(now + lease).unwrap();
        assert_eq!(pane.size(), (30, 70));
        // Run out: the size from before the first hold.
        pane.expire_holds(now + lease * 2).unwrap();
        assert_eq!(pane.size(), (12, 60));
        // Leaving gives it back at once too.
        pane.hold("phone", Some((40, 48)), now + lease).unwrap();
        pane.hold("phone", None, now).unwrap();
        assert_eq!(pane.size(), (12, 60));
    }

    /// A hyperlink the program marks (OSC 8) is where Ctrl+click on the
    /// desktop finds it, as before the cells kept it, and in the cells the
    /// phones read: the URL, not the text shown, on its text alone.
    #[test]
    fn a_marked_link_is_found_by_a_click_and_in_the_cells() {
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        let url = "https://example.com/x?q=1";
        let command = [
            "sh".to_owned(),
            "-c".to_owned(),
            format!(r"printf 'see \033]8;;{url}\033\\the docs\033]8;;\033\\ end'; sleep 10"),
        ];
        let pane = Pane::spawn(
            Spawn {
                id: 3,
                rows: 12,
                cols: 60,
                cwd: None,
                command: &command,
                socket: Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
            },
            events,
        )
        .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while pane.read(None).trim_end() != "see the docs end" && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(pane.read(None).trim_end(), "see the docs end");
        assert_eq!(pane.link_at((0, 4)).as_deref(), Some(url), "its first cell");
        assert_eq!(pane.link_at((0, 11)).as_deref(), Some(url), "its last cell");
        assert_eq!(pane.link_at((0, 3)), None, "before it");
        assert_eq!(pane.link_at((0, 12)), None, "after it");
        let read = crate::styled::read(&pane.screen(), Some(5), true);
        assert_eq!(
            read.links[0],
            [crate::styled::LineLink(4, 12, url.to_owned())]
        );
    }

    /// A pane too narrow for a wide character, by its layout or taken over
    /// from a server that let it be so (#2097): its terminal and its pty have
    /// the same size.
    #[test]
    fn the_narrowest_pane_has_room_for_a_wide_character() {
        let pty = |pane: &Pane| {
            let size = pane.master.get_size().unwrap();
            (size.rows, size.cols)
        };
        let mut pane = cat_pane();
        pane.lay_out(5, 1).unwrap();
        assert_eq!((pane.size(), pty(&pane)), ((5, 2), (5, 2)));
        assert_eq!(pane.screen().size(), (5, 2));
        pane.hold("phone", Some((40, 48)), Instant::now()).unwrap();
        pane.lay_out(5, 1).unwrap();
        pane.hold("phone", None, Instant::now()).unwrap();
        assert_eq!(pane.size(), (5, 2));

        pane.stop_reading();
        let mut handed = pane.handover().unwrap();
        handed.cols = 1;
        let narrow = PtySize {
            rows: 5,
            cols: 1,
            ..PtySize::default()
        };
        pane.master.resize(narrow).unwrap();
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        let next = Pane::adopt(4, &handed, events).unwrap();
        assert_eq!((next.size(), pty(&next)), ((5, 2), (5, 2)));
        // The process and its pty are the next one's now.
        std::mem::forget(pane);
    }

    /// The layout changes while a phone holds the pane: the pane keeps the
    /// phone's size, and comes back at the layout's new size, not the old.
    #[test]
    fn a_held_pane_comes_back_at_the_layouts_new_size() {
        let mut pane = cat_pane();
        let now = Instant::now();
        pane.hold("phone", Some((40, 48)), now + Duration::from_secs(12))
            .unwrap();
        pane.lay_out(30, 100).unwrap();
        assert_eq!(pane.size(), (40, 48));
        pane.hold("phone", None, now).unwrap();
        assert_eq!(pane.size(), (30, 100));
        // Not held: the layout's size at once.
        pane.lay_out(20, 80).unwrap();
        assert_eq!(pane.size(), (20, 80));
    }

    /// A screen of `cols` columns showing `bytes`.
    fn shown(bytes: &str, cols: u16) -> crate::term::Parser {
        let mut parser = crate::term::Parser::new(12, cols, 0);
        parser.process(bytes.as_bytes());
        parser
    }

    /// Claude Code's input line as measured: a grey rule, the
    /// row with `❯` and a no-break space, a grey rule, the footer.
    fn claude_box(inside: &str) -> String {
        let rule = "─".repeat(40);
        format!(
            "● done\r\n\r\n\x1b[38;5;244m{rule}\x1b[39m\r\n{inside}\r\n\
             \x1b[38;5;244m{rule}\x1b[39m\r\n  \x1b[38;5;220m⏵⏵ auto mode on\x1b[39m"
        )
    }

    /// A message the agent took stands above its input box, and a dim
    /// suggestion in it: neither is the message still waiting.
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

    /// What somebody wrote and did not send is read off the screen,
    /// also over several rows, and the suggestion an empty line
    /// shows in dim letters is nobody's text.
    #[test]
    fn the_input_line_of_an_agent_is_read_off_its_screen() {
        // A real sentence, standing unsent.
        let written = shown(&claude_box("❯\u{a0}Option B, build it in the package"), 60);
        assert_eq!(
            input_box(&written).as_deref(),
            Some("Option B, build it in the package")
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
    /// its footer (the keeper's condition): under Claude Code's box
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

    /// The forms seen in real panes on 13.12.2026 (Bug #1804): the
    /// footer cut short in a pane 40 columns wide with a note scrolled
    /// under the status paragraph, background tasks named in the footer,
    /// several kinds in the status row. Each one waits in the background;
    /// the same agent without them, and one at work, does not.
    #[test]
    fn real_footers_name_jobs_still_running() {
        let state = |screen: &crate::term::Parser| {
            agent::past_its_turn(
                AgentState::Idle,
                Some("claude"),
                || shows_working(screen),
                || background_jobs(screen).is_some(),
            )
        };
        let rule = "─".repeat(40);
        let narrow = format!(
            "● Task \"Wait for build, run clippy\r\n  all-targets\" still running in\r\n  \
             background\r\n∷ Compacted while idle, before\r\n  the prompt cache expired\r\n\
             {rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ bypass permissions on · 1 shell ·"
        );
        let narrow = shown(&narrow, 40);
        assert_eq!(background_jobs(&narrow).as_deref(), Some("1 shell"));
        assert_eq!(state(&narrow), AgentState::Background);
        let rule = "─".repeat(100);
        let tasks = format!(
            "● Fertig.\r\n\r\n{rule}\r\n❯\u{a0}\r\n{rule}\r\n  \
             ⏵⏵ bypass permissions on · 2 background tasks · ↓ to manage"
        );
        let tasks = shown(&tasks, 100);
        assert_eq!(
            background_jobs(&tasks).as_deref(),
            Some("2 background tasks")
        );
        assert_eq!(state(&tasks), AgentState::Background);
        let monitors = format!(
            "● Ich warte.\r\n\r\n✻ Crunched for 3m 9s · done 3:25 PM · \
             1 shell, 6 monitors still running\r\n\r\n{rule}\r\n❯\u{a0}\r\n{rule}\r\n  \
             ⏵⏵ bypass permissions on"
        );
        let monitors = shown(&monitors, 100);
        assert_eq!(
            background_jobs(&monitors).as_deref(),
            Some("1 shell, 6 monitors")
        );
        assert_eq!(state(&monitors), AgentState::Background);
        // The job ended, no turn after: done.
        let ended = format!(
            "● Ich warte.\r\n\r\n✻ Crunched for 3m 9s · done 3:25 PM\r\n\r\n\
             {rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ bypass permissions on (shift+tab to cycle)"
        );
        assert_eq!(state(&shown(&ended, 100)), AgentState::Idle);
        // It ended and the agent took it up by itself: working, though the
        // last hook said idle.
        let woke = format!(
            "● Die Tests sind grün.\r\n\r\n✶ Pondering… (4s)\r\n\r\n\
             {rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ bypass permissions on · 1 shell · esc to interrupt"
        );
        assert_eq!(state(&shown(&woke, 100)), AgentState::Working);
        // Output that only says so is not the agent's status: what it
        // wrote, a status row further up, a command's output in a tool
        // result.
        for said in [
            "● The CI job says: 2 shells still running.",
            "✻ Crunched for 9s · done 3:25 PM · 1 shell still running\r\n\r\n● Fertig.",
            "● Bash(cargo test)\r\n  ⎿  3 tasks still running · 1 shell still running",
        ] {
            let screen = format!(
                "{said}\r\n\r\n{rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ bypass permissions on (shift+tab to cycle)"
            );
            let screen = shown(&screen, 100);
            assert_eq!(background_jobs(&screen), None, "{said}");
            assert_eq!(state(&screen), AgentState::Idle, "{said}");
        }
    }

    /// `imkr explain` says why a blocked agent shows working: the hooks'
    /// word is not what wins then (Bug #1820).
    #[test]
    fn explain_says_when_the_screen_beats_the_hooks() {
        assert_eq!(
            hooks_why(AgentState::Blocked, Some(AgentState::Working), false),
            "its hooks reported blocked (`imkr status`), but its spinner runs above its \
             input line: working"
        );
        assert_eq!(
            hooks_why(AgentState::Idle, Some(AgentState::Background), false),
            "its hooks reported idle (`imkr status`), but it names jobs of its own still \
             running: background"
        );
        assert_eq!(
            hooks_why(AgentState::Idle, Some(AgentState::Blocked), true),
            "its hooks reported idle (`imkr status`), but a question of its own is open on its \
             screen: blocked"
        );
        for (reported, state) in [
            (AgentState::Blocked, AgentState::Blocked),
            (AgentState::Working, AgentState::Working),
        ] {
            assert!(hooks_why(reported, Some(state), false).ends_with(", that wins"));
        }
        assert_eq!(
            hooks_why(AgentState::Idle, Some(AgentState::Idle), true),
            "its hooks reported blocked (`imkr status`), but its input line is empty and no \
             dialog is open: idle"
        );
    }

    /// Bug #1820, with Claude Code 2.1.341's own screens at 120 columns.
    /// With permissions skipped it still asks before a `rm` on a variable
    /// path, and its `PermissionRequest` hook says blocked; no hook fires
    /// once that is answered (or blocked by itself after two minutes)
    /// until its next tool starts. While the dialog shows it is blocked;
    /// once it is gone and the spinner runs, it works, whatever the last
    /// hook said. The keeper was told "blocked and asks: tab to amend ·
    /// ctrl+x r to report unwanted prompt · esc to cancel" and found it at
    /// work.
    #[test]
    fn a_safety_check_answered_waits_no_more() {
        let real = |fixture: &str| {
            let mut parser = crate::term::Parser::new(40, 120, 0);
            parser.process(fixture.replace('\n', "\r\n").as_bytes());
            parser
        };
        let state = |screen: &crate::term::Parser| {
            agent::past_its_turn(
                AgentState::Blocked,
                Some("claude"),
                || works_unasked(screen),
                || panic!("jobs are not looked at for a blocked agent"),
            )
        };
        let dialog = real(include_str!("fixtures/claude-2.1.341/safety-check.txt"));
        assert_eq!(agent::asks_for_rights(&dialog), Some("permission"));
        assert_eq!(
            last_said(&dialog).as_deref(),
            Some("tab to amend · ctrl+x r to report unwanted prompt · esc to cancel")
        );
        assert_eq!(state(&dialog), AgentState::Blocked);
        let answered = real(include_str!(
            "fixtures/claude-2.1.341/safety-check-answered.txt"
        ));
        assert_eq!(agent::asks_for_rights(&answered), None);
        assert_eq!(state(&answered), AgentState::Working);
        // A dialog open with a spinner still in sight stays blocked: the
        // spinner over the dialog, and the dialog's text above a spinner
        // that sits right over an input line.
        let fixture = include_str!("fixtures/claude-2.1.341/safety-check.txt");
        let rule = "─".repeat(120);
        let over = fixture.replacen(
            &format!("{rule}\n Bash command"),
            &format!("✢ Shenaniganing… (6s · thinking)\n{rule}\n Bash command"),
            1,
        );
        assert_ne!(over, fixture);
        let under = format!(
            "{}\n\n✢ Shenaniganing… (6s · thinking)\n{rule}\n❯\u{a0}\n{rule}\n  \
             ⏵⏵ bypass permissions on (shift+tab to cycle)",
            fixture.lines().skip(20).collect::<Vec<_>>().join("\n")
        );
        // The second needs the guard: its spinner alone says working.
        assert!(shows_working(&real(&under)));
        for (name, text) in [("over", over), ("under", under)] {
            let screen = real(&text);
            assert_eq!(
                agent::asks_for_rights(&screen),
                Some("permission"),
                "{name}"
            );
            assert_eq!(state(&screen), AgentState::Blocked, "{name}");
        }
        // Codex draws no such spinner: its blocked stays blocked.
        assert_eq!(
            agent::past_its_turn(AgentState::Blocked, Some("codex"), || true, || true),
            AgentState::Blocked
        );
    }

    /// The first real report passed on Claude Code's own status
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
    /// program wrapped it over several lines.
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
    /// Enter after it would send their half-finished text along.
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

    /// A line written and deleted again with Backspace is no draft.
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
    #[ignore = "a measurement, run by hand"]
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
