//! A pane's screen as the apps draw it: its text, and the stretches that
//! look different, with colours the apps can paint directly. The machine
//! says how each line looks (`/api/read` with `styled`, src/styled.rs:
//! palette indexes, colours of their own, attributes, offsets in chars);
//! here that becomes ARGB and UTF-16 offsets into the whole text, the same
//! for Android and iPhone.

use serde::Deserialize;
use unicode_width::UnicodeWidthChar;

/// A pane's text, lines joined by `\n`, and how parts of it look.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PaneScreen {
    pub text: String,
    /// Stretches that do not look plain, in order, not overlapping. Empty
    /// when the machine's imkr is too old to say.
    pub spans: Vec<PaneSpan>,
    /// Where the program's cursor is: where typing shows. `None` while the
    /// program hides it (Claude Code draws its own), or when the machine's
    /// imkr is too old to say.
    #[uniffi(default = None)]
    pub cursor: Option<PaneCursor>,
    /// The line of `text` the pane's screen begins at, the history above
    /// it: a terminal shows that line at its top, also with nothing below
    /// the prompt (after Ctrl-L). At most the number of lines. `None` when
    /// the machine's imkr is too old to say.
    #[uniffi(default = None)]
    pub screen_top: Option<u32>,
    /// The terminal cells of `text` that are not one char one column wide,
    /// in order: a char two columns wide (emoji, CJK), or a char that others
    /// are drawn over (U+FE0F, accents, the joiner between emoji). A
    /// phone's fonts draw them at widths of their own; an app draws each
    /// into its columns, so the text after it stays in its column. Every
    /// other char of `text` is one column.
    #[uniffi(default = [])]
    pub cells: Vec<PaneCells>,
    /// The links in `text`, in order: what a program marked as a link
    /// (OSC 8), which may show other text than where it leads, and web
    /// addresses written as text. Only those an app may open: `http`,
    /// `https` and `mailto` ([`openable`]). A link that wraps onto more
    /// lines is one per line, each leading to the whole URL. Empty when
    /// the machine's imkr is too old to say.
    #[uniffi(default = [])]
    pub links: Vec<PaneLink>,
}

/// A link in [`PaneScreen::text`]: UTF-16 offsets `start` included, `end`
/// not, and the URL it leads to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PaneLink {
    pub start: u32,
    pub end: u32,
    pub url: String,
}

/// A link on a line on the wire: `[start, end, url]`, chars of the line
/// (src/styled.rs `LineLink`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Link(usize, usize, String);

/// The longest URL an app is given: a link is no place for a document.
const MAX_URL: usize = 4096;

/// Whether an app may open `url`: a web page or a mail address, nothing
/// that starts something else on the phone (`intent:`, `javascript:`,
/// `file:`, `content:` …), no blanks or control characters, at most
/// [`MAX_URL`] long.
fn openable(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    let web = matches!(scheme.as_str(), "http" | "https")
        && rest
            .strip_prefix("//")
            .and_then(|host| host.chars().next())
            .is_some_and(|c| c != '/');
    let mail = scheme == "mailto" && !rest.is_empty();
    (web || mail)
        && url.len() <= MAX_URL
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// A stretch of [`PaneScreen::text`] that is one terminal cell, `columns`
/// wide: UTF-16 offsets, `start` included, `end` not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PaneCells {
    pub start: u32,
    pub end: u32,
    pub columns: u32,
}

/// The cursor in [`PaneScreen::text`]: at UTF-16 offset `offset`, never
/// past the end of its line, and `past` columns further right, over blanks
/// the text leaves out (a shell's prompt ends in one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PaneCursor {
    pub offset: u32,
    pub past: u32,
}

/// One stretch of [`PaneScreen::text`] that looks the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PaneSpan {
    /// UTF-16 offsets into the text, as Kotlin and Swift strings count:
    /// `start` included, `end` not.
    pub start: u32,
    pub end: u32,
    /// The text's colour as ARGB, `None` the app's own text colour.
    pub color: Option<u32>,
    /// The background as ARGB, `None` the app's own background.
    pub background: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// A line's run on the wire: `[start, end, fg, bg, attrs]`, chars of the
