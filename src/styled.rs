//! A pane's text with its looks, for the apps (`/api/read` with
//! `styled`): the same text `Pane::read` gives, and per line the stretches
//! that do not look plain, as runs rather than per cell.

use crate::term::{Color, Parser, Style};
use serde::Serialize;

/// One stretch of a line that looks the same: chars `start..end` of the
/// line, its colours (`None` the terminal's own, see `wire_color`) and
/// `Style` attributes. On the wire an array, `[start, end, fg, bg, attrs]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Run(
    pub usize,
    pub usize,
    pub Option<u32>,
    pub Option<u32>,
    pub u8,
);

/// A pane's text, lines joined by `\n`, and for each of its lines the runs
/// that are not plain.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Styled {
    pub text: String,
    pub styles: Vec<Vec<Run>>,
}

/// A colour on the wire: 0–255 a palette index, `RGB` + `0x0100_0000` a
/// colour of its own, `None` the terminal's own colour.
pub fn wire_color(color: Color) -> Option<u32> {
    match color {
        Color::Default => None,
        Color::Idx(i) => Some(u32::from(i)),
        Color::Rgb(r, g, b) => {
            Some(TRUE_COLOR | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
        }
    }
}

/// Marks a colour of its own in `wire_color`.
const TRUE_COLOR: u32 = 0x0100_0000;

/// The lines from absolute row `first` to `last` inclusive, as
/// `Pane::text` joins them: a row that wraps goes on in the next, other
/// lines lose their trailing blanks. Rows past the end are left out.
fn lines(parser: &Parser, first: usize, last: usize) -> Vec<(String, Vec<Run>)> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut cells = Vec::new();
    for abs in first..=last {
        let Some(wrapped) = parser.abs_row_styled(abs, &mut text, &mut cells) else {
            continue;
        };
        if abs != last && wrapped {
            continue;
        }
        let kept = text.trim_end().len();
        text.truncate(kept);
        out.push((std::mem::take(&mut text), runs(&cells)));
        cells.clear();
    }
    // The cells' counts were taken before the blanks were cut: cut them too.
    out.into_iter()
        .map(|(line, runs)| {
            let chars = line.chars().count();
            let runs = runs
                .into_iter()
                .filter(|run| run.0 < chars)
                .map(|Run(start, end, fg, bg, attrs)| Run(start, end.min(chars), fg, bg, attrs))
                .collect();
            (line, runs)
        })
        .collect()
}

/// The runs of a line whose cells added `cells` (chars, style), from its
/// start: neighbours that look the same are one run, plain ones none.
fn runs(cells: &[(usize, Style)]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    let mut at = 0;
    for &(count, style) in cells {
        let end = at + count;
        if style != Style::PLAIN {
            let (fg, bg) = (wire_color(style.fg), wire_color(style.bg));
            match out.last_mut() {
                Some(last) if last.1 == at && (last.2, last.3, last.4) == (fg, bg, style.attrs) => {
                    last.1 = end;
                }
                _ => out.push(Run(at, end, fg, bg, style.attrs)),
            }
        }
        at = end;
    }
    out
}

