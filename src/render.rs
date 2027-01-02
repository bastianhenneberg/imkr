//! Draws a pane's terminal (`term::Parser`) into a ratatui buffer.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::Widget;

pub struct ScreenView<'a> {
    screen: &'a crate::term::Parser,
    /// Highlighted cells from start to end inclusive, as (row, column) in
    /// view coordinates. Rows may lie outside the view.
    selection: Option<((i64, u16), (i64, u16))>,
}

/// A program's cursor, in the client's terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub at: Position,
    /// The program does not want it seen.
    pub hidden: bool,
}

impl<'a> ScreenView<'a> {
    pub fn new(screen: &'a crate::term::Parser) -> Self {
        Self {
            screen,
            selection: None,
        }
    }

    pub fn selection(mut self, selection: Option<((i64, u16), (i64, u16))>) -> Self {
        self.selection = selection.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
        self
    }

    fn selected(&self, row: u16, col: u16) -> bool {
        let Some((start, end)) = self.selection else {
            return false;
        };
        let pos = (i64::from(row), col);
        start <= pos && pos <= end
    }

    /// The program's cursor for a view drawn at `area`, unless it is outside.
    pub fn cursor(&self, area: Rect) -> Option<Cursor> {
        let (row, col) = self.screen.cursor_position();
        (row < area.height && col < area.width).then(|| Cursor {
            at: Position::new(area.x + col, area.y + row),
            hidden: self.screen.hide_cursor(),
        })
    }
}

impl Widget for ScreenView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let (rows, cols) = self.screen.size();
        for row in 0..rows.min(area.height) {
            for col in 0..cols.min(area.width) {
                let Some(cell) = self.screen.cell(row, col) else {
                    continue;
                };
                // The right half of a wide character is covered by the left
                // half, ratatui skips it on its own.
                if cell.is_wide_continuation() {
                    continue;
                }
                let target = &mut buf[(area.x + col, area.y + row)];
                // Of a wide character only its left half is in `area`, which
                // may be narrower than the terminal.
                let cut = col + 1 == area.width
                    && (self.screen.cell(row, col + 1))
                        .is_some_and(|next| next.is_wide_continuation());
                if cell.has_contents() && !cut {
                    target.set_symbol(&cell.contents());
                } else {
                    target.set_symbol(" ");
                }
                let mut style = cell_style(&cell);
                if self.selected(row, col) {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                target.set_style(style);
            }
        }
    }
}

fn cell_style(cell: &crate::term::Cell<'_>) -> Style {
    let mut fg = convert_color(cell.fgcolor());
    let mut bg = convert_color(cell.bgcolor());
    if cell.inverse() {
        // Inverting the default colors has to be done by the host terminal,
        // it is the only one that knows what they are.
        if fg == Color::Reset && bg == Color::Reset {
            return Style::new().add_modifier(Modifier::REVERSED | attrs(cell));
        }
        std::mem::swap(&mut fg, &mut bg);
    }
    Style::new().fg(fg).bg(bg).add_modifier(attrs(cell))
}

fn attrs(cell: &crate::term::Cell<'_>) -> Modifier {
    let mut m = Modifier::empty();
    if cell.bold() {
        m |= Modifier::BOLD;
    }
    if cell.dim() {
        m |= Modifier::DIM;
    }
    if cell.italic() {
        m |= Modifier::ITALIC;
    }
    if cell.underline() {
        m |= Modifier::UNDERLINED;
    }
    m
}

