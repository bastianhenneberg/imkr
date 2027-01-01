//! The terminal each pane draws into: `alacritty_terminal`, behind the
//! methods imkr used from `vt100` before (`process`, `screen()`, `cell`,
//! `contents_between`, `scrollback` …), so the rest reads the same.
//!
//! Rows are view rows, as on the screen; `scrollback` is how far the view
//! is moved into the history. What the terminal answers programs (cursor
//! position, colours, size) is collected and taken with `answers`.

use crate::locks::Recover;
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Flags, Hyperlink};
use alacritty_terminal::term::{Config, Osc52, TermMode};
use alacritty_terminal::vte::ansi::{self, NamedColor, Processor};

/// A colour as programs set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Idx(u8),
    Rgb(u8, u8, u8),
}

/// How a cell looks: its colours and attributes as the program set them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    /// `Style::BOLD`, `DIM`, `ITALIC`, `UNDERLINE`, `INVERSE`, or-ed.
    pub attrs: u8,
}

impl Style {
    /// A cell nothing was set for.
    pub const PLAIN: Self = Self {
        fg: Color::Default,
        bg: Color::Default,
        attrs: 0,
    };
    pub const BOLD: u8 = 1;
    pub const DIM: u8 = 2;
    pub const ITALIC: u8 = 4;
    pub const UNDERLINE: u8 = 8;
    pub const INVERSE: u8 = 16;

    fn of(cell: &alacritty_terminal::term::cell::Cell) -> Self {
        let mut attrs = 0;
        for (flag, bit) in [
            (Flags::BOLD, Self::BOLD),
            (Flags::DIM, Self::DIM),
            (Flags::ITALIC, Self::ITALIC),
            (Flags::ALL_UNDERLINES, Self::UNDERLINE),
            (Flags::INVERSE, Self::INVERSE),
        ] {
            if cell.flags.intersects(flag) {
                attrs |= bit;
            }
        }
        Self {
            fg: convert(cell.fg),
            bg: convert(cell.bg),
            attrs,
        }
    }
}

/// Which mouse events a program asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseProtocolMode {
    None,
    PressRelease,
    ButtonMotion,
    AnyMotion,
}

/// How mouse events are encoded for the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseProtocolEncoding {
    Default,
    Utf8,
    Sgr,
}

/// What the terminal tells imkr while reading: answers for the program,
/// and the size and colours to answer with.
#[derive(Clone)]
struct Listener {
    answers: Arc<Mutex<Vec<u8>>>,
    size: Arc<Mutex<WindowSize>>,
    /// The title the program set (OSC 0/2), `None` after a reset.
    title: Arc<Mutex<Option<String>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let answer = match event {
            Event::Title(title) => {
                *self.title.lock_ok() = Some(title);
                return;
            }
            Event::ResetTitle => {
                *self.title.lock_ok() = None;
                return;
            }
            Event::PtyWrite(text) => text,
            Event::TextAreaSizeRequest(format) => format(*self.size.lock_ok()),
            // Colours nobody set: a plain dark terminal's, near enough for
            // programs choosing light or dark.
            Event::ColorRequest(index, format) => {
                let rgb = match index {
                    i if i == NamedColor::Background as usize => ansi::Rgb {
                        r: 0x1e,
                        g: 0x1e,
                        b: 0x2e,
                    },
                    _ => ansi::Rgb {
                        r: 0xcd,
                        g: 0xd6,
                        b: 0xf4,
                    },
                };
                format(rgb)
            }
            _ => return,
        };
        self.answers.lock_ok().extend_from_slice(answer.as_bytes());
    }
}

