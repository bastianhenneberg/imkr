//! A row of the grid as what is painted: the colours behind the text, the
//! text in one piece, and where each of its characters belongs.
//!
//! Every character keeps its own column. A font gives a wide character or an
//! emoji the width it likes, and laid out one after another everything
//! behind it on the row would be off.

use imkr::embed::grid::{Cell, Parser, Rgb};

use crate::boxes;
use crate::fonts::{OWN, Pick, Room, Written};
use crate::palette::{Palette, faint};

/// Which of a font's four faces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Face {
    pub bold: bool,
    pub italic: bool,
}

/// What a piece of the text is written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub face: Face,
    /// The number `fonts` gives it.
    pub font: usize,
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    /// Where it starts in the row's text.
    pub at: usize,
    pub col: u16,
    /// How much smaller than the text it is, to fit its cells.
    pub scale: f32,
    pub colour: Rgb,
}

/// A line, corner or block that is drawn, not written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub what: char,
    pub col: u16,
    pub colour: Rgb,
}

#[derive(Debug, Default, PartialEq)]
pub struct Row {
    pub grounds: Vec<Span>,
    pub underlines: Vec<Span>,
    /// One blank for any number of them, or for what is drawn: enough that a
    /// font does not join `!=` and `=>` beyond it to one sign.
    pub text: String,
    /// The pieces of the text that share a style, as their lengths.
    pub pieces: Vec<(usize, Style)>,
    pub glyphs: Vec<Glyph>,
    pub drawn: Vec<Drawn>,
    /// Characters no font has.
    pub missing: Vec<Span>,
}

impl Row {
    /// The character whose bytes `at` is among.
    pub fn glyph_at(&self, at: usize) -> Option<&Glyph> {
        let after = self.glyphs.partition_point(|glyph| glyph.at <= at);
        self.glyphs.get(after.checked_sub(1)?)
    }

    fn write(&mut self, text: &str, style: Style) {
        self.text.push_str(text);
        match self.pieces.last_mut() {
            Some((len, last)) if *last == style => *len += text.len(),
            _ => self.pieces.push((text.len(), style)),
        }
    }

    /// Keeps what follows apart from the text so far. In the own font: not
    /// every other one has a blank.
    fn blank(&mut self) {
        let face = self.pieces.last().map(|(_, style)| style.face);
        self.write(
            " ",
            Style {
                face: face.unwrap_or_default(),
                font: OWN,
            },
        );
    }
}

/// Row `row` of `screen`. A block cursor at column `cursor` turns the colours
/// of the character under it around. `pick` says what draws a character in
/// the room it has.
pub fn row(
    screen: &Parser,
    row: u16,
    palette: &Palette,
    cursor: Option<u16>,
    mut pick: impl FnMut(&str, Room, Face) -> Pick,
) -> Row {
    let (_, cols) = screen.size();
    let mut out = Row::default();
    // The right half of a wide character looks like the left one.
    let mut look = (palette.0.foreground, None, false);
    // The column behind the last character of the text.
    let mut end = 0;
    // The column of a flag's second letter, written with the first.
    let mut flag = None;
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
        if right_half || flag == Some(col) {
            end += u16::from(end == col);
            continue;
        }
        if !cell.has_contents() {
            continue;
        }
        let mut contents = cell.contents();
        if let Some(what) = contents.chars().next().filter(|c| boxes::drawn(*c)) {
            out.drawn.push(Drawn { what, col, colour });
            continue;
        }
        let face = Face {
            bold: cell.bold(),
            italic: cell.italic(),
        };
        let next = screen.cell(row, col + 1);
        let second = next.as_ref().filter(|_| is_letter_of_a_flag(&contents));
        let second = second.map(Cell::contents);
        let second = second.filter(|second| is_letter_of_a_flag(second));
        let room = match next {
            _ if second.is_some() => Room::Wide,
            Some(next) if next.is_wide_continuation() => Room::Wide,
            Some(next) if next.has_contents() && next.contents() != " " => Room::Cell,
            Some(_) => Room::CellAndBlank,
            None => Room::Cell,
        };
        if let Some(second) = second {
            contents.push_str(&second);
            flag = Some(col + 1);
        }
        let Written { font, scale, text } = match pick(&contents, room, face) {
            Pick::Written(written) => written,
            Pick::Missing => {
                out.missing.push(Span {
                    from: col,
                    to: col + 1 + u16::from(room == Room::Wide),
                    colour,
                });
                continue;
            }
            Pick::Later => continue,
        };
        if end < col && !out.text.is_empty() {
            out.blank();
        }
        end = col + 1;
        out.glyphs.push(Glyph {
            at: out.text.len(),
            col,
            scale,
            colour,
        });
        out.write(text.as_deref().unwrap_or(&contents), Style { face, font });
    }
    out
}

