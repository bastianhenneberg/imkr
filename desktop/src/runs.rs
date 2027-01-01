//! A row of the grid as what is painted: the colours behind the text, the
//! text in one piece, and where each of its characters belongs.
//!
//! Every character keeps its own column. A font gives a wide character or an
//! emoji the width it likes, and laid out one after another everything
//! behind it on the row would be off.

use imkr::embed::grid::{Cell, Parser, Rgb};

use crate::boxes;
use crate::palette::{Palette, faint};

/// Which of a font's four faces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Face {
    pub bold: bool,
    pub italic: bool,
}

/// Neighbouring columns of one colour: behind the text, or a line under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub from: u16,
    /// Exclusive.
    pub to: u16,
    pub colour: Rgb,
}

/// One character, its combining marks included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glyph {
    /// Where it starts in the row's text.
    pub at: usize,
    pub col: u16,
    pub face: Face,
    pub colour: Rgb,
}

/// A line, corner or block that is drawn, not written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub what: char,
    pub col: u16,
    pub colour: Rgb,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub grounds: Vec<Span>,
    pub underlines: Vec<Span>,
    /// One blank for any number of them, or for what is drawn: enough that a
    /// font does not join `!=` and `=>` beyond it to one sign.
    pub text: String,
    pub glyphs: Vec<Glyph>,
    pub drawn: Vec<Drawn>,
}

impl Row {
    /// The character whose bytes `at` is among.
    pub fn glyph_at(&self, at: usize) -> Option<&Glyph> {
        let after = self.glyphs.partition_point(|glyph| glyph.at <= at);
        self.glyphs.get(after.checked_sub(1)?)
    }

    /// The pieces of the text that share a face, as their lengths.
    pub fn faces(&self) -> Vec<(usize, Face)> {
        let mut faces: Vec<(usize, Face)> = Vec::new();
        for (i, glyph) in self.glyphs.iter().enumerate() {
            let end = self.glyphs.get(i + 1).map_or(self.text.len(), |g| g.at);
            let len = end - glyph.at;
            match faces.last_mut() {
                Some((sum, face)) if *face == glyph.face => *sum += len,
                _ => faces.push((len, glyph.face)),
            }
        }
        faces
    }
}

/// Row `row` of `screen`. A block cursor at column `cursor` turns the colours
/// of the character under it around.
pub fn row(screen: &Parser, row: u16, palette: &Palette, cursor: Option<u16>) -> Row {
    let (_, cols) = screen.size();
    let mut out = Row::default();
    // The right half of a wide character looks like the left one.
    let mut look = (palette.0.foreground, None, false);
    // The column behind the last character of the text.
    let mut end = 0;
    for col in 0..cols {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        let right_half = cell.is_wide_continuation();
        if !right_half {
            look = colours(&cell, palette, cursor == Some(col));
        }
        let (colour, ground, underlined) = look;
        if let Some(ground) = ground {
            extend(&mut out.grounds, col, ground);
        }
        if underlined {
            extend(&mut out.underlines, col, colour);
        }
        if right_half {
            end += u16::from(end == col);
            continue;
        }
        if !cell.has_contents() {
            continue;
        }
        let contents = cell.contents();
        if let Some(what) = contents.chars().next().filter(|c| boxes::drawn(*c)) {
            out.drawn.push(Drawn { what, col, colour });
            continue;
        }
        if end < col && !out.text.is_empty() {
            out.text.push(' ');
        }
        end = col + 1;
        out.glyphs.push(Glyph {
            at: out.text.len(),
            col,
            face: Face {
                bold: cell.bold(),
                italic: cell.italic(),
            },
            colour,
        });
        out.text.push_str(&contents);
    }
    out
}

/// A cell's text colour, the colour behind it where it is not the window's,
/// and whether it is underlined.
fn colours(cell: &Cell, palette: &Palette, cursor: bool) -> (Rgb, Option<Rgb>, bool) {
    let window = palette.0.background;
    let mut text = palette.text(cell.fgcolor());
    let mut ground = palette.ground(cell.bgcolor());
    if cell.inverse() {
        (text, ground) = (ground.unwrap_or(window), Some(text));
    }
    if cell.dim() {
        text = faint(text, ground.unwrap_or(window));
    }
    if cursor {
        (text, ground) = (ground.unwrap_or(window), Some(palette.0.cursor));
    }
    (text, ground, cell.underline())
}

