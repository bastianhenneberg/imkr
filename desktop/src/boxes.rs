//! Lines, corners and blocks, drawn instead of taken from the font: a font's
//! do not meet from one row to the next, and imkr's frames are made of them.
//!
//! Everything is in pixels of the screen, from the cell's upper left corner.

/// Part of a cell in the text's colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// How much of what is behind it is covered: 1 is all.
    pub cover: f32,
}

/// The side of the cell a rounded corner's ends point to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub right: bool,
    pub down: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Blocks(Vec<Block>),
    /// A line from the middle of one side round to the middle of the next.
    Corner(Turn),
}

/// The cell and the width of a thin line.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub width: f32,
    pub height: f32,
    pub line: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    None,
    Thin,
    Thick,
    Double,
}

/// Up, right, down and left of U+2500 to U+257F: 1 is thin, 2 thick, 3
/// double. 0000 is a dash, a corner or a slope, see `shape`.
const LINES: [[u8; 4]; 128] = {
    const TABLE: &[u8; 640] = b"\
0101 0202 1010 2020 0000 0000 0000 0000 \
0000 0000 0000 0000 0110 0210 0120 0220 \
0011 0012 0021 0022 1100 1200 2100 2200 \
1001 1002 2001 2002 1110 1210 2110 1120 \
2120 2210 1220 2220 1011 1012 2011 1021 \
2021 2012 1022 2022 0111 0112 0211 0212 \
0121 0122 0221 0222 1101 1102 1201 1202 \
2101 2102 2201 2202 1111 1112 1211 1212 \
2111 1121 2121 2112 2211 1122 1221 2212 \
1222 2122 2221 2222 0000 0000 0000 0000 \
0303 3030 0310 0130 0330 0013 0031 0033 \
1300 3100 3300 1003 3001 3003 1310 3130 \
3330 1013 3031 3033 0313 0131 0333 1303 \
3101 3303 1313 3131 3333 0000 0000 0000 \
0000 0000 0000 0000 0001 1000 0100 0010 \
0002 2000 0200 0020 0201 1020 0102 2010 ";
    let mut lines = [[0; 4]; 128];
    let mut at = 0;
    while at < 512 {
        lines[at / 4][at % 4] = TABLE[at / 4 * 5 + at % 4] - b'0';
        at += 1;
    }
    lines
};

/// What `c` looks like in `cell`; `None` for what the font draws.
pub fn shape(c: char, cell: Cell) -> Option<Shape> {
    let corner = |right, down| Some(Shape::Corner(Turn { right, down }));
    let dashes = |count, thick, upright| Some(Shape::Blocks(dashed(count, thick, upright, cell)));
    match c {
        '┄' | '┅' => dashes(3, c == '┅', false),
        '┆' | '┇' => dashes(3, c == '┇', true),
        '┈' | '┉' => dashes(4, c == '┉', false),
        '┊' | '┋' => dashes(4, c == '┋', true),
        '╌' | '╍' => dashes(2, c == '╍', false),
        '╎' | '╏' => dashes(2, c == '╏', true),
        '╭' => corner(true, true),
        '╮' => corner(false, true),
        '╯' => corner(false, false),
        '╰' => corner(true, false),
        '╱' | '╲' | '╳' => None,
        '\u{2500}'..='\u{257f}' => {
            let arms = LINES[(u32::from(c) - 0x2500) as usize].map(|weight| match weight {
                0 => Line::None,
                1 => Line::Thin,
                2 => Line::Thick,
                _ => Line::Double,
            });
            Some(Shape::Blocks(crossing(arms, cell)))
        }
        '\u{2580}'..='\u{259f}' => Some(Shape::Blocks(filled(c, cell))),
        _ => None,
    }
}

/// Whether `shape` draws `c`.
pub fn drawn(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}') && !matches!(c, '╱' | '╲' | '╳')
}

impl Cell {
    /// Where a thin line in the middle begins, along a side of `length`.
    pub fn middle(self, length: f32) -> f32 {
        ((length - self.line) / 2.).floor().max(0.)
    }

    /// How far a thick line is wider on either side.
    fn more(self) -> f32 {
        (self.line / 2.).ceil()
    }
}

/// Four arms from the cell's sides to where they meet.
fn crossing([up, right, down, left]: [Line; 4], cell: Cell) -> Vec<Block> {
    let Cell { width, height, .. } = cell;
    let block = |x, y, width, height| Block {
        x,
        y,
        width,
        height,
        cover: 1.,
    };
    // Where the line across begins, seen from each side.
    let (x, y) = (cell.middle(width), cell.middle(height));
    let (from_right, from_below) = (width - x - cell.line, height - y - cell.line);
    let mut out = Vec::new();
    for (at, wide, long) in arm(up, [left, right], down, y, cell) {
        out.push(block(x + at, 0., wide, long));
    }
    for (at, wide, long) in arm(down, [left, right], up, from_below, cell) {
        out.push(block(x + at, height - long, wide, long));
    }
    for (at, wide, long) in arm(left, [up, down], right, x, cell) {
        out.push(block(0., y + at, long, wide));
    }
    for (at, wide, long) in arm(right, [up, down], left, from_right, cell) {
        out.push(block(width - long, y + at, long, wide));
    }
    out
}

