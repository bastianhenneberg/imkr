use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::clipboard;
use crate::layout::PaneId;
use crate::protocol::Reply;
use crate::theme;
use crate::workspace::Workspace;

use super::{
    App, CopyCursor, Jump, JumpTarget, Mode, Prompt, PromptFor, Selection, Word, sat_u16, tilde,
};

/// How many rows around the cursor a move by words looks at.
const WORD_ROWS: usize = 50;

/// Where a move by words lands in `rows` from `at` (row, column in
/// characters): the start of the next word, of this or the one before, or
/// the end of this or the next. Words are runs of anything but blanks.
pub(super) fn word_motion(
    rows: &[String],
    at: (usize, usize),
    motion: Word,
) -> Option<(usize, usize)> {
    // Every cell as (row, col, is part of a word), a blank between rows.
    let mut cells: Vec<(usize, usize, bool)> = Vec::new();
    for (r, text) in rows.iter().enumerate() {
        for (c, ch) in text.chars().enumerate() {
            cells.push((r, c, !ch.is_whitespace()));
        }
        cells.push((r, text.chars().count(), false));
    }
    let here = cells
        .iter()
        .position(|&(r, c, _)| (r, c) >= at)
        .unwrap_or(cells.len().saturating_sub(1));
    let word = |i: usize| cells.get(i).is_some_and(|cell| cell.2);
    let found = match motion {
        Word::Next => (here + 1..cells.len()).find(|&i| word(i) && !word(i - 1)),
        Word::End => (here + 1..cells.len()).find(|&i| word(i) && !word(i + 1)),
        Word::Back => (0..here)
            .rev()
            .find(|&i| word(i) && (i == 0 || !word(i - 1))),
    }?;
    Some((cells[found].0, cells[found].1))
}

/// The keys labels are taken from, the easy ones first.
const JUMP_LABELS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// The next place `query` appears in `rows` after `from` (before it when
/// not `forward`), wrapping around. Ignores case unless the query has
/// capitals, like vim's smartcase.
fn find_in_rows(
    rows: &[String],
    from: (usize, u16),
    query: &str,
    forward: bool,
) -> Option<(usize, u16)> {
    let fold = !query.chars().any(char::is_uppercase);
    let norm = |s: &str| if fold { s.to_lowercase() } else { s.to_owned() };
    let query = norm(query);
    let len = rows.len();
    if len == 0 || query.is_empty() {
        return None;
    }
    // Columns of every match in a row, in characters.
    let matches = |row: &str| -> Vec<usize> {
        let row = norm(row);
        row.match_indices(&query)
            .map(|(byte, _)| row[..byte].chars().count())
            .collect()
    };
    let (row0, col0) = (from.0.min(len - 1), usize::from(from.1));
    for step in 0..=len {
        let row = if forward {
            (row0 + step) % len
        } else {
            (row0 + len - step % len) % len
        };
        let cols = matches(&rows[row]);
        let hit = match (step, forward) {
            (0, true) => cols.into_iter().find(|&c| c > col0),
            (0, false) => cols.into_iter().rev().find(|&c| c < col0),
            (_, true) => cols.into_iter().next(),
            (_, false) => cols.into_iter().next_back(),
        };
        if let Some(col) = hit {
            return Some((row, sat_u16(col)));
        }
    }
    None
}