/// Adds column `col` in `colour`, to the last span if it goes on there.
fn extend(spans: &mut Vec<Span>, col: u16, colour: Rgb) {
    match spans.last_mut() {
        Some(last) if last.to == col && last.colour == colour => last.to += 1,
        _ => spans.push(Span {
            from: col,
            to: col + 1,
            colour,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{Drawn, Face, Row, Span, row};
    use crate::palette::Palette;
    use imkr::embed::grid::{Parser, TerminalColours};

    const COLOURS: TerminalColours = TerminalColours::DARK;

    fn drawn(written: &str) -> Row {
        drawn_with(written, None)
    }

    fn drawn_with(written: &str, cursor: Option<u16>) -> Row {
        let mut screen = Parser::new(2, 20, 0);
        screen.process(written.as_bytes());
        row(&screen, 0, &Palette(COLOURS), cursor)
    }

    /// Each character with its column.
    fn places(row: &Row) -> Vec<(&str, u16)> {
        let ends = row.glyphs.iter().skip(1).map(|glyph| glyph.at);
        row.glyphs
            .iter()
            .zip(ends.chain([row.text.len()]))
            .map(|(glyph, end)| (row.text[glyph.at..end].trim_end(), glyph.col))
            .collect()
    }

    /// What follows a wide character or an emoji stays in its column, which
    /// was the fault in the first try.
    #[test]
    fn every_character_keeps_its_column() {
        let row = drawn("a漢b 🐝|e\u{301}x");
        assert_eq!(
            places(&row),
            [
                ("a", 0),
                ("漢", 1),
                ("b", 3),
                ("🐝", 5),
                ("|", 7),
                ("e\u{301}", 8),
                ("x", 9)
            ]
        );
        // Found again from any byte of it.
        let bee = row.text.find('🐝').unwrap();
        for at in bee..bee + '🐝'.len_utf8() {
            assert_eq!(row.glyph_at(at).unwrap().col, 5);
        }
        assert_eq!(
            row.glyph_at(row.text.find('\u{301}').unwrap()).unwrap().col,
            8
        );
        assert_eq!(Row::default().glyph_at(0), None);
    }

    /// Without the blank between them a font made one sign of two.
    #[test]
    fn a_blank_keeps_signs_apart() {
        assert_eq!(drawn("a != => b").text, "a != => b");
        assert_eq!(drawn("   a    b").text, "a b");
        // What a font makes one sign of stays together, wide or not.
        assert_eq!(drawn("👍🏽漢字 x").text, "👍🏽漢字 x");
    }

    #[test]
    fn lines_and_blocks_are_drawn() {
        let row = drawn("a\x1b[31m─╮\x1b[0mb");
        let red = COLOURS.sixteen[1];
        let line = |what, col| Drawn {
            what,
            col,
            colour: red,
        };
        assert_eq!(row.drawn, [line('─', 1), line('╮', 2)]);
        assert_eq!(places(&row), [("a", 0), ("b", 3)]);
    }

    #[test]
    fn bold_and_italic_pick_the_face() {
        let row = drawn("ab\x1b[1mcd\x1b[3me\x1b[0mf");
        let face = |bold, italic| Face { bold, italic };
        assert_eq!(
            row.faces(),
            [
                (2, face(false, false)),
                (2, face(true, false)),
                (1, face(true, true)),
                (1, face(false, false))
            ]
        );
    }

    #[test]
    fn colours_behind_text_join_and_blanks_keep_theirs() {
        let red = COLOURS.sixteen[1];
        let row = drawn("x\x1b[41ma \x1b[44mb\x1b[0m");
        let blue = COLOURS.sixteen[4];
        let span = |from, to, colour| Span { from, to, colour };
        assert_eq!(row.grounds, [span(1, 3, red), span(3, 4, blue)]);
        // Behind both halves of a wide character.
        assert_eq!(drawn("\x1b[41m漢\x1b[0m").grounds, [span(0, 2, red)]);
    }

    #[test]
    fn inverse_and_faint_text() {
        let row = drawn("\x1b[7ma\x1b[0m\x1b[7;31;44mb\x1b[0m\x1b[2mc");
        assert_eq!(row.glyphs[0].colour, COLOURS.background);
        assert_eq!(row.grounds[0].colour, COLOURS.foreground);
        assert_eq!(row.glyphs[1].colour, COLOURS.sixteen[4]);
        assert_eq!(row.grounds[1].colour, COLOURS.sixteen[1]);
        assert_eq!(
            row.glyphs[2].colour,
            crate::palette::faint(COLOURS.foreground, COLOURS.background)
        );
    }

    #[test]
    fn underlines_take_the_texts_colour() {
        let row = drawn("a\x1b[4;31mb c\x1b[0md");
        assert_eq!(
            row.underlines,
            [Span {
                from: 1,
                to: 4,
                colour: COLOURS.sixteen[1]
            }]
        );
    }

    #[test]
    fn the_cursor_turns_the_colours_around() {
        let row = drawn_with("ab漢", Some(1));
        assert_eq!(row.glyphs[1].colour, COLOURS.background);
        let span = |from, to| Span {
            from,
            to,
            colour: COLOURS.cursor,
        };
        assert_eq!(row.grounds, [span(1, 2)]);
        // On a wide character it is as wide, on a blank it is there too.
        assert_eq!(drawn_with("ab漢", Some(2)).grounds, [span(2, 4)]);
        assert_eq!(drawn_with("ab", Some(7)).grounds, [span(7, 8)]);
    }
}