struct Size {
    rows: usize,
    cols: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// The hyperlink a cell is part of: what a program marked with OSC 8
/// (`ESC ] 8 ; ; URI`). Kept in the cells, it moves with their text when
/// the screen scrolls or its rows wrap anew, and text written over it
/// takes it away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link(Hyperlink);

impl Link {
    pub fn uri(&self) -> &str {
        self.0.uri()
    }
}

/// The fewest columns a terminal has: a wide character needs two.
/// `alacritty_terminal` never ends shrinking a grid to less than that with
/// one in it, and takes more memory all the while (#2097).
const MIN_COLS: u16 = 2;

/// `rows` and `cols`, or the smallest a terminal and its pty may have.
pub fn at_least(rows: u16, cols: u16) -> (u16, u16) {
    (rows.max(1), cols.max(MIN_COLS))
}

/// A terminal: what a program wrote, as cells, with its history.
pub struct Parser {
    term: alacritty_terminal::Term<Listener>,
    processor: Processor,
    listener: Listener,
}

/// A cell of the view.
pub struct Cell<'a>(&'a alacritty_terminal::term::cell::Cell);

impl Parser {
    pub fn new(rows: u16, cols: u16, scrollback: usize) -> Self {
        let (rows, cols) = at_least(rows, cols);
        let listener = Listener {
            answers: Arc::default(),
            title: Arc::default(),
            size: Arc::new(Mutex::new(WindowSize {
                num_lines: rows,
                num_cols: cols,
                cell_width: 0,
                cell_height: 0,
            })),
        };
        let config = Config {
            scrolling_history: scrollback,
            // Copies to the clipboard are passed on by `clipboard`, which
            // sees the sequence first.
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        let size = Size {
            rows: usize::from(rows),
            cols: usize::from(cols),
        };
        Self {
            term: alacritty_terminal::Term::new(config, &size, listener.clone()),
            processor: Processor::new(),
            listener,
        }
    }

    pub fn process(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
    }

    /// Shows what was held back for the end of a synchronized update
    /// (`CSI ? 2026 h`), which would be missing from the state otherwise.
    pub fn show_held(&mut self) {
        if self.processor.sync_bytes_count() > 0 {
            self.processor.stop_sync(&mut self.term);
        }
    }

    /// From here on what is written is part of a hyperlink to `uri`, or
    /// with `None` of none: the program's OSC 8, which `links::LinkScanner`
    /// takes out of the output.
    pub fn set_link(&mut self, uri: Option<&str>) {
        let link = uri.map(|uri| ansi::Hyperlink {
            id: None,
            uri: uri.to_owned(),
        });
        ansi::Handler::set_hyperlink(&mut self.term, link);
    }

    /// What the terminal answered the program since the last call, to
    /// write back to it.
    pub fn answers(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.listener.answers.lock_ok())
    }

    /// The title the program gave its terminal, as it set it.
    pub fn title(&self) -> Option<String> {
        self.listener.title.lock_ok().clone()
    }

    /// Sets the title, for a terminal taken over by `imkr update`.
    pub fn set_title(&mut self, title: Option<String>) {
        *self.listener.title.lock_ok() = title;
    }

    /// The same terminal, as vt100 split it into parser and screen.
    pub fn screen(&self) -> &Self {
        self
    }

    pub fn screen_mut(&mut self) -> &mut Self {
        self
    }

    /// New size; long lines wrap anew instead of being cut.
    pub fn set_size(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = at_least(rows, cols);
        self.term.resize(Size {
            rows: usize::from(rows),
            cols: usize::from(cols),
        });
        let mut size = self.listener.size.lock_ok();
        size.num_lines = rows;
        size.num_cols = cols;
    }