/// Where images pasted from another machine are kept: imkr's cache.
fn paste_dir() -> Option<PathBuf> {
    let cache = match std::env::var_os("XDG_CACHE_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    Some(cache.join("imkr/paste"))
}

impl App {
    /// Copies the selection to the client's clipboard.
    pub(super) fn copy_selection(&mut self) {
        let Some(sel) = self.selection else { return };
        let Some(pane) = self.panes.get(&sel.pane) else {
            return;
        };
        let text = pane.text(sel.anchor, sel.head);
        if text.is_empty() {
            return;
        }
        let chars = text.chars().count();
        self.send_active(&clipboard::osc52(&text));
        self.flash = Some(format!(
            "copied {chars} {}",
            if chars == 1 {
                "character"
            } else {
                "characters"
            }
        ));
    }

    pub(super) fn enter_copy(&mut self) {
        let id = self.ws.focus;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (row, col) = pane.screen().screen().cursor_position();
        let pos = self.to_abs(id, row, col);
        self.copy = Some(CopyCursor { pane: id, pos });
        self.selection = None;
        self.mode = Mode::Copy;
    }

    pub(super) fn leave_copy(&mut self) {
        if let Some(copy) = self.copy.take()
            && let Some(pane) = self.panes.get_mut(&copy.pane)
        {
            pane.scroll_to(0);
        }
        self.mode = Mode::Normal;
    }

    /// Moves the copy cursor by `rows` and `cols`, scrolling to keep it in
    /// view and dragging the selection's head along.
    fn copy_move(&mut self, rows: isize, cols: isize) {
        let Some(mut copy) = self.copy else { return };
        let Some(inner) = self.inner_of(copy.pane) else {
            return;
        };
        let Some(pane) = self.panes.get(&copy.pane) else {
            return;
        };
        let last_row = pane.history_len() + usize::from(inner.height).saturating_sub(1);
        copy.pos.0 = copy.pos.0.saturating_add_signed(rows).min(last_row);
        #[expect(
            clippy::cast_possible_wrap,
            reason = "isize is at least 32 bits wherever imkr builds"
        )]
        let col = (copy.pos.1 as isize + cols).clamp(0, inner.width.saturating_sub(1) as isize);
        // Clamped to 0..inner.width above, so it always fits.
        copy.pos.1 = u16::try_from(col).unwrap_or(0);
        self.copy = Some(copy);
        self.copy_show(copy);
    }

    /// Scrolls the copy mode view by `lines`, positive into the history,
    /// and moves the cursor along, like Ctrl-U and Ctrl-D in vim.
    pub(super) fn copy_scroll(&mut self, lines: isize) {
        let Some(mut copy) = self.copy else { return };
        let Some(pane) = self.panes.get_mut(&copy.pane) else {
            return;
        };
        let before = pane.scroll_offset();
        pane.scroll(lines);
        #[expect(
            clippy::cast_possible_wrap,
            reason = "scroll offsets are bounded by the scrollback, far below isize::MAX"
        )]
        let moved = pane.scroll_offset() as isize - before as isize;
        copy.pos.0 = copy.pos.0.saturating_add_signed(-moved);
        self.copy = Some(copy);
        if let Some(sel) = &mut self.selection {
            sel.head = copy.pos;
        }
    }

    pub(super) fn start_jump(&mut self) {
        if self.copy.is_none() {
            return;
        }
        self.jump = Some(Jump::default());
        self.mode = Mode::Jump;
    }

    /// The matches of `query` in every pane on screen, the focused one
    /// first, top to bottom, each labelled with a key that does not go on
    /// any match, so that typing more narrows them down instead.
    fn jump_targets(&self, query: &str) -> Vec<JumpTarget> {
        if query.is_empty() {
            return Vec::new();
        }
        let fold = !query.chars().any(char::is_uppercase);
        let norm = |s: &str| if fold { s.to_lowercase() } else { s.to_owned() };
        let wanted = norm(query);
        let mut rects = self.rects_of(&self.ws);
        rects.sort_by_key(|(id, _)| *id != self.ws.focus);
        let mut targets = Vec::new();
        // Characters that follow a match: typing one of them goes on.
        let mut next = std::collections::HashSet::new();
        for (id, rect) in rects {
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            let inner = self.inner(rect);
            let top = pane.history_len() - pane.scroll_offset();
            for (row, text) in pane
                .rows_from(top, usize::from(inner.height))
                .iter()
                .enumerate()
            {
                let text = norm(text);
                for (byte, _) in text.match_indices(&wanted) {
                    let col = text[..byte].chars().count();
                    if let Some(c) = text[byte + wanted.len()..].chars().next() {
                        next.insert(c.to_ascii_lowercase());
                    }
                    targets.push(JumpTarget {
                        pane: id,
                        pos: (top + row, sat_u16(col)),
                        row: sat_u16(row),
                        label: None,
                    });
                }
            }
        }
        // Nearest the cursor first: Enter takes it, and near ones get the
        // first labels, as in flash.nvim. Other panes after, top down.
        let at = self.copy.filter(|c| c.pane == self.ws.focus).map(|c| c.pos);
        targets.sort_by_key(|t| {
            let here = t.pane == self.ws.focus;
            let away = at.filter(|_| here).map_or((t.pos.0, 0), |(row, col)| {
                (t.pos.0.abs_diff(row), usize::from(t.pos.1.abs_diff(col)))
            });
            (!here, away)
        });
        let mut labels = JUMP_LABELS.chars().filter(|c| !next.contains(c));
        for target in &mut targets {
            target.label = labels.next();
        }
        targets
    }

    /// A key while jumping: a label jumps there, other characters narrow the
    /// matches down, Enter takes the first, Backspace takes one back, Esc
    /// goes back to copy mode where it was.
    pub(super) fn jump_key(&mut self, key: KeyEvent) {
        let Some(mut jump) = self.jump.take() else {
            self.mode = Mode::Copy;
            return;
        };
        let to = match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Copy;
                return;
            }
            // The marked one, nearest the cursor. Space too, as in the
            // which-key pick: a leading one would match every gap.
            KeyCode::Char(' ') if jump.query.is_empty() => None,
            KeyCode::Enter | KeyCode::Char(' ') => jump.targets.first().copied(),
            KeyCode::Backspace => {
                jump.query.pop();
                None
            }
            KeyCode::Char(c) if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                if let Some(target) = jump.targets.iter().find(|t| t.label == Some(c)) {
                    Some(*target)
                } else {
                    jump.query.push(c);
                    None
                }
            }
            _ => None,
        };
        if let Some(target) = to {
            // Into that pane's copy mode, at the match.
            if let Some(copy) = self.copy
                && copy.pane != target.pane
                && let Some(pane) = self.panes.get_mut(&copy.pane)
            {
                pane.scroll_to(0);
            }
            self.ws.focus(target.pane);
            let copy = CopyCursor {
                pane: target.pane,
                pos: target.pos,
            };
            self.copy = Some(copy);
            // With a selection there, the jump moves its end: two jumps
            // mark any stretch of text. One in another pane starts over.
            if self.selection.is_some_and(|s| s.pane != target.pane) {
                self.selection = None;
            }
            self.copy_show(copy);
            self.mode = Mode::Copy;
            return;
        }
        jump.targets = self.jump_targets(&jump.query);
        self.jump = Some(jump);
    }

    /// The labels of a jump over the panes, the matches marked.
    pub(super) fn draw_jump(&self, frame: &mut Frame) {
        let Some(jump) = &self.jump else { return };
        let t = theme::current();
        let matched = Style::new().fg(t.on_accent).bg(t.subtle);
        let label = Style::new()
            .fg(t.on_accent)
            .bg(t.accent)
            .add_modifier(Modifier::BOLD);
        let rects: HashMap<PaneId, Rect> = self
            .rects_of(&self.ws)
            .into_iter()
            .map(|(id, rect)| (id, self.inner(rect)))
            .collect();
        let first = Style::new()
            .fg(t.on_accent)
            .bg(t.warning)
            .add_modifier(Modifier::BOLD);
        let width = sat_u16(jump.query.chars().count());
        for (i, target) in jump.targets.iter().enumerate() {
            let Some(inner) = rects.get(&target.pane) else {
                continue;
            };
            let x = inner.x + target.pos.1;
            let y = inner.y + target.row;
            if y >= inner.bottom() || x >= inner.right() {
                continue;
            }
            let room = inner.right() - x;
            let area = Rect::new(x, y, width.min(room), 1);
            frame.buffer_mut().set_style(area, matched);
            if let Some(c) = target.label {
                let style = if i == 0 { first } else { label };
                frame.buffer_mut().set_string(x, y, c.to_string(), style);
            }
        }
    }

    /// Moves the copy cursor by words, as vim's `W`, `B` and `E` do: a word
    /// is anything between blanks, so a path or URL is one.
    fn copy_word(&mut self, motion: Word) {
        let Some(copy) = self.copy else { return };
        let Some(inner) = self.inner_of(copy.pane) else {
            return;
        };
        let Some(pane) = self.panes.get(&copy.pane) else {
            return;
        };
        let last = pane.history_len() + usize::from(inner.height).saturating_sub(1);
        // A stretch of rows around the cursor is enough to find the word.
        let first = match motion {
            Word::Back => copy.pos.0.saturating_sub(WORD_ROWS - 1),
            _ => copy.pos.0,
        };
        let count = (last + 1).saturating_sub(first).min(WORD_ROWS);
        let rows = pane.rows_from(first, count);
        let at = (copy.pos.0 - first, usize::from(copy.pos.1));
        let Some((row, col)) = word_motion(&rows, at, motion) else {
            return;
        };
        let copy = CopyCursor {
            pane: copy.pane,
            pos: (first + row, sat_u16(col)),
        };
        self.copy = Some(copy);
        self.copy_show(copy);
    }

    /// Moves the copy cursor to the next match of the last search, in its
    /// direction or, with `reverse`, the other way. Wraps around.
    pub(super) fn search_next(&mut self, reverse: bool) {
        let (Some(copy), Some((query, forward))) = (self.copy, self.search.clone()) else {
            return;
        };
        let Some(pane) = self.panes.get(&copy.pane) else {
            return;
        };
        let rows = pane.rows_text();
        match find_in_rows(&rows, copy.pos, &query, forward != reverse) {
            Some(pos) => {
                let copy = CopyCursor {
                    pane: copy.pane,
                    pos,
                };
                self.copy = Some(copy);
                self.copy_show(copy);
            }
            None => self.flash = Some(format!("{query:?} not found")),
        }
    }

    /// Scrolls pane so that the copy cursor is in view.
    fn copy_show(&mut self, copy: CopyCursor) {
        let Some(inner) = self.inner_of(copy.pane) else {
            return;
        };
        let view = self.to_view(copy.pane, copy.pos.0);
        let Some(pane) = self.panes.get_mut(&copy.pane) else {
            return;
        };
        if view < 0 {
            pane.scroll(isize::try_from(-view).unwrap_or(isize::MAX));
        } else if view >= i64::from(inner.height) {
            pane.scroll(-isize::try_from(view - i64::from(inner.height) + 1).unwrap_or(isize::MAX));
        }
        if let Some(sel) = &mut self.selection {
            sel.head = copy.pos;
        }
    }

    /// Copy mode: vim-like keys move a cursor through the pane and its
    /// history, `v` starts a selection, `y` copies it.
    pub(super) fn copy_key(&mut self, key: KeyEvent) {
        let Some(copy) = self.copy else {
            self.mode = Mode::Normal;
            return;
        };
        #[expect(
            clippy::cast_possible_wrap,
            reason = "isize is at least 32 bits wherever imkr builds"
        )]
        let half = self
            .inner_of(copy.pane)
            .map_or(1, |r| (r.height / 2).max(1) as isize);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.leave_copy(),
            KeyCode::Char('u') if ctrl => self.copy_scroll(half),
            KeyCode::Char('d') if ctrl => self.copy_scroll(-half),
            KeyCode::Char('b') if ctrl => self.copy_scroll(2 * half),
            KeyCode::Char('f') if ctrl => self.copy_scroll(-2 * half),
            KeyCode::PageUp => self.copy_scroll(2 * half),
            KeyCode::PageDown => self.copy_scroll(-2 * half),
            KeyCode::Char('k') | KeyCode::Up => self.copy_move(-1, 0),
            KeyCode::Char('j') | KeyCode::Down => self.copy_move(1, 0),
            KeyCode::Char('h') | KeyCode::Left => self.copy_move(0, -1),
            KeyCode::Char('l') | KeyCode::Right => self.copy_move(0, 1),
            KeyCode::Char('0') | KeyCode::Home => self.copy_move(0, -10_000),
            KeyCode::Char('$') | KeyCode::End => self.copy_move(0, 10_000),
            KeyCode::Char('g') => self.copy_move(-(isize::MAX / 2), 0),
            KeyCode::Char('G') => self.copy_move(isize::MAX / 2, 0),
            KeyCode::Char('/' | '?') => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::Search {
                        forward: key.code == KeyCode::Char('/'),
                    },
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
            }
            KeyCode::Char('n') => self.search_next(false),
            KeyCode::Char('N') => self.search_next(true),
            KeyCode::Char('s') => self.start_jump(),
            KeyCode::Char('i') => {
                self.config.which_key.copy_mode = !self.config.which_key.copy_mode;
                if let Err(e) = self.config.save() {
                    self.config_note = Some(format!("not saved: {e:#}"));
                }
            }
            KeyCode::Char('w') => self.copy_word(Word::Next),
            KeyCode::Char('b') if !ctrl => self.copy_word(Word::Back),
            KeyCode::Char('e') => self.copy_word(Word::End),
            // Whole lines: from this one's start, the cursor at its end;
            // j, k or a jump take more.
            KeyCode::Char('V') => {
                let width = self.inner_of(copy.pane).map_or(1, |r| r.width.max(1));
                let line_end = (copy.pos.0, width - 1);
                self.selection = Some(Selection {
                    pane: copy.pane,
                    anchor: (copy.pos.0, 0),
                    head: line_end,
                });
                let copy = CopyCursor {
                    pane: copy.pane,
                    pos: line_end,
                };
                self.copy = Some(copy);
            }
            KeyCode::Char('v' | ' ') => {
                self.selection = match self.selection {
                    Some(_) => None,
                    None => Some(Selection {
                        pane: copy.pane,
                        anchor: copy.pos,
                        head: copy.pos,
                    }),
                };
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                self.copy_selection();
                self.selection = None;
                self.leave_copy();
            }
            _ => {}
        }
    }

    /// Moves the active workspace into `hidden`, if it has any panes.
    pub(super) fn stash(&mut self) {
        let ws = std::mem::replace(&mut self.ws, Workspace::empty());
        if !ws.is_empty() {
            self.hidden.insert(self.workspace, ws);
        }
    }

    /// An image from the clipboard of the machine the terminal is on,
    /// pasted into the focused pane as a file here: an agent takes
    /// a pasted image path as the image. Files older than three days go.
    pub(super) fn paste_image(&mut self, data: &str, ending: &str) -> Reply {
        if !matches!(ending, "png" | "jpg" | "webp" | "gif") {
            return Err(format!("not an image ending: {ending}"));
        }
        let bytes = crate::clipboard::unbase64(data).ok_or("the image did not arrive whole")?;
        let dir = paste_dir().ok_or("no home directory")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let old = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_hours(72));
                if old {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let path = dir.join(format!("{stamp}.{ending}"));
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|e| e.to_string())?;
            file.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        let text = path.to_string_lossy().into_owned();
        self.paste(&text).map_err(|e| format!("{e:#}"))?;
        self.flash = Some(format!(
            "image pasted ({} KB) as {}",
            bytes.len() / 1024,
            tilde(&path)
        ));
        Ok(serde_json::json!({ "path": text }))
    }

    pub(super) fn paste(&mut self, text: &str) -> Result<()> {
        // Pasted into imkr's own lines, not the pane behind them.
        if self.mode == Mode::Notes
            && let Some(pad) = &mut self.notepad
            && let Some(pane) = self.panes.get_mut(&pad.pane)
        {
            // Terminals send line breaks of a paste as \r as well as \n.
            let lines: Vec<&str> = text
                .split(['\n', '\r'])
                .map(str::trim_end)
                .filter(|l| !l.is_empty())
                .collect();
            match lines.as_slice() {
                [] => {}
                [one] => pad.input.push_str(one),
                // Several lines: each one a note, the typed line first.
                many => {
                    let first = std::mem::take(&mut pad.input);
                    for (i, line) in many.iter().enumerate() {
                        let text = if i == 0 {
                            format!("{first}{line}")
                        } else {
                            (*line).to_owned()
                        };
                        if !text.trim().is_empty() {
                            pane.notes.push(crate::persist::Note {
                                text: text.trim().to_owned(),
                                sent: false,
                            });
                        }
                    }
                }
            }
            pad.selected = None;
            return Ok(());
        }
        if self.mode == Mode::Prompt
            && let Some(prompt) = &mut self.prompt
        {
            let joined: Vec<&str> = text
                .split(['\n', '\r'])
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            prompt.text.push_str(&joined.join(" "));
            return Ok(());
        }
        let target = self.input_pane();
        let Some(pane) = self.panes.get_mut(&target) else {
            return Ok(());
        };
        pane.note_input();
        let bracketed = pane.screen().screen().bracketed_paste();
        // A bracketed paste lands in the input line and is not sent,
        // however many lines it has; without it the newlines send it.
        pane.note_typed(if bracketed {
            b"pasted"
        } else {
            text.as_bytes()
        });
        // One write: a pane that does not read takes all of it or nothing,
        // never an open bracket.
        let bytes = if bracketed {
            [b"\x1b[200~", text.as_bytes(), b"\x1b[201~"].concat()
        } else {
            text.replace('\n', "\r").into_bytes()
        };
        Ok(pane.write(&bytes)?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Word;
    use super::{find_in_rows, word_motion};

    #[test]
    fn words_move_like_vim_big_words() {
        let rows: Vec<String> = ["cargo test --release", "", "  src/app.rs:42 failed"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        // w: the next word, over the blank row.
        assert_eq!(word_motion(&rows, (0, 0), Word::Next), Some((0, 6)));
        assert_eq!(word_motion(&rows, (0, 11), Word::Next), Some((2, 2)));
        // e: the end of this word, then of the next; a path is one word.
        assert_eq!(word_motion(&rows, (0, 0), Word::End), Some((0, 4)));
        assert_eq!(word_motion(&rows, (2, 2), Word::End), Some((2, 14)));
        // b: back to the start of the word before.
        assert_eq!(word_motion(&rows, (2, 2), Word::Back), Some((0, 11)));
        assert_eq!(word_motion(&rows, (0, 8), Word::Back), Some((0, 6)));
        assert_eq!(word_motion(&rows, (0, 0), Word::Back), None);
    }

    #[test]
    fn search_finds_matches_both_ways_and_wraps() {
        let rows: Vec<String> = ["error one", "ok", "Error two", "ok"]
            .map(String::from)
            .to_vec();
        assert_eq!(find_in_rows(&rows, (0, 0), "error", true), Some((2, 0)));
        assert_eq!(find_in_rows(&rows, (2, 0), "error", true), Some((0, 0)));
        assert_eq!(find_in_rows(&rows, (3, 0), "error", false), Some((2, 0)));
        assert_eq!(find_in_rows(&rows, (3, 0), "Error", false), Some((2, 0)));
        assert_eq!(find_in_rows(&rows, (2, 0), "Error", true), Some((2, 0)));
        assert_eq!(find_in_rows(&rows, (0, 0), "missing", true), None);
    }
}
