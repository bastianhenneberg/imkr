//! Which colour a cell really has: programs name colours by number or not
//! at all, a window needs red, green and blue.

use imkr::embed::grid::{Color, Rgb, TerminalColours};

/// How much of the text's colour is left in faint text, the rest is the
/// colour behind it.
const FAINT: f32 = 0.5;

/// What programs mean by a colour in text and behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette(pub TerminalColours);

impl Palette {
    pub fn text(&self, color: Color) -> Rgb {
        self.of(color).unwrap_or(self.0.foreground)
    }

    /// `None` where the window's own background shows.
    pub fn ground(&self, color: Color) -> Option<Rgb> {
        self.of(color)
    }

    fn of(&self, color: Color) -> Option<Rgb> {
        match color {
            Color::Default => None,
            Color::Rgb(red, green, blue) => Some([red, green, blue]),
            Color::Idx(n) => Some(match n {
                0..16 => self.0.sixteen[usize::from(n)],
                // The colour cube, then the greys, as xterm has them.
                16..232 => {
                    let level = |i: u8| if i == 0 { 0 } else { 55 + 40 * i };
                    let n = n - 16;
                    [level(n / 36), level(n / 6 % 6), level(n % 6)]
                }
                232.. => [8 + 10 * (n - 232); 3],
            }),
        }
    }
}

/// `text` in faint on `ground`.
pub fn faint(text: Rgb, ground: Rgb) -> Rgb {
    let mix = |i: usize| {
        let (text, ground) = (f32::from(text[i]), f32::from(ground[i]));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "between two bytes"
        )]
        let mixed = (text * FAINT + ground * (1. - FAINT)).round() as u8;
        mixed
    };
    [mix(0), mix(1), mix(2)]
}

#[cfg(test)]
mod tests {
    use super::{Palette, faint};
    use imkr::embed::grid::{Color, TerminalColours};

    #[test]
    fn colours_by_number_are_xterms_past_the_themes_sixteen() {
        let palette = Palette(TerminalColours::DARK);
        for (n, rgb) in [
            (1, TerminalColours::DARK.sixteen[1]),
            (15, TerminalColours::DARK.sixteen[15]),
            (16, [0, 0, 0]),
            (94, [0x87, 0x5f, 0x00]),
            (220, [0xff, 0xd7, 0x00]),
            (231, [0xff; 3]),
            (232, [8; 3]),
            (255, [0xee; 3]),
        ] {
            assert_eq!(palette.text(Color::Idx(n)), rgb, "{n}");
        }
        assert_eq!(palette.text(Color::Rgb(1, 2, 3)), [1, 2, 3]);
        assert_eq!(
            palette.text(Color::Default),
            TerminalColours::DARK.foreground
        );
        assert_eq!(palette.ground(Color::Default), None);
    }

    #[test]
    fn faint_text_lies_between_the_text_and_what_is_behind_it() {
        assert_eq!(faint([200, 0, 100], [100, 50, 100]), [150, 25, 100]);
    }
}