/// Two of these side by side are a flag. Each has a cell of its own, and a
/// font draws one picture for both.
fn is_letter_of_a_flag(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(chars.next(), Some('\u{1f1e6}'..='\u{1f1ff}')) && chars.next().is_none()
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
    use super::{Drawn, Face, Row, Span, Style, row};
    use crate::fonts::{OWN, Pick, Room, Written};
    use crate::palette::Palette;
    use imkr::embed::grid::{Parser, TerminalColours};

    const COLOURS: TerminalColours = TerminalColours::DARK;

    fn drawn(written: &str) -> Row {
        drawn_with(written, None)
    }

    fn drawn_with(written: &str, cursor: Option<u16>) -> Row {
        let mut screen = Parser::new(2, 20, 0);
        screen.process(written.as_bytes());
        row(&screen, 0, &Palette(COLOURS), cursor, |_, _, _| {
            Pick::Written(Written::PLAIN)
        })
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

    /// Each letter was made small enough for its cell, and the flag with it.
    #[test]
    fn a_flag_has_the_cells_of_both_its_letters() {
        let mut screen = Parser::new(1, 20, 0);
        screen.process("🇩🇪🇫🇷a🇩 🇪🇩\u{301}".as_bytes());
        let mut asked = Vec::new();
        // The cursor is on the second letter.
        let row = row(&screen, 0, &Palette(COLOURS), Some(1), |text, room, _| {
            asked.push((text.to_owned(), room));
            Pick::Written(Written::PLAIN)
        });
        assert_eq!(
            places(&row),
            [
                ("🇩🇪", 0),
                ("🇫🇷", 2),
                ("a", 4),
                ("🇩", 5),
                ("🇪", 7),
                ("🇩\u{301}", 8)
            ]
        );
        let wide = asked.iter().map(|(_, room)| *room == Room::Wide);
        let wide: Vec<_> = wide.collect();
        assert_eq!(wide, [true, true, false, false, false, false]);
        assert_eq!((row.grounds[0].from, row.grounds[0].to), (1, 2));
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
        let face = |bold, italic| Style {
            face: Face { bold, italic },
            font: OWN,
        };
        assert_eq!(
            row.pieces,
            [
                (2, face(false, false)),
                (2, face(true, false)),
                (1, face(true, true)),
                (1, face(false, false))
            ]
        );
    }

    /// Each character is in the font picked for it, and those with none are
    /// not in the text at all.
    #[test]
    fn every_character_is_in_its_font() {
        let mut screen = Parser::new(2, 20, 0);
        screen.process("a漢\u{301}b?~ 🐝✳ ✳".as_bytes());
        let mut asked = Vec::new();
        let row = row(&screen, 0, &Palette(COLOURS), None, |text, room, _| {
            asked.push((text.to_owned(), room));
            let other = |font, text: Option<&str>| {
                Pick::Written(Written {
                    font,
                    scale: 0.5,
                    text: text.map(|text| text.to_owned().into()),
                })
            };
            match text {
                "漢\u{301}" => other(1, Some("漢")),
                "🐝" => other(2, None),
                "?" => Pick::Missing,
                "~" => Pick::Later,
                _ => Pick::Written(Written::PLAIN),
            }
        });
        let with = |room| -> Vec<&str> {
            let asked = asked.iter().filter(|(_, had)| *had == room);
            asked.map(|(text, _)| text.as_str()).collect()
        };
        assert_eq!(with(Room::Wide), ["漢\u{301}", "🐝"]);
        assert_eq!(with(Room::Cell), ["a", "b", "?"]);
        // Nothing is beside these: the second `✳` ends the line.
        assert_eq!(with(Room::CellAndBlank), ["~", "✳", "✳"]);
        assert_eq!(row.text, "a漢b 🐝✳ ✳");
        let pieces: Vec<_> = row.pieces.iter().map(|(len, s)| (*len, s.font)).collect();
        // The blank is not left to a font that may have none.
        assert_eq!(pieces, [(1, OWN), (3, 1), (2, OWN), (4, 2), (7, OWN)]);
        let columns: Vec<u16> = row.glyphs.iter().map(|glyph| glyph.col).collect();
        assert_eq!(columns, [0, 1, 3, 7, 9, 11]);
        let scales: Vec<f32> = row.glyphs.iter().map(|glyph| glyph.scale).collect();
        assert_eq!(scales, [1., 0.5, 1., 0.5, 1., 1.]);
        let missing: Vec<_> = row
            .missing
            .iter()
            .map(|span| (span.from, span.to))
            .collect();
        assert_eq!(missing, [(4, 5)]);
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