/// line, colours as src/styled.rs `wire_color` writes them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Run(usize, usize, Option<u32>, Option<u32>, u8);

const BOLD: u8 = 1;
const DIM: u8 = 2;
const ITALIC: u8 = 4;
const UNDERLINE: u8 = 8;
const INVERSE: u8 = 16;

/// The apps' text and background colours (the app's theme, Honey on
/// One Dark): what a pane shows where the program set none.
pub const FOREGROUND: u32 = 0xFFDC_DFE4;
pub const BACKGROUND: u32 = 0xFF1E_2127;

/// The 16 colours programs pick by number, in the apps' theme: imkr's
/// sidebar colours (src/theme.rs) where it has them, One Dark's otherwise.
const ANSI: [u32; 16] = [
    0x3E_4451, 0xE0_6C75, 0x98_C379, 0xE5_C07B, 0x61_AFEF, 0xC6_78DD, 0x56_B6C2,
    0xAB_B2BF, // normal
    0x5C_6370, 0xFF_7A85, 0xB5_E890, 0xFF_D68A, 0x7C_C5FF, 0xDE_8EF5, 0x6B_D6E3,
    0xDC_DFE4, // bright
];

/// Text on the apps' background is at least this readable (WCAG contrast,
/// 3 is what large text needs): black on the dark background would vanish.
const MIN_CONTRAST: f32 = 3.0;

/// How much of the background dim text takes.
const DIM_BY: f32 = 0.4;

/// A colour on the wire as opaque ARGB.
fn argb(wire: u32) -> u32 {
    const TRUE_COLOR: u32 = 0x0100_0000;
    let rgb = if wire & TRUE_COLOR != 0 {
        wire & 0xFF_FFFF
    } else {
        palette(u8::try_from(wire).unwrap_or(0))
    };
    0xFF00_0000 | rgb
}

/// xterm's 256 colours: the 16 of the theme, a 6×6×6 cube, 24 greys.
fn palette(index: u8) -> u32 {
    const LEVELS: [u32; 6] = [0, 95, 135, 175, 215, 255];
    match index {
        0..16 => ANSI[usize::from(index)],
        16..232 => {
            let i = usize::from(index - 16);
            LEVELS[i / 36] << 16 | LEVELS[i / 6 % 6] << 8 | LEVELS[i % 6]
        }
        _ => {
            let grey = 8 + 10 * u32::from(index - 232);
            grey << 16 | grey << 8 | grey
        }
    }
}

fn channels(argb: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| f32::from(u8::try_from(argb >> shift & 0xFF).unwrap_or(0)))
}

/// `from` moved `by` (0 to 1) of the way to `to`.
fn mix(from: u32, to: u32, by: f32) -> u32 {
    let (a, b) = (channels(from), channels(to));
    let mut out = 0xFF00_0000;
    for (i, shift) in [16, 8, 0].into_iter().enumerate() {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "between two channels, 0 to 255"
        )]
        let value = (a[i] + (b[i] - a[i]) * by).round() as u32;
        out |= value << shift;
    }
    out
}

