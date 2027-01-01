//! Text an input method is still composing. It stands at the cursor, in the
//! window only: the session gets what comes of it.

use std::ops::Range;

use imkr::embed::grid::Parser;

/// More is kept from view. Nobody reads that much before it is decided.
const LONGEST: usize = 2000;

pub struct Composed {
    /// The text as one row of cells, as wide as it needs to be.
    row: Parser,
    text: Vec<u16>,
    /// The column each of `text` begins in, and the one behind it.
    columns: Vec<u16>,
    /// The part being decided on, or an empty one where the caret stands.
    chosen: Range<usize>,
}

/// Which columns of the composed text are seen, and from where on the
/// screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// The first of the screen's columns it stands in.
    pub col: u16,
    /// How many of its own are left out before that.
    pub hidden: u16,
    /// How many are seen.
    pub width: u16,
}

impl Composed {
    /// `chosen` counts as input methods do, in UTF-16. Without it the caret
    /// is at the end. `None` for no text.
    pub fn new(text: &str, chosen: Option<Range<usize>>) -> Option<Self> {
        // One for one, or what `chosen` counts would be off.
        let text: String = text
            .chars()
            .take(LONGEST)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let units: Vec<u16> = text.encode_utf16().collect();
        if units.is_empty() {
            return None;
        }
        let end = units.len();
        let chosen = chosen.map_or(end..end, |chosen| {
            let from = chosen.start.min(end);
            from..chosen.end.clamp(from, end)
        });
        // Two columns a character, and the cursor behind the last.
        let cols = u16::try_from(2 * text.chars().count() + 2).unwrap_or(u16::MAX);
        let mut row = Parser::new(1, cols, 0);
        row.process(b"\x1b[4m");
        let mut columns = Vec::with_capacity(end + 1);
        let mut written = [0; 4];
        for c in text.chars() {
            let look: &[u8] = if chosen.contains(&columns.len()) {
                b"\x1b[7m"
            } else {
                b"\x1b[27m"
            };
            row.process(look);
            let (_, col) = row.cursor_position();
            columns.extend(std::iter::repeat_n(col, c.len_utf16()));
            row.process(c.encode_utf8(&mut written).as_bytes());
        }
        columns.push(row.cursor_position().1);
        Some(Self {
            row,
            text: units,
            columns,
            chosen,
        })
    }

    pub fn row(&self) -> &Parser {
        &self.row
    }

    /// In UTF-16.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn chosen(&self) -> Range<usize> {
        self.chosen.clone()
    }

    /// The column of the caret, where there is one.
    pub fn caret(&self) -> Option<u16> {
        let caret = self.chosen.is_empty().then_some(self.chosen.start)?;
        Some(self.column(caret))
    }

    /// The part of `text` that is in `range`, which may lie.
    pub fn text(&self, range: &Range<usize>) -> Option<String> {
        self.text.get(range.clone()).map(String::from_utf16_lossy)
    }

    /// The column what is at `at` in UTF-16 begins in.
    pub fn column(&self, at: usize) -> u16 {
        let last = self.columns.len() - 1;
        self.columns[at.min(last)]
    }

    /// Where it stands with the cursor in column `cursor` of `cols`: from
    /// there on, or further left if that lacks room. Of a text longer than
    /// the row its end is seen.
    pub fn place(&self, cursor: u16, cols: u16) -> Place {
        let all = self.column(self.len());
        let width = all.min(cols);
        Place {
            col: cursor.min(cols - width),
            hidden: all - width,
            width,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Composed, Place};

    fn composed(text: &str) -> Composed {
        Composed::new(text, None).unwrap()
    }

    #[test]
    fn it_stands_at_the_cursor_and_moves_left_only_for_room() {
        let place = |text: &str, cursor| {
            let Place { col, hidden, width } = composed(text).place(cursor, 10);
            (col, hidden, width)
        };
        assert_eq!(place("にほ", 3), (3, 0, 4));
        assert_eq!(place("にほ", 6), (6, 0, 4));
        assert_eq!(place("にほ", 8), (6, 0, 4));
        // The end of what is too long, whole characters or not.
        assert_eq!(place("にほんごを", 4), (0, 0, 10));
        assert_eq!(place("にほんごをa", 4), (0, 1, 10));
    }

    /// An emoji is two in UTF-16 and two columns wide, a letter one of each,
    /// a mark belongs to the letter before it.
    #[test]
    fn places_are_found_by_what_input_methods_count() {
        let text = composed("a😀に\u{301}b");
        let columns: Vec<u16> = (0..=6).map(|at| text.column(at)).collect();
        assert_eq!(columns, [0, 1, 1, 3, 5, 5, 6]);
        assert_eq!(text.column(99), 6, "beyond the end");
        assert_eq!(text.text(&(1..3)).as_deref(), Some("😀"));
        assert_eq!(text.text(&(3..99)), None);
    }

    #[test]
    fn a_part_is_chosen_or_the_caret_stands() {
        assert_eq!(composed("にほ").caret(), Some(4));
        let caret = Composed::new("にほ", Some(1..1)).unwrap();
        assert_eq!(caret.caret(), Some(2));
        let part = Composed::new("にほ", Some(1..9)).unwrap();
        assert_eq!((part.caret(), part.chosen()), (None, 1..2));
        let inverse = |col| part.row().cell(0, col).unwrap().inverse();
        assert_eq!((inverse(0), inverse(2)), (false, true));
        assert!(Composed::new("", Some(0..0)).is_none());
    }

    /// It comes from another program and goes through a terminal's parser.
    #[test]
    fn nothing_in_it_is_a_command() {
        let text = composed("a\x1b[2Jb\n\u{9b}c");
        assert_eq!(text.row().contents(), "a [2Jb  c");
        assert_eq!(text.len(), 9);
        assert!(composed(&"に".repeat(9999)).len() < 9999);
    }
}