fn convert_color(color: crate::term::Color) -> Color {
    match color {
        crate::term::Color::Default => Color::Reset,
        crate::term::Color::Idx(i) => Color::Indexed(i),
        crate::term::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal has two columns also where its pane has one (#2097).
    #[test]
    fn a_wide_character_does_not_reach_over_the_edge_of_its_pane() {
        let mut parser = crate::term::Parser::new(2, 1, 0);
        parser.process("漢x".as_bytes());
        let mut buf = Buffer::filled(Rect::new(0, 0, 2, 2), ratatui::buffer::Cell::new("|"));
        ScreenView::new(&parser).render(Rect::new(0, 0, 1, 2), &mut buf);
        let shown: Vec<_> = buf
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert_eq!(shown, [" ", "|", "x", "|"]);
    }

    #[test]
    fn renders_text_and_colors() {
        let mut parser = crate::term::Parser::new(2, 10, 0);
        parser.process(b"hi \x1b[31mred\x1b[0m");

        let area = Rect::new(0, 0, 10, 2);
        let mut buf = Buffer::empty(area);
        ScreenView::new(parser.screen()).render(area, &mut buf);

        assert_eq!(buf[(0, 0)].symbol(), "h");
        assert_eq!(buf[(3, 0)].symbol(), "r");
        assert_eq!(buf[(3, 0)].fg, Color::Indexed(1));
        assert_eq!(buf[(0, 0)].fg, Color::Reset);
    }

    /// Passed on, the terminal jumped to its own next tab stop: old text
    /// stayed in between and the rest of the row was off. A debug build of
    /// the server even ended there.
    #[test]
    fn a_tab_is_drawn_as_the_blank_it_is() {
        let mut parser = crate::term::Parser::new(1, 20, 0);
        parser.process(b"a\tb");
        let area = Rect::new(0, 0, 20, 1);
        let mut buf = Buffer::empty(area);
        buf.set_string(0, 0, "x".repeat(20), Style::new());
        ScreenView::new(parser.screen()).render(area, &mut buf);
        let row: String = (0..20).map(|col| buf[(col, 0)].symbol()).collect();
        assert_eq!(row, format!("{:<8}{:<12}", "a", "b"));
    }

    #[test]
    fn selection_is_highlighted() {
        let mut parser = crate::term::Parser::new(2, 10, 0);
        parser.process(b"abcdef\r\nghijkl");
        let area = Rect::new(0, 0, 10, 2);
        let mut buf = Buffer::empty(area);
        ScreenView::new(parser.screen())
            .selection(Some(((1, 1), (0, 4))))
            .render(area, &mut buf);
        let reversed = |x, y| buf[(x, y)].modifier.contains(Modifier::REVERSED);
        assert!(!reversed(3, 0));
        assert!(reversed(4, 0) && reversed(9, 0) && reversed(0, 1) && reversed(1, 1));
        assert!(!reversed(2, 1));
    }

    #[test]
    fn cursor_follows_the_screen() {
        let mut parser = crate::term::Parser::new(5, 10, 0);
        parser.process(b"ab\r\ncd");
        let view = ScreenView::new(parser.screen());
        let cursor = |x, y, hidden| {
            let at = Position::new(x, y);
            Some(Cursor { at, hidden })
        };
        assert_eq!(view.cursor(Rect::new(2, 3, 10, 5)), cursor(4, 4, false));
        assert_eq!(view.cursor(Rect::new(2, 3, 10, 1)), None, "outside");

        parser.process(b"\x1b[?25l");
        let view = ScreenView::new(parser.screen());
        assert_eq!(view.cursor(Rect::new(0, 0, 10, 5)), cursor(2, 1, true));
    }
}

/// Which ways a box-drawing character goes: up, down, left, right.
fn arms(symbol: &str) -> Option<[bool; 4]> {
    Some(match symbol {
        "─" => [false, false, true, true],
        "│" => [true, true, false, false],
        "╭" | "┌" => [false, true, false, true],
        "╮" | "┐" => [false, true, true, false],
        "╰" | "└" => [true, false, false, true],
        "╯" | "┘" => [true, false, true, false],
        "┬" => [false, true, true, true],
        "┴" => [true, false, true, true],
        "├" => [true, true, false, true],
        "┤" => [true, true, true, false],
        "┼" => [true, true, true, true],
        _ => return None,
    })
}

fn glyph(arms: [bool; 4]) -> &'static str {
    match arms {
        [false, false, _, _] => "─",
        [_, _, false, false] => "│",
        [false, true, false, true] => "╭",
        [false, true, true, false] => "╮",
        [true, false, false, true] => "╰",
        [true, false, true, false] => "╯",
        [false, true, true, true] => "┬",
        [true, false, true, true] => "┴",
        [true, true, false, true] => "├",
        [true, true, true, false] => "┤",
        [true, true, true, true] => "┼",
    }
}

/// Where pane borders meet in `area` (outside `skip`, the floating
/// panes), the corners that drew over each other become the junctions
/// they are: `┬ ┴ ├ ┤ ┼`.
pub fn join_borders(
    buf: &mut ratatui::buffer::Buffer,
    area: ratatui::layout::Rect,
    skip: &[ratatui::layout::Rect],
) {
    use ratatui::layout::Position;
    let at = |buf: &ratatui::buffer::Buffer, x: u16, y: u16| {
        let pos = Position::new(x, y);
        if !area.contains(pos) || skip.iter().any(|r| r.contains(pos)) {
            return None;
        }
        buf.cell(pos).and_then(|c| arms(c.symbol()))
    };
    let mut changes = Vec::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let Some(own) = at(buf, x, y) else {
                continue;
            };
            let up = own[0] || y > 0 && at(buf, x, y - 1).is_some_and(|a| a[1]);
            let down = own[1] || at(buf, x, y + 1).is_some_and(|a| a[0]);
            let left = own[2] || x > 0 && at(buf, x - 1, y).is_some_and(|a| a[3]);
            let right = own[3] || at(buf, x + 1, y).is_some_and(|a| a[2]);
            let joined = [up, down, left, right];
            if joined != own {
                changes.push((x, y, glyph(joined)));
            }
        }
    }
    for (x, y, symbol) in changes {
        if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
            cell.set_symbol(symbol);
        }
    }
}

#[cfg(test)]
mod join_tests {
    use super::*;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    #[test]
    fn corners_where_borders_meet_become_junctions() {
        // Two panes side by side sharing the middle column, the right one
        // drawn last.
        let mut buf = Buffer::with_lines(["╭──╭──╮", "│  │  │", "╰──╰──╯"]);
        join_borders(&mut buf, Rect::new(0, 0, 7, 3), &[]);
        assert_eq!(buf, Buffer::with_lines(["╭──┬──╮", "│  │  │", "╰──┴──╯"]));
    }

    #[test]
    fn boxes_inside_panes_stay_as_they_are() {
        // A program draws a line up to the left border; inside is kept out.
        let mut buf = Buffer::with_lines(["╭────╮", "│────│", "╰────╯"]);
        join_borders(&mut buf, Rect::new(0, 0, 6, 3), &[Rect::new(1, 1, 4, 1)]);
        assert_eq!(buf, Buffer::with_lines(["╭────╮", "│────│", "╰────╯"]));
    }
}