/// WCAG's relative luminance.
fn luminance(argb: u32) -> f32 {
    let [r, g, b] = channels(argb).map(|c| {
        let c = c / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color` moved towards the apps' text colour until it reads on their
/// background.
fn readable(color: u32) -> u32 {
    let mut by = 0.0;
    let mut out = color;
    while contrast(out, BACKGROUND) < MIN_CONTRAST && by < 1.0 {
        by += 0.1;
        out = mix(color, FOREGROUND, by);
    }
    out
}

/// Powerline's separators (arrows, half circles, slants, flames): shapes
/// that join the coloured bars of a prompt, drawn to fill their cell (the
/// Android app's `PaneSeparators`), not text to read.
const SEPARATORS: std::ops::RangeInclusive<char> = '\u{E0B0}'..='\u{E0D7}';

/// What a run's colours and attributes become: ARGB for the text and the
/// background, `None` where the app's own colour is right. A `shape` (a
/// [`SEPARATORS`] char) keeps its colour: an end cap in the colour of its
/// bar, as in a terminal.
fn colors(fg: Option<u32>, bg: Option<u32>, attrs: u8, shape: bool) -> (Option<u32>, Option<u32>) {
    let (mut fg, mut bg) = (fg.map(argb), bg.map(argb));
    if attrs & INVERSE != 0 {
        (fg, bg) = (
            Some(bg.unwrap_or(BACKGROUND)),
            Some(fg.unwrap_or(FOREGROUND)),
        );
    }
    // Only on the apps' background: a program that chose both chose them.
    if bg.is_none() && !shape {
        fg = fg.map(readable);
    }
    if attrs & DIM != 0 {
        fg = Some(mix(
            fg.unwrap_or(FOREGROUND),
            bg.unwrap_or(BACKGROUND),
            DIM_BY,
        ));
    }
    (fg, bg)
}

/// The screen of `text`, with `styles` one list of runs per line of it, as
/// the machine sent them, and `cursor` as its line and the chars of that
/// line before it, `top` the line its screen begins at. Runs that do not
/// fit their line are cut to it or left out, a cursor below the text too,
/// a top below it is its end: a wrong answer never ends the app.
pub(crate) fn screen(
    text: String,
    styles: &[Vec<Run>],
    cursor: Option<(usize, usize)>,
    top: Option<usize>,
) -> PaneScreen {
    let mut spans = Vec::new();
    let mut cells = Vec::new();
    let mut shown_cursor = None;
    let mut line_start = 0;
    let no_runs = Vec::new();
    let styles = styles.iter().chain(std::iter::repeat(&no_runs));
    for (index, (line, runs)) in text.split('\n').zip(styles).enumerate() {
        // Each char's UTF-16 offset in the line, and the line's length.
        let offsets: Vec<usize> = line
            .chars()
            .scan(0, |at, c| {
                let here = *at;
                *at += c.len_utf16();
                Some(here)
            })
            .chain(std::iter::once(line.encode_utf16().count()))
            .collect();
        let chars = offsets.len() - 1;
        if let Some((_, before)) = cursor.filter(|&(at, _)| at == index) {
            let offset = line_start + offsets[before.min(chars)];
            shown_cursor = Some(PaneCursor {
                offset: u32::try_from(offset).unwrap_or(u32::MAX),
                past: u32::try_from(before.saturating_sub(chars)).unwrap_or(u32::MAX),
            });
        }
        let letters: Vec<char> = line.chars().collect();
        for &Run(start, end, fg, bg, attrs) in runs {
            let end = end.min(chars);
            if start >= end {
                continue;
            }
            let looks = |shape| colors(fg, bg, attrs, shape);
            let span = |from: usize, to: usize, (color, background)| PaneSpan {
                start: u32::try_from(line_start + offsets[from]).unwrap_or(u32::MAX),
                end: u32::try_from(line_start + offsets[to]).unwrap_or(u32::MAX),
                color,
                background,
                bold: attrs & BOLD != 0,
                italic: attrs & ITALIC != 0,
                underline: attrs & UNDERLINE != 0,
            };
            if looks(true) == looks(false) {
                spans.push(span(start, end, looks(false)));
                continue;
            }
            // Separators and text in other colours: cut where one turns into the other.
            let shape = |at: usize| SEPARATORS.contains(&letters[at]);
            let mut from = start;
            while from < end {
                let to = (from..end)
                    .find(|&at| shape(at) != shape(from))
                    .unwrap_or(end);
                spans.push(span(from, to, looks(shape(from))));
                from = to;
            }
        }
        odd_cells(line, line_start, &mut cells);
        line_start += offsets[chars] + 1;
    }
    let lines = text.split('\n').count();
    PaneScreen {
        text,
        spans,
        cursor: shown_cursor,
        screen_top: top.map(|top| u32::try_from(top.min(lines)).unwrap_or(u32::MAX)),
        cells,
        links: Vec::new(),
    }
}

/// `screen` with `links`, one list per line of its text as the machine
/// sent them: those an app may open ([`openable`]), at UTF-16 offsets,
/// cut to their line; the others are left out.
pub(crate) fn with_links(mut screen: PaneScreen, links: &[Vec<Link>]) -> PaneScreen {
    let mut line_start = 0;
    for (line, on_it) in screen.text.split('\n').zip(links) {
        let offsets: Vec<usize> = line
            .chars()
            .scan(0, |at, c| {
                let here = *at;
                *at += c.len_utf16();
                Some(here)
            })
            .chain(std::iter::once(line.encode_utf16().count()))
            .collect();
        let chars = offsets.len() - 1;
        for Link(start, end, url) in on_it {
            let end = (*end).min(chars);
            if *start >= end || !openable(url) {
                continue;
            }
            let offset = |at: usize| u32::try_from(line_start + offsets[at]).unwrap_or(u32::MAX);
            screen.links.push(PaneLink {
                start: offset(*start),
                end: offset(end),
                url: url.clone(),
            });
        }
        line_start += offsets[chars] + 1;
    }
    screen
}

/// Adds the cells of `line`, which begins at UTF-16 offset `start` of the
/// text, that are not one char one column to `cells`. The machine's
/// terminal (alacritty, src/term.rs) counts as here, with the same
/// `unicode-width`: a char takes its width in columns, one of width zero
/// is drawn over the cell before it.
fn odd_cells(line: &str, start: usize, cells: &mut Vec<PaneCells>) {
    if line.is_ascii() {
        return;
    }
    let offset = |at: usize| u32::try_from(start + at).unwrap_or(u32::MAX);
    // The cell being read: where it begins, its columns, its chars.
    let mut cell: Option<(usize, usize, usize)> = None;
    let mut at = 0;
    let mut close = |cell: Option<(usize, usize, usize)>, end: usize| {
        if let Some((from, columns, chars)) = cell
            && (columns != 1 || chars != 1)
        {
            cells.push(PaneCells {
                start: offset(from),
                end: offset(end),
                columns: u32::try_from(columns).unwrap_or(u32::MAX),
            });
        }
    };
    for c in line.chars() {
        match (c.width().unwrap_or(0), cell.as_mut()) {
            (0, Some((_, _, chars))) => *chars += 1,
            (columns, _) => {
                close(cell, at);
                cell = Some((at, columns, 1));
            }
        }
        at += c.len_utf16();
    }
    close(cell, at);
}

#[cfg(test)]
mod tests {

    /// The links of each line at UTF-16 offsets of the whole text, a
    /// char past the plane (an emoji) two of them: a link the program
    /// wrapped over three lines is on each, all leading to the same URL,
    /// which is not the text shown. Only web and mail links cross;
    /// `javascript:`, `intent:`, `file:`, `content:`, a URL with a blank or
    /// longer than `MAX_URL` is no link.
    #[test]
    fn links_cross_where_an_app_may_open_them() {
        let url = "https://example.com/a?q=1&r=%20#x";
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL));
        let wire = serde_json::json!({
            "text": "😀 see the do\ncumentatio\nn pages end\nbad",
            "styles": [[], [], [], []],
            "links": [
                [[6, 12, url]],
                [[0, 10, url]],
                [[0, 7, url], [8, 11, "mailto:me@example.com"]],
                [[0, 1, "javascript:alert(1)"], [0, 1, "intent://x#Intent;end"],
                 [0, 1, "file:///etc/passwd"], [0, 1, "content://x/y"],
                 [0, 1, "https://ex ample.com"], [0, 1, "https:///x"], [0, 1, long],
                 [1, 99, "HTTPS://example.com/"]],
            ],
        });
        let got = crate::client::pane_screen(&wire.to_string()).unwrap();
        let link = |start, end, url: &str| PaneLink {
            start,
            end,
            url: url.to_owned(),
        };
        assert_eq!(
            got.links,
            [
                link(7, 13, url),
                link(14, 24, url),
                link(25, 32, url),
                link(33, 36, "mailto:me@example.com"),
                link(38, 40, "HTTPS://example.com/"),
            ]
        );
        let units: Vec<u16> = got.text.encode_utf16().collect();
        let shown = String::from_utf16(&units[7..13]).unwrap();
        assert_eq!(shown, "the do", "a link shows other text than its URL");
        let older = crate::client::pane_screen(r#"{"text":"a","styles":[[]]}"#).unwrap();
        assert_eq!(older.links, []);
    }

    use super::*;

    fn run(start: usize, end: usize, fg: Option<u32>, bg: Option<u32>, attrs: u8) -> Run {
        Run(start, end, fg, bg, attrs)
    }

    fn span(start: u32, end: u32, color: Option<u32>) -> PaneSpan {
        PaneSpan {
            start,
            end,
            color,
            background: None,
            bold: false,
            italic: false,
            underline: false,
        }
    }

    /// The machine's answer as src/styled.rs writes it: Claude Code's
    /// orange (215,119,87), bold red by number.
    #[test]
    fn runs_become_spans_of_the_whole_text() {
        let wire =
            r#"{"text":"plain red\nx orange","styles":[[[6,9,1,null,1]],[[2,8,30898007,null,0]]]}"#;
        let got = crate::client::pane_screen(wire).unwrap();
        assert_eq!(got.text, "plain red\nx orange");
        assert_eq!(
            got.spans,
            vec![
                PaneSpan {
                    bold: true,
                    ..span(6, 9, Some(0xFFE0_6C75))
                },
                span(12, 18, Some(0xFFD7_7757)),
            ]
        );
    }

    /// Kotlin and Swift count UTF-16: a char outside the BMP is two.
    #[test]
    fn offsets_count_utf16() {
        let got = screen(
            "😀 ok\n✻ go".into(),
            &[
                vec![run(2, 4, Some(2), None, 0)],
                vec![run(2, 4, Some(4), None, 0)],
            ],
            None,
            None,
        );
        assert_eq!(got.spans[0].start, 3);
        assert_eq!(got.spans[0].end, 5);
        assert_eq!((got.spans[1].start, got.spans[1].end), (8, 10));
    }

    #[test]
    fn the_256_colours_and_colours_of_their_own() {
        assert_eq!(palette(16), 0x00_0000);
        assert_eq!(palette(196), 0xFF_0000);
        assert_eq!(palette(231), 0xFF_FFFF);
        assert_eq!(palette(232), 0x08_0808);
        assert_eq!(palette(255), 0xEE_EEEE);
        assert_eq!(argb(0x0100_0000 | 0x12_3456), 0xFF12_3456);
    }

    /// Black text on the apps' dark background is lifted until it reads;
    /// on a background of the program's own it stays as chosen.
    #[test]
    fn text_on_the_apps_background_stays_readable() {
        let (fg, _) = colors(Some(0), None, 0, false);
        assert!(contrast(fg.unwrap(), BACKGROUND) >= MIN_CONTRAST, "{fg:x?}");
        let (fg, bg) = colors(Some(0), Some(15), 0, false);
        assert_eq!((fg, bg), (Some(0xFF3E_4451), Some(0xFFDC_DFE4)));
        // Readable colours are left alone.
        assert_eq!(colors(Some(2), None, 0, false).0, Some(0xFF98_C379));
    }

    /// A Powerline end cap on the apps' background keeps the colour of its
    /// bar, the text after it in the same run is lifted: a shape is not
    /// text to read.
    #[test]
    fn a_separator_keeps_the_colour_of_its_bar() {
        let bar = 0x0100_0000 | 0x3C_3836;
        let got = screen(
            "a\u{E0B4} b\u{E0B0}".into(),
            &[vec![
                run(0, 1, Some(bar), Some(1), 0),
                run(1, 5, Some(bar), None, 0),
            ]],
            None,
            None,
        );
        let lifted = readable(0xFF3C_3836);
        assert_ne!(
            lifted, 0xFF3C_3836,
            "the bar's colour is too dark to read on its own"
        );
        assert_eq!(
            got.spans
                .iter()
                .map(|s| (s.start, s.end, s.color))
                .collect::<Vec<_>>(),
            vec![
                (0, 1, Some(0xFF3C_3836)),
                (1, 2, Some(0xFF3C_3836)),
                (2, 4, Some(lifted)),
                (4, 5, Some(0xFF3C_3836)),
            ]
        );
    }

    #[test]
    fn inverse_swaps_dim_fades_towards_the_background() {
        assert_eq!(
            colors(None, None, INVERSE, false),
            (Some(BACKGROUND), Some(FOREGROUND))
        );
        let (dim, _) = colors(None, None, DIM, false);
        let dim = dim.unwrap();
        assert!(
            contrast(dim, BACKGROUND) < contrast(FOREGROUND, BACKGROUND),
            "{dim:x}"
        );
        assert!(contrast(dim, BACKGROUND) >= MIN_CONTRAST, "{dim:x}");
    }

    /// An answer that does not fit (runs past the line, more lists than
    /// lines, none at all) is cut, never a panic.
    #[test]
    fn a_wrong_answer_is_cut_to_the_text() {
        let got = screen(
            "ab".into(),
            &[
                vec![run(1, 9, Some(1), None, 0), run(5, 6, Some(1), None, 0)],
                vec![run(0, 1, Some(1), None, 0)],
            ],
            Some((3, 0)),
            None,
        );
        assert_eq!(got.spans, vec![span(1, 2, Some(0xFFE0_6C75))]);
        assert_eq!(got.cursor, None, "below the text");
        assert_eq!(screen("ab".into(), &[], None, None).spans, []);
    }

    /// The cursor's line and chars become a UTF-16 offset into the whole
    /// text, at most its line's end, and the blanks past it: a shell's
    /// prompt ends in a blank the text leaves out. Lines without runs (an
    /// answer with fewer lists) still have it.
    #[test]
    fn the_cursor_is_an_offset_into_the_text() {
        let cursor = |line, chars| screen("😀 a\n$ ".into(), &[], Some((line, chars)), None).cursor;
        assert_eq!(cursor(0, 1), Some(PaneCursor { offset: 2, past: 0 }));
        assert_eq!(cursor(1, 2), Some(PaneCursor { offset: 7, past: 0 }));
        assert_eq!(cursor(1, 5), Some(PaneCursor { offset: 7, past: 3 }));
        let wire = r#"{"text":"$ ls\n$ ","styles":[[],[]],"cursor":[1,2]}"#;
        let got = crate::client::pane_screen(wire).unwrap();
        assert_eq!(got.cursor, Some(PaneCursor { offset: 7, past: 0 }));
        // An older imkr says none.
        let old = crate::client::pane_screen(r#"{"text":"$ ","styles":[[]]}"#).unwrap();
        assert_eq!(old.cursor, None);
    }

    /// The line the screen begins at comes along as the machine says it,
    /// never past the text's end; an older imkr says none.
    #[test]
    fn the_screen_top_is_a_line_of_the_text() {
        let wire = r#"{"text":"old\nolder\n$ ","styles":[[],[],[]],"cursor":[2,2],"screen":2}"#;
        assert_eq!(
            crate::client::pane_screen(wire).unwrap().screen_top,
            Some(2)
        );
        assert_eq!(
            screen("a\nb".into(), &[], None, Some(9)).screen_top,
            Some(2)
        );
        let old = r#"{"text":"$ ","styles":[[]],"cursor":[0,2]}"#;
        assert_eq!(crate::client::pane_screen(old).unwrap().screen_top, None);
    }

    /// The cells a phone's fonts draw at widths of their own: an emoji two
    /// columns, a cloud with U+FE0F one (as the terminal counts it), each
    /// emoji of a family two with its joiner, an accent over its letter.
    /// Nerd Font icons, box rules and ASCII are one char one column.
    #[test]
    fn cells_that_are_not_one_char_one_column() {
        let cells = |text: &str| {
            screen(text.into(), &[], None, None)
                .cells
                .into_iter()
                .map(|c| (c.start, c.end, c.columns))
                .collect::<Vec<_>>()
        };
        assert_eq!(cells("$ ls\n\u{e0b6}\u{f07b7} \u{2500}\u{276f}"), vec![]);
        assert_eq!(cells("a\u{1f310}b"), vec![(1, 3, 2)]);
        assert_eq!(cells("x\n\u{2601}\u{fe0f} 中"), vec![(2, 4, 1), (5, 6, 2)]);
        assert_eq!(
            cells("\u{1f468}\u{200d}\u{1f469}"),
            vec![(0, 3, 2), (3, 5, 2)]
        );
        assert_eq!(cells("e\u{301}!"), vec![(0, 2, 1)]);
    }
}