/// What `Pane::read(lines)` gives, with its looks: the last `lines` lines
/// of history and screen with something on them, or without `lines` the
/// view.
pub fn read(parser: &Parser, lines: Option<usize>) -> Styled {
    let (rows, _) = parser.size();
    let history = parser.history_len();
    let (first, last) = if lines.is_some() {
        (0, history + usize::from(rows) - 1)
    } else {
        let top = history - parser.scrollback();
        (top, top + usize::from(rows) - 1)
    };
    let mut all = self::lines(parser, first, last);
    // The empty lines under the last one that says something do not count.
    while all.last().is_some_and(|(line, _)| line.is_empty()) {
        all.pop();
    }
    let skip = lines.map_or(0, |n| all.len().saturating_sub(n));
    let (text, styles): (Vec<String>, Vec<Vec<Run>>) = all.into_iter().skip(skip).unzip();
    Styled {
        text: text.join("\n"),
        styles,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser(bytes: &[u8]) -> Parser {
        let mut p = Parser::new(5, 20, 100);
        p.process(bytes);
        p
    }

    #[test]
    fn runs_cover_what_is_not_plain() {
        let p = parser(b"hi \x1b[1;31mred\x1b[0m \x1b[38;2;215;119;87morange\x1b[0m");
        let got = read(&p, Some(10));
        assert_eq!(got.text, "hi red orange");
        assert_eq!(
            got.styles,
            vec![vec![
                Run(3, 6, Some(1), None, Style::BOLD),
                Run(7, 13, Some(0x0100_0000 | 0xD7_7757), None, 0),
            ]]
        );
    }

    #[test]
    fn attributes_and_backgrounds() {
        let p = parser(b"\x1b[2mdim\x1b[0m\x1b[3mit\x1b[0m\x1b[4mu\x1b[0m\x1b[7mrev\x1b[0m\x1b[48;5;236mbg\x1b[0m");
        let got = read(&p, None);
        assert_eq!(got.text, "dimiturevbg");
        assert_eq!(
            got.styles[0],
            vec![
                Run(0, 3, None, None, Style::DIM),
                Run(3, 5, None, None, Style::ITALIC),
                Run(5, 6, None, None, Style::UNDERLINE),
                Run(6, 9, None, None, Style::INVERSE),
                Run(9, 11, None, Some(236), 0),
            ]
        );
    }

    /// Offsets count chars, not bytes or cells: a wide character is one
    /// char in two cells, a combining accent a char of its own.
    #[test]
    fn offsets_are_chars_of_the_line() {
        let p = parser("你\x1b[32mok\x1b[0m e\u{301}\x1b[34mx\x1b[0m".as_bytes());
        let got = read(&p, Some(10));
        assert_eq!(got.text, "你ok e\u{301}x");
        assert_eq!(
            got.styles[0],
            vec![Run(1, 3, Some(2), None, 0), Run(6, 7, Some(4), None, 0)]
        );
    }

    /// A coloured background past the text is cut with the blanks it sits on.
    #[test]
    fn trailing_blanks_go_with_their_looks() {
        let p = parser(b"ab\x1b[41m   \x1b[0m\r\nc");
        let got = read(&p, Some(10));
        assert_eq!(got.text, "ab\nc");
        assert_eq!(got.styles, vec![vec![], vec![]]);
    }

    /// The text is exactly the plain read's: wrapped rows joined, history
    /// included, empty rows at the end left out, the last lines taken.
    #[test]
    fn the_text_is_the_plain_reads() {
        let mut p = Parser::new(4, 10, 100);
        p.process(b"\x1b[31m0123456789abcdef\x1b[0m\r\n");
        for i in 0..6 {
            p.process(format!("line \x1b[1m{i}\x1b[0m  \r\n").as_bytes());
        }
        p.process(b"\r\n\r\n");
        let rows = usize::from(p.size().0);
        let plain = |lines: usize| {
            let total = p.history_len() + rows;
            let mut all = String::new();
            for abs in 0..total {
                let (line, wrapped) = p.abs_row(abs, 0, 10).unwrap();
                if abs + 1 != total && wrapped {
                    all.push_str(&line);
                } else {
                    all.push_str(line.trim_end());
                    all.push('\n');
                }
            }
            let all: Vec<&str> = all.trim_end().lines().collect();
            all[all.len().saturating_sub(lines)..].join("\n")
        };
        for lines in [1, 3, 7, 100] {
            let got = read(&p, Some(lines));
            assert_eq!(got.text, plain(lines), "{lines}");
            assert_eq!(got.styles.len(), got.text.lines().count(), "{lines}");
        }
        let all = read(&p, Some(100));
        assert_eq!(all.styles[0], vec![Run(0, 16, Some(1), None, 0)]);
        assert_eq!(all.styles[1], vec![Run(5, 6, None, None, Style::BOLD)]);
        assert_eq!(read(&p, None).text, p.contents());
    }
}