/// The strokes of one arm: where each lies beside a thin line, how wide it is
/// and how long. `beside` are the arms across, `opposite` the one it may go
/// on as, and `near` is the way to a thin line across.
fn arm(
    line: Line,
    beside: [Line; 2],
    opposite: Line,
    near: f32,
    cell: Cell,
) -> Vec<(f32, f32, f32)> {
    let thin = cell.line;
    let long = if beside.contains(&Line::Thick) {
        near + thin + cell.more()
    } else if beside[0] == beside[1] && beside[0] != Line::None && opposite != line {
        // It ends at a line that passes.
        near
    } else if beside.contains(&Line::Double) {
        near + thin * 2.
    } else {
        near + thin
    };
    // Beside a double line that turns off on its side, a stroke ends there.
    let turned = |side: Line| if side == Line::Double { near } else { long };
    match line {
        Line::None => Vec::new(),
        Line::Thin => vec![(0., thin, long)],
        Line::Thick => vec![(-cell.more(), thin + cell.more() * 2., long)],
        Line::Double => vec![
            (-thin, thin, turned(beside[0])),
            (thin, thin, turned(beside[1])),
        ],
    }
}

fn dashed(count: u8, thick: bool, upright: bool, cell: Cell) -> Vec<Block> {
    let (length, across) = if upright {
        (cell.height, cell.width)
    } else {
        (cell.width, cell.height)
    };
    let more = if thick { cell.more() } else { 0. };
    let at = cell.middle(across) - more;
    let wide = cell.line + more * 2.;
    let step = length / f32::from(count);
    let gap = (step / 3.).round().max(1.);
    (0..count)
        .map(|n| {
            // Half a gap at either end, so that two cells look like one.
            let from = (step * f32::from(n) + gap / 2.).round();
            let long = (step - gap).round().max(1.);
            let (x, y, width, height) = if upright {
                (at, from, wide, long)
            } else {
                (from, at, long, wide)
            };
            Block {
                x,
                y,
                width,
                height,
                cover: 1.,
            }
        })
        .collect()
}

