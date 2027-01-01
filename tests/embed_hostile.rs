//! Hostile output for a program built on imkr: what `imkr::embed` offers
//! never panics, whatever it reads.

use imkr::embed::clipboard::{Osc52Scanner, copied};
use imkr::embed::grid::Parser;
use imkr::embed::{plain, valid_host_name, valid_session_name};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, end: usize) -> usize {
        usize::try_from(self.next() % end as u64).unwrap()
    }
}

const PIECES: &[&[u8]] = &[
    b"\x1b",
    b"\x1b[",
    b"\x1b]",
    b"\x1b]52;",
    b"\x1b]52;c;",
    b"c;",
    b"?",
    b";",
    b"aGk=",
    b"=",
    b"\x07",
    b"\x1b\\",
    b"\x9c",
    b"\x18",
    b"\x1b[999999999999;5H",
    b"\x1b[2147483647C",
    b"\x1b[5;3r",
    b"\x1b[65535S",
    b"\x1b[65535L",
    b"\x1b[65535@",
    b"\x1b[65535P",
    b"\x1b[?6h",
    b"\x1b[?1049h",
    b"\x1b[?1049l",
    b"\x1bc",
    b"\x1b]8;;x\x07",
    b"\x1b]0;t\x07",
    b"\x1b[38;2;300;1;1m",
    b"\x1b[38;5m",
    b"\xff",
    b"\xf0\x9f",
    b"\xe6\xbc\xa2",
    b"\xf0\x9f\x90\x9d",
    b"e\xcc\x81",
    b"\xe2\x80\x8d",
    b"\t",
    b"\r\n",
    b"\x0e",
    b"A",
    b"\x1b[65535X",
    b"\x1b[22;0t",
    b"\x1b[65535b",
    b"\x1b[3g",
    b"\x1bH",
    b"\x1b[65535I",
    b"\x1b[65535Z",
    b"\x1b[?5W",
    b"\x1b[!p",
    b"\x1bM",
    b"\x1b#8",
];

#[test]
fn nothing_written_makes_the_grid_or_the_scanner_panic() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for round in 0..100 {
        let side = |r: &mut Random| [2, 3, 4, 5, 24, 80, 300][r.below(7)];
        let (rows, cols) = (side(&mut random), side(&mut random));
        let mut grid = Parser::new(rows, cols, 0);
        let mut copies = Osc52Scanner::default();
        for _ in 0..random.below(60) {
            let mut written = Vec::new();
            for _ in 0..random.below(12) {
                written.extend_from_slice(PIECES[random.below(PIECES.len())]);
                if random.below(4) == 0 {
                    written.push(random.next().to_le_bytes()[0]);
                }
            }
            grid.process(&written);
            drop(grid.answers());
            for copy in copies.feed(&written) {
                let _ = copied(&copy);
            }
            let _ = copied(&written);
            if random.below(8) == 0 {
                grid.set_size(side(&mut random), side(&mut random));
            }
            let (rows, cols) = grid.size();
            let (row, col) = grid.cursor_position();
            assert!(
                row < rows && col < cols,
                "round {round}: {row},{col} in {rows}x{cols}"
            );
            for row in 0..=rows {
                for col in 0..=cols {
                    if let Some(cell) = grid.cell(row, col) {
                        let _ = (
                            cell.contents(),
                            cell.has_contents(),
                            cell.is_wide_continuation(),
                        );
                    }
                }
            }
            let _ = (grid.contents(), grid.title());
            assert!(grid.cell(u16::MAX, u16::MAX).is_none());
        }
    }
}

#[test]
fn text_from_elsewhere_is_one_clean_line() {
    for text in [
        "",
        "\0",
        "\u{85}a\u{2028}b",
        "\x1b[31m",
        "a\u{202e}b",
        &"é\n".repeat(100_000),
    ] {
        let line = plain::line(text);
        assert!(!line.chars().any(char::is_control), "{line:?}");
        let _ = (valid_host_name(text), valid_session_name(text));
    }
}