    /// (rows, columns)
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the terminal is sized from u16 rows and columns"
    )]
    pub fn size(&self) -> (u16, u16) {
        (self.term.screen_lines() as u16, self.term.columns() as u16)
    }

    /// How many lines the history holds.
    pub fn history_len(&self) -> usize {
        self.term.grid().history_size()
    }

    /// How far the view is moved into the history.
    pub fn scrollback(&self) -> usize {
        self.term.grid().display_offset()
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "bounded by the history, a few thousand lines"
    )]
    pub fn set_scrollback(&mut self, rows: usize) {
        let now = self.scrollback() as i64;
        let wanted = rows.min(self.history_len()) as i64;
        if wanted != now {
            self.term
                .scroll_display(Scroll::Delta((wanted - now) as i32));
        }
    }

    /// The grid line view row `row` shows.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "bounded by the history, a few thousand lines"
    )]
    fn line(&self, row: u16) -> Line {
        Line(i32::from(row) - self.scrollback() as i32)
    }

    /// The grid line of absolute row `abs`, 0 the oldest of the history.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "bounded by the history, a few thousand lines"
    )]
    fn abs_line(&self, abs: usize) -> Line {
        Line(abs as i32 - self.history_len() as i32)
    }

    pub fn cell(&self, row: u16, col: u16) -> Option<Cell<'_>> {
        let (rows, cols) = self.size();
        if row >= rows || col >= cols {
            return None;
        }
        Some(Cell(
            &self.term.grid()[self.line(row)][Column(usize::from(col))],
        ))
    }

    /// The cell at `row`, `col` of what the program shows now, however far
    /// the user has scrolled up.
    pub fn live_cell(&self, row: u16, col: u16) -> Option<Cell<'_>> {
        let (rows, cols) = self.size();
        (row < rows && col < cols)
            .then(|| Cell(&self.term.grid()[Line(i32::from(row))][Column(usize::from(col))]))
    }

    /// The cursor as (row, column) on the screen, not the view.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the cursor lies on the screen, sized from u16, and is clamped at 0"
    )]
    pub fn cursor_position(&self) -> (u16, u16) {
        let point = self.term.grid().cursor.point;
        (point.line.0.max(0) as u16, point.column.0 as u16)
    }

    /// Where the cursor is as text: the absolute row it is on (0 the
    /// oldest of the history, as `abs_row` counts) and how many chars of
    /// that row lie before it, blanks included, as `abs_row_styled` adds
    /// them. `None` while the program hides it.
    pub fn cursor_chars(&self) -> Option<(usize, usize)> {
        if self.hide_cursor() {
            return None;
        }
        let (row, col) = self.cursor_position();
        let abs = self.history_len() + usize::from(row);
        let line = self.abs_line(abs);
        let cells = &self.term.grid()[line];
        let before = (0..usize::from(col).min(self.term.columns()))
            .map(|col| &cells[Column(col)])
            .filter(|cell| {
                !cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            })
            .map(|cell| 1 + cell.zerowidth().map_or(0, <[char]>::len))
            .sum();
        Some((abs, before))
    }

    pub fn hide_cursor(&self) -> bool {
        !self.term.mode().contains(TermMode::SHOW_CURSOR)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    pub fn application_cursor(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    pub fn alternate_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn mouse_protocol_mode(&self) -> MouseProtocolMode {
        let mode = self.term.mode();
        if mode.contains(TermMode::MOUSE_MOTION) {
            MouseProtocolMode::AnyMotion
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            MouseProtocolMode::ButtonMotion
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            MouseProtocolMode::PressRelease
        } else {
            MouseProtocolMode::None
        }
    }

    pub fn mouse_protocol_encoding(&self) -> MouseProtocolEncoding {
        let mode = self.term.mode();
        if mode.contains(TermMode::SGR_MOUSE) {
            MouseProtocolEncoding::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            MouseProtocolEncoding::Utf8
        } else {
            MouseProtocolEncoding::Default
        }
    }

    /// The text of grid line `line` from `from` to `to` (exclusive).
    fn line_text(&self, line: Line, from: u16, to: u16) -> String {
        let row = &self.term.grid()[line];
        let to = usize::from(to).min(self.term.columns());
        let mut out = String::new();
        for col in usize::from(from)..to {
            let cell = &row[Column(col)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            out.push(cell.c);
            if let Some(extra) = cell.zerowidth() {
                out.extend(extra);
            }
        }
        out
    }

    fn line_wrapped(&self, line: Line) -> bool {
        let last = self.term.columns() - 1;
        self.term.grid()[line][Column(last)]
            .flags
            .contains(Flags::WRAPLINE)
    }

    /// The text of the view from (`start_row`, `start_col`) to
    /// (`end_row`, `end_col`) exclusive; rows that wrap are joined.
    pub fn contents_between(
        &self,
        start_row: u16,
        start_col: u16,
        end_row: u16,
        end_col: u16,
    ) -> String {
        let (rows, cols) = self.size();
        let end_row = end_row.min(rows.saturating_sub(1));
        let mut out = String::new();
        for row in start_row..=end_row {
            let from = if row == start_row { start_col } else { 0 };
            let to = if row == end_row { end_col } else { cols };
            let line = self.line(row);
            let text = self.line_text(line, from, to);
            if row != end_row && self.line_wrapped(line) {
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end());
                if row != end_row {
                    out.push('\n');
                }
            }
        }
        out
    }

    /// The whole view as text.
    pub fn contents(&self) -> String {
        let (rows, cols) = self.size();
        let text = self.contents_between(0, 0, rows.saturating_sub(1), cols);
        text.trim_end().to_owned()
    }

    /// Each view row from `start` for `width` columns, as text.
    pub fn rows(&self, start: u16, width: u16) -> impl Iterator<Item = String> + '_ {
        let (rows, _) = self.size();
        (0..rows).map(move |row| {
            self.line_text(self.line(row), start, start.saturating_add(width))
                .trim_end()
                .to_owned()
        })
    }

    /// The text of absolute row `abs` (0 the oldest of the history) from
    /// `from` to `to` exclusive, and whether it goes on in the next.
    pub fn abs_row(&self, abs: usize, from: u16, to: u16) -> Option<(String, bool)> {
        let (rows, _) = self.size();
        if abs >= self.history_len() + usize::from(rows) {
            return None;
        }
        let line = self.abs_line(abs);
        Some((self.line_text(line, from, to), self.line_wrapped(line)))
    }

    /// What the program shows now, row by row, however far the user has
    /// scrolled up, and whether a row goes on in the next.
    pub fn live_rows(&self) -> impl Iterator<Item = (String, bool)> + '_ {
        let (rows, cols) = self.size();
        let top = self.history_len();
        (top..top + usize::from(rows)).filter_map(move |row| self.abs_row(row, 0, cols))
    }

    /// Like `abs_row`, with each cell's look: the text is appended to
    /// `text`, and for each cell how many chars it added, its style and the
    /// hyperlink it is part of to `cells`. Whether the row goes on in the
    /// next, `None` past the end.
    pub fn abs_row_styled(
        &self,
        abs: usize,
        text: &mut String,
        cells: &mut Vec<(usize, Style, Option<Link>)>,
    ) -> Option<bool> {
        let (rows, cols) = self.size();
        if abs >= self.history_len() + usize::from(rows) {
            return None;
        }
        let line = self.abs_line(abs);
        let row = &self.term.grid()[line];
        for col in 0..usize::from(cols).min(self.term.columns()) {
            let cell = &row[Column(col)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let mut count = 1;
            text.push(cell.c);
            if let Some(extra) = cell.zerowidth() {
                count += extra.len();
                text.extend(extra);
            }
            cells.push((count, Style::of(cell), cell.hyperlink().map(Link)));
        }
        Some(self.line_wrapped(line))
    }

    /// The screen (not the history) as escape codes that draw it again in a
    /// fresh terminal of the same size, with the cursor, the colours printed
    /// in next and the modes programs set: what `imkr update` hands over.
    pub fn state_formatted(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mode = *self.term.mode();
        if mode.contains(TermMode::ALT_SCREEN) {
            out.extend_from_slice(b"\x1b[?1049h");
        }
        out.extend_from_slice(b"\x1b[H\x1b[2J\x1b[0m");
        let (rows, cols) = self.size();
        for row in 0..rows {
            out.extend_from_slice(format!("\x1b[{};1H", row + 1).as_bytes());
            let line = Line(i32::from(row));
            let mut last = String::new();
            for col in 0..cols {
                let cell = &self.term.grid()[line][Column(usize::from(col))];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let sgr = sgr(cell);
                if sgr != last {
                    out.extend_from_slice(sgr.as_bytes());
                    last = sgr;
                }
                out.extend_from_slice(text(cell).as_bytes());
            }
            out.extend_from_slice(b"\x1b[0m");
        }
        let (row, col) = self.cursor_position();
        out.extend_from_slice(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
        let cursor = &self.term.grid().cursor;
        if cursor.input_needs_wrap {
            // Behind the last column, where only a character printed there
            // takes it.
            let line = &self.term.grid()[cursor.point.line];
            let mut at = cursor.point.column;
            if line[at].flags.contains(Flags::WIDE_CHAR_SPACER) {
                at -= 1;
                out.push(b'\x08');
            }
            out.extend_from_slice((sgr(&line[at]) + &text(&line[at])).as_bytes());
        }
        out.extend_from_slice(sgr(&cursor.template).as_bytes());
        for (flag, code) in [
            (TermMode::BRACKETED_PASTE, "2004"),
            (TermMode::APP_CURSOR, "1"),
            (TermMode::MOUSE_REPORT_CLICK, "1000"),
            (TermMode::MOUSE_DRAG, "1002"),
            (TermMode::MOUSE_MOTION, "1003"),
            (TermMode::SGR_MOUSE, "1006"),
            (TermMode::UTF8_MOUSE, "1005"),
            (TermMode::FOCUS_IN_OUT, "1004"),
        ] {
            if mode.contains(flag) {
                out.extend_from_slice(format!("\x1b[?{code}h").as_bytes());
            }
        }
        if !mode.contains(TermMode::SHOW_CURSOR) {
            out.extend_from_slice(b"\x1b[?25l");
        }
        if !mode.contains(TermMode::LINE_WRAP) {
            out.extend_from_slice(b"\x1b[?7l");
        }
        out
    }
}

/// What is printed to get `cell`, see `shown`.
fn text(cell: &alacritty_terminal::term::cell::Cell) -> String {
    let extra = cell.zerowidth().unwrap_or_default();
    std::iter::once(shown(cell))
        .chain(extra.iter().copied())
        .collect()
}

/// What a cell looks like. A tab stays in the cell it was printed to: sent
/// on, it would move the cursor of the terminal that shows the cell.
fn shown(cell: &alacritty_terminal::term::cell::Cell) -> char {
    if cell.c.is_control() { ' ' } else { cell.c }
}

/// The SGR sequence that sets `cell`'s look from scratch.
fn sgr(cell: &alacritty_terminal::term::cell::Cell) -> String {
    let mut codes = vec!["0".to_owned()];
    let flags = cell.flags;
    for (flag, code) in [
        (Flags::BOLD, "1"),
        (Flags::DIM, "2"),
        (Flags::ITALIC, "3"),
        (Flags::UNDERLINE, "4"),
        (Flags::INVERSE, "7"),
        (Flags::HIDDEN, "8"),
        (Flags::STRIKEOUT, "9"),
    ] {
        if flags.contains(flag) {
            codes.push(code.to_owned());
        }
    }
    for (color, base) in [(convert(cell.fg), 30), (convert(cell.bg), 40)] {
        match color {
            Color::Default => {}
            Color::Idx(i) if i < 8 => codes.push((base + u16::from(i)).to_string()),
            Color::Idx(i) if i < 16 => codes.push((base + 60 + u16::from(i) - 8).to_string()),
            Color::Idx(i) => codes.push(format!("{};5;{i}", base + 8)),
            Color::Rgb(r, g, b) => codes.push(format!("{};2;{r};{g};{b}", base + 8)),
        }
    }
    format!("\x1b[{}m", codes.join(";"))
}

#[expect(clippy::cast_possible_truncation, reason = "below 16, or capped at 7")]
fn convert(color: ansi::Color) -> Color {
    match color {
        ansi::Color::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        ansi::Color::Indexed(i) => Color::Idx(i),
        ansi::Color::Named(named) => {
            let n = named as usize;
            match named {
                NamedColor::Foreground
                | NamedColor::Background
                | NamedColor::Cursor
                | NamedColor::BrightForeground
                | NamedColor::DimForeground => Color::Default,
                _ if n < 16 => Color::Idx(n as u8),
                // The dim ones: their plain colour.
                _ => Color::Idx((n.saturating_sub(259)).min(7) as u8),
            }
        }
    }
}

impl Cell<'_> {
    /// The right half of a wide character, drawn by its left half.
    pub fn is_wide_continuation(&self) -> bool {
        self.0
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
    }

    pub fn has_contents(&self) -> bool {
        shown(self.0) != ' ' || self.0.zerowidth().is_some()
    }

    /// As it looks: without control characters.
    pub fn contents(&self) -> String {
        let mut text = shown(self.0).to_string();
        if let Some(extra) = self.0.zerowidth() {
            text.extend(extra);
        }
        text
    }

    pub fn fgcolor(&self) -> Color {
        convert(self.0.fg)
    }

    pub fn bgcolor(&self) -> Color {
        convert(self.0.bg)
    }

    pub fn bold(&self) -> bool {
        self.0.flags.contains(Flags::BOLD)
    }

    pub fn dim(&self) -> bool {
        self.0.flags.contains(Flags::DIM)
    }

    /// Whether the row goes on in the next one: the program wrote past
    /// the last column (only ever true for a row's last cell).
    pub fn wraps(&self) -> bool {
        self.0.flags.contains(Flags::WRAPLINE)
    }

    pub fn italic(&self) -> bool {
        self.0.flags.contains(Flags::ITALIC)
    }

    pub fn underline(&self) -> bool {
        self.0.flags.intersects(Flags::ALL_UNDERLINES)
    }

    pub fn inverse(&self) -> bool {
        self.0.flags.contains(Flags::INVERSE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As in a pane made one column wide (#2097). The size is looked at
    /// before anything wide is written: without a least one this would not
    /// fail but take all memory.
    #[test]
    fn a_wide_character_fits_in_the_narrowest_terminal() {
        let mut narrow = Parser::new(3, 1, 100);
        assert_eq!(narrow.size(), (3, 2));
        narrow.process("漢字 🐝".as_bytes());
        let mut wide = Parser::new(3, 20, 100);
        wide.set_size(3, 1);
        assert_eq!(wide.size(), (3, 2));
        wide.set_size(3, 20);
        wide.process("漢字漢字 🐝🐝".as_bytes());
        wide.set_size(0, 0);
        assert_eq!(wide.size(), (1, 2));
        wide.set_size(3, 20);
        assert_eq!(wide.contents().trim_end(), "漢字漢字 🐝🐝");
    }

    /// What a program goes on with after an update looks as if there had been
    /// none: after a line that is exactly full, and in the colour it had set.
    #[test]
    fn a_program_goes_on_where_and_how_it_was() {
        for before in [
            "12345678",
            "1234567\u{e9}",
            "123456\u{4e2d}",
            "1234567e\u{301}",
            "\x1b[31m12345678",
            "ab\x1b[1;32;44m",
            "12345678\x1b[3m",
            "12345678\x1b[1;8H",
            "\x1b[?7l123456789",
        ] {
            let mut whole = Parser::new(3, 8, 0);
            whole.process(before.as_bytes());
            let mut next = Parser::new(3, 8, 0);
            next.process(&whole.state_formatted());
            for parser in [&mut whole, &mut next] {
                parser.process(b"xy");
            }
            let shown = |p: &Parser| String::from_utf8(p.state_formatted()).unwrap();
            assert_eq!(shown(&next), shown(&whole), "{before:?}");
        }
    }

    #[test]
    fn text_colours_and_history() {
        let mut p = Parser::new(3, 20, 100);
        p.process(b"hi \x1b[31mred\x1b[0m");
        assert_eq!(p.cell(0, 3).unwrap().contents(), "r");
        assert_eq!(p.cell(0, 3).unwrap().fgcolor(), Color::Idx(1));
        assert_eq!(p.cell(0, 0).unwrap().fgcolor(), Color::Default);
        for i in 0..10 {
            p.process(format!("\r\nline {i}").as_bytes());
        }
        assert_eq!(p.history_len(), 8);
        assert_eq!(p.contents(), "line 7\nline 8\nline 9");
        p.set_scrollback(2);
        assert_eq!(p.scrollback(), 2);
        assert_eq!(p.contents_between(0, 0, 0, 20), "line 5");
        assert_eq!(p.abs_row(0, 0, 20).unwrap().0.trim_end(), "hi red");
    }

    #[test]
    fn long_lines_wrap_again_when_wider() {
        let mut p = Parser::new(3, 10, 100);
        p.process(b"0123456789abcdef");
        assert!(p.abs_row(0, 0, 10).unwrap().1);
        p.set_size(3, 20);
        assert_eq!(p.contents(), "0123456789abcdef");
    }

    #[test]
    fn answers_the_program() {
        let mut p = Parser::new(5, 10, 0);
        p.process(b"ab\x1b[6n");
        assert_eq!(p.answers(), b"\x1b[1;3R");
        let got = p.answers();
        assert!(got.is_empty(), "{got:?}");
    }

    /// Answers go to the program as if typed: whatever a printed file
    /// asks, none may press Enter or repeat words of the question.
    #[test]
    fn no_answer_types_what_the_question_said() {
        let asks = [
            "\x1b[c",
            "\x1b[>c",
            "\x1b[5n",
            "\x1b[6n",
            "\x1b[?u",
            "\x1b[14t",
            "\x1b[18t",
            "\x1b[21t",
            "\x1b[?2004$p",
            "\x1b[4$p",
            "\x1b[>q",
            "\x1bP$qowned\r\x1b\\",
            "\x1bP+q6f776e6564\x1b\\",
            "\x1b]10;?;owned\x07",
            "\x1b]4;1;?;owned;?\x07",
            "\x1b]52;c;?\x07",
            "\x1b]0;owned\x07\x1b[21t",
            "\x1b_Gi=owned\r\x1b\\",
            "\x05",
        ];
        let mut p = Parser::new(5, 10, 0);
        let mut answered = 0;
        for ask in asks {
            p.process(ask.as_bytes());
            let answer = String::from_utf8(p.answers()).unwrap();
            answered += usize::from(!answer.is_empty());
            let typed = answer.contains(['\r', '\n']) || answer.contains("owned");
            assert!(!typed, "{ask:?} answered {answer:?}");
        }
        assert!(answered > 5, "only {answered} answered");
    }

    /// A tab sent on moved everything behind it, as on a phone or after an
    /// update.
    #[test]
    fn a_tab_in_a_saved_screen_moves_nothing() {
        let mut p = Parser::new(2, 20, 0);
        p.process(b"a\tb\tc|");
        let saved = p.state_formatted();
        assert!(!saved.contains(&b'\t'));
        let mut again = Parser::new(2, 20, 0);
        again.process(&saved);
        for (col, text) in [(0, "a"), (1, " "), (8, "b"), (16, "c"), (17, "|")] {
            assert_eq!(again.cell(0, col).unwrap().contents(), text, "column {col}");
        }
    }

    #[test]
    fn the_screen_draws_itself_again() {
        let mut p = Parser::new(3, 12, 0);
        p.process(b"\x1b[1;32mgreen\x1b[0m x\r\n\xe4\xbd\xa0\xe5\xa5\xbd\x1b[?2004h");
        let mut again = Parser::new(3, 12, 0);
        again.process(&p.state_formatted());
        assert_eq!(again.contents(), p.contents());
        assert_eq!(again.cursor_position(), p.cursor_position());
        assert!(again.cell(0, 0).unwrap().bold());
        assert_eq!(again.cell(0, 0).unwrap().fgcolor(), Color::Idx(2));
        assert!(again.bracketed_paste());
    }
}