/// U+2580 to U+259F: halves, eighths, shades and quarters.
fn filled(c: char, cell: Cell) -> Vec<Block> {
    let Cell { width, height, .. } = cell;
    let eighths = |length: f32, n: u32| {
        #[expect(clippy::cast_precision_loss, reason = "at most eight")]
        let share = n as f32 / 8.;
        (length * share).round().max(1.)
    };
    let covering = |x, y, to_x, to_y, cover| Block {
        x,
        y,
        width: to_x - x,
        height: to_y - y,
        cover,
    };
    let block = |x, y, to_x, to_y| covering(x, y, to_x, to_y, 1.);
    let (half_x, half_y) = (eighths(width, 4), eighths(height, 4));
    let code = u32::from(c);
    let quarters = |upper_left: bool, upper_right, lower_left, lower_right| {
        [
            (upper_left, block(0., 0., half_x, half_y)),
            (upper_right, block(half_x, 0., width, half_y)),
            (lower_left, block(0., half_y, half_x, height)),
            (lower_right, block(half_x, half_y, width, height)),
        ]
        .into_iter()
        .filter_map(|(there, quarter)| there.then_some(quarter))
        .collect()
    };
    match c {
        '▀' => vec![block(0., 0., width, half_y)],
        // From where the part above ends, or the two would overlap.
        '▁'..='▇' => vec![block(0., eighths(height, 0x2588 - code), width, height)],
        '█' => vec![block(0., 0., width, height)],
        '▉'..='▏' => vec![block(0., 0., eighths(width, 0x2590 - code), height)],
        '▐' => vec![block(half_x, 0., width, height)],
        '░' => vec![covering(0., 0., width, height, 0.25)],
        '▒' => vec![covering(0., 0., width, height, 0.5)],
        '▓' => vec![covering(0., 0., width, height, 0.75)],
        '▔' => vec![block(0., 0., width, eighths(height, 1))],
        '▕' => vec![block(width - eighths(width, 1), 0., width, height)],
        '▖' => quarters(false, false, true, false),
        '▗' => quarters(false, false, false, true),
        '▘' => quarters(true, false, false, false),
        '▙' => quarters(true, false, true, true),
        '▚' => quarters(true, false, false, true),
        '▛' => quarters(true, true, true, false),
        '▜' => quarters(true, true, false, true),
        '▝' => quarters(false, true, false, false),
        '▞' => quarters(false, true, true, false),
        '▟' => quarters(false, true, true, true),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Cell, Shape, Turn, drawn, shape};

    const CELL: Cell = Cell {
        width: 9.,
        height: 11.,
        line: 1.,
    };

    /// The cell as it looks: `#` where it is covered.
    fn picture(c: char, cell: Cell) -> Vec<String> {
        let Some(Shape::Blocks(blocks)) = shape(c, cell) else {
            panic!("{c} is not made of blocks");
        };
        let within = |at: u16, from: f32, long: f32| {
            let at = f32::from(at) + 0.5;
            at > from && at < from + long
        };
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (cols, rows) = (cell.width as u16, cell.height as u16);
        (0..rows)
            .map(|row| {
                (0..cols)
                    .map(|col| {
                        let covered = blocks.iter().any(|block| {
                            within(col, block.x, block.width) && within(row, block.y, block.height)
                        });
                        if covered { '#' } else { '.' }
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn lines_meet_where_they_should() {
        assert_eq!(
            picture('┌', CELL)[4..7],
            [".........", "....#####", "....#...."]
        );
        assert_eq!(
            picture('╔', CELL)[3..8],
            [
                ".........",
                "...######",
                "...#.....",
                "...#.####",
                "...#.#..."
            ]
        );
        assert_eq!(
            picture('╬', CELL)[3..8],
            [
                "...#.#...",
                "####.####",
                ".........",
                "####.####",
                "...#.#..."
            ]
        );
        // A thin line passes a double one, or ends at it.
        assert_eq!(
            picture('╪', CELL)[4..7],
            ["#########", "....#....", "#########"]
        );
        assert_eq!(
            picture('╤', CELL)[4..8],
            ["#########", ".........", "#########", "....#...."]
        );
        assert_eq!(
            picture('┳', CELL)[3..8],
            [
                ".........",
                "#########",
                "#########",
                "#########",
                "...###..."
            ]
        );
    }

    /// What the font's do not: every line reaches the sides it points to, in
    /// the same place on both sides of a border between cells.
    #[test]
    fn lines_go_on_in_the_next_cell() {
        for line in [1., 2., 3.] {
            for (width, height) in [(9., 20.), (10., 21.), (18., 41.)] {
                let cell = Cell {
                    width,
                    height,
                    line,
                };
                let down = picture('│', cell);
                let across = picture('─', cell);
                let column = |rows: &[String], col: usize| -> String {
                    rows.iter().map(|row| row.as_bytes()[col] as char).collect()
                };
                for c in "┌┬┐├┼┤".chars() {
                    assert_eq!(picture(c, cell).last(), down.last(), "{c} {cell:?}");
                }
                for c in "└┴┘├┼┤".chars() {
                    assert_eq!(picture(c, cell)[0], down[0], "{c} {cell:?}");
                }
                for c in "┌└├┬┴┼".chars() {
                    let right = across[0].len() - 1;
                    let rows = picture(c, cell);
                    assert_eq!(column(&rows, right), column(&across, 0), "{c} {cell:?}");
                }
            }
        }
    }

    #[test]
    fn blocks_cover_their_share() {
        let covered = |c| -> usize {
            let rows = picture(c, CELL);
            rows.iter().map(|row| row.matches('#').count()).sum()
        };
        assert_eq!(covered('█'), 99);
        // The two halves are the whole, without a seam or an overlap.
        for (one, other) in [('▀', '▄'), ('▌', '▐'), ('▚', '▞'), ('▘', '▟')] {
            assert_eq!(covered(one) + covered(other), 99, "{one}{other}");
        }
        assert!(covered('▁') < covered('▂') && covered('▇') < covered('█'));
        assert!(covered('▏') < covered('▎') && covered('▉') < covered('█'));
        let Some(Shape::Blocks(shade)) = shape('▒', CELL) else {
            panic!("a shade is a block");
        };
        assert!((shade[0].cover - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn rounded_corners_dashes_and_the_fonts_own() {
        let turn = |right, down| Some(Shape::Corner(Turn { right, down }));
        assert_eq!(shape('╭', CELL), turn(true, true));
        assert_eq!(shape('╯', CELL), turn(false, false));
        assert_eq!(
            picture(
                '╎',
                Cell {
                    width: 3.,
                    height: 12.,
                    line: 1.
                }
            ),
            [
                "...", ".#.", ".#.", ".#.", ".#.", "...", "...", ".#.", ".#.", ".#.", ".#.", "..."
            ]
        );
        for c in '\u{2400}'..'\u{2600}' {
            assert_eq!(shape(c, CELL).is_some(), drawn(c), "{c}");
            // Nothing is taken from the font and then left out.
            if let Some(Shape::Blocks(blocks)) = shape(c, CELL) {
                assert!(!blocks.is_empty(), "{c}");
            }
        }
    }
}
