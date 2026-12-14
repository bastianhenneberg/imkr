//! Colours. The built-in `imkr` theme is honey on the terminal's own
//! colours. `omarchy` follows the desktop's current Omarchy theme, and every
//! Omarchy theme can be picked by name, read from its `colors.toml`.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use ratatui::style::Color;

pub const BUILTIN: &str = "imkr";
/// Follows whatever theme Omarchy currently uses.
pub const FOLLOW: &str = "omarchy";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Focused borders, badges, keys in menus.
    pub accent: Color,
    /// Text on an accent background.
    pub on_accent: Color,
    /// Unfocused borders, the selected row in menus.
    pub subtle: Color,
    /// Blocked agents, warnings, destructive actions.
    pub danger: Color,
    /// Idle agents.
    pub success: Color,
    /// Working agents.
    pub warning: Color,
    /// More hues, to tell workspaces, modes and menu groups apart.
    pub blue: Color,
    pub cyan: Color,
    pub magenta: Color,
    pub orange: Color,
    /// Quieter text: hints, directories, times.
    pub muted: Color,
    /// The background of the bars, a shade off the terminal's.
    pub surface: Color,
    /// A keeper's hive and name, and the bee before a bee's name: the
    /// theme's yellow, as the app's keeper is honey; never the text's
    /// colour nor a window's.
    pub keeper: Color,
}

pub const HONEY: Theme = Theme {
    accent: HONEY_RGB,
    on_accent: Color::Black,
    subtle: Color::DarkGray,
    danger: Color::LightRed,
    success: Color::LightGreen,
    warning: HONEY_RGB,
    blue: Color::Rgb(97, 175, 239),
    cyan: Color::Rgb(86, 182, 194),
    magenta: Color::Rgb(198, 120, 221),
    orange: Color::Rgb(232, 145, 74),
    muted: Color::Gray,
    // The terminal's own background: honey keeps its look.
    surface: Color::Reset,
    keeper: HONEY_RGB,
};

/// imkr's honey, the app's accent.
const HONEY_RGB: Color = Color::Rgb(250, 190, 0);

impl Theme {
    /// The hues windows take, the keeper's left out: a window never looks
    /// like a keeper (a theme's yellow is its keeper's).
    pub fn palette(&self) -> Vec<Color> {
        let hues = self.hues();
        let kept: Vec<Color> = hues
            .iter()
            .copied()
            .filter(|&c| c != self.keeper && distance(c, self.keeper).is_none_or(|d| d >= SAME))
            .collect();
        if kept.is_empty() { hues.to_vec() } else { kept }
    }

    /// Colours for things that should look different from each other, like
    /// workspaces.
    fn hues(&self) -> [Color; 6] {
        [
            self.blue,
            self.magenta,
            self.cyan,
            self.success,
            self.orange,
            self.warning,
        ]
    }

    /// The colour of workspace `n`, the same wherever it shows.
    pub fn workspace(&self, n: u8) -> Color {
        let palette = self.palette();
        palette[usize::from(n.saturating_sub(1)) % palette.len()]
    }
}

thread_local! {
    static CURRENT: Cell<Theme> = const { Cell::new(HONEY) };
}

/// The theme everything is drawn with. Drawing happens on the server's main
/// thread, which sets it with `set` whenever the choice changes.
pub fn current() -> Theme {
    CURRENT.with(Cell::get)
}

pub fn set(theme: Theme) {
    CURRENT.with(|c| c.set(theme));
}

/// The theme called `name`, falling back to the built-in one when it cannot
/// be found or read.
pub fn load(name: &str) -> Theme {
    let path = match name {
        BUILTIN => return HONEY,
        FOLLOW => omarchy_state().join("theme/colors.toml"),
        name => match theme_dir(name) {
            Some(dir) => dir.join("colors.toml"),
            None => return HONEY,
        },
    };
    fs::read_to_string(path)
        .ok()
        .and_then(|text| parse(&text))
        .unwrap_or(HONEY)
}

/// The name of Omarchy's current theme, e.g. `catppuccin`.
pub fn omarchy_current() -> Option<String> {
    let name = fs::read_to_string(omarchy_state().join("theme.name")).ok()?;
    Some(name.trim().to_owned()).filter(|n| !n.is_empty())
}

/// What changes when Omarchy switches themes: the name and when its
/// colours were written. The colours can land after the name, so both count.
pub type Stamp = (Option<String>, Option<std::time::SystemTime>);

/// Omarchy's current theme as a [`Stamp`], `None` without Omarchy.
pub fn omarchy_stamp() -> Option<Stamp> {
    let state = omarchy_state();
    if !state.is_dir() {
        return None;
    }
    let written = fs::metadata(state.join("theme/colors.toml"))
        .and_then(|m| m.modified())
        .ok();
    Some((omarchy_current(), written))
}

/// The theme to start with: following Omarchy where it is installed, the
/// built-in one elsewhere.
pub fn default_name() -> String {
    if omarchy_state().is_dir() {
        FOLLOW
    } else {
        BUILTIN
    }
    .to_owned()
}

/// Every theme to choose from: the built-in one, following Omarchy, then
/// the installed Omarchy themes by name.
pub fn available() -> Vec<String> {
    let mut names = vec![BUILTIN.to_owned(), FOLLOW.to_owned()];
    let mut found = BTreeSet::new();
    for dir in theme_dirs() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.path().join("colors.toml").is_file() {
                found.insert(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    names.extend(found);
    names
}

/// Reads an Omarchy `colors.toml`. Missing colours keep the built-in ones.
pub fn parse(text: &str) -> Option<Theme> {
    let table: toml::Table = toml::from_str(text).ok()?;
    let color = |key: &str| table.get(key)?.as_str().and_then(hex);
    let accent = color("accent")?;
    let mut theme = Theme {
        accent,
        on_accent: color("background").unwrap_or(HONEY.on_accent),
        subtle: color("selection")
            .or_else(|| color("lighter_background"))
            .unwrap_or(HONEY.subtle),
        danger: color("red").unwrap_or(HONEY.danger),
        success: color("green").unwrap_or(HONEY.success),
        warning: color("yellow").unwrap_or(accent),
        blue: color("blue")
            .or_else(|| color("bright_blue"))
            .unwrap_or(HONEY.blue),
        cyan: color("cyan")
            .or_else(|| color("bright_cyan"))
            .unwrap_or(HONEY.cyan),
        magenta: color("magenta")
            .or_else(|| color("bright_magenta"))
            .unwrap_or(HONEY.magenta),
        orange: color("orange").unwrap_or(HONEY.orange),
        muted: color("dark_foreground")
            .or_else(|| color("muted"))
            .unwrap_or(HONEY.muted),
        surface: color("lighter_background")
            .or_else(|| color("dark_background"))
            .unwrap_or(HONEY.surface),
        keeper: accent,
    };
    theme.keeper = color("keeper").unwrap_or_else(|| {
        let yellows: Vec<Color> = YELLOWS.iter().filter_map(|k| color(k)).collect();
        let others: Vec<Color> = OTHER_COLOURS.iter().filter_map(|k| color(k)).collect();
        keeper_for(
            &theme,
            color("foreground"),
            color("background"),
            &yellows,
            &others,
        )
    });
    Some(theme)
}

/// The keeper's colours in a theme's `colors.toml`, the first there and apart
/// from the text taken: its yellow, as the app's keeper is honey (Bastian,
/// 14.12.2026), then its other yellow, then its orange.
const YELLOWS: [&str; 3] = ["yellow", "bright_yellow", "orange"];

/// The colours of a theme besides its yellows and accent a keeper may take
/// when none of those stands out, in its `colors.toml`.
const OTHER_COLOURS: [&str; 7] = [
    "brown",
    "bright_yellow",
    "bright_magenta",
    "bright_red",
    "bright_blue",
    "bright_cyan",
    "bright_green",
];

/// How far apart (CIE76 ΔE) an accent is from the text to tell apart at a
/// glance: Lumon's blue (22 from its text) is, Kanagawa's (its text's own
/// colour) is not.
const APART: f64 = 20.0;

/// Below this (CIE76 ΔE) two colours look the same: a window hue this close
/// to the keeper's gives way, as one equal to it does. Further apart they
/// stay, or a grey theme would keep two window colours.
const SAME: f64 = 10.0;

/// The hues (degrees) of yellow and orange: a theme's `yellow` outside them
/// (Matte Black's is red, Lumon's blue) is not taken for one.
const YELLOW_HUES: std::ops::RangeInclusive<f64> = 25.0..=70.0;

/// A colour's hue in degrees, `None` for a grey or a terminal's own colour.
fn hue(colour: Color) -> Option<f64> {
    let Color::Rgb(red, green, blue) = colour else {
        return None;
    };
    let [red, green, blue] = [red, green, blue].map(f64::from);
    let max = red.max(green).max(blue);
    let chroma = max - red.min(green).min(blue);
    if chroma < 1.0 {
        return None;
    }
    let sector = if (max - red).abs() < f64::EPSILON {
        ((green - blue) / chroma).rem_euclid(6.0)
    } else if (max - green).abs() < f64::EPSILON {
        (blue - red) / chroma + 2.0
    } else {
        (red - green) / chroma + 4.0
    };
    Some(sector * 60.0)
}

/// The keeper's colour for a theme without a `keeper` of its own: the first
/// of its `yellows` that is yellow or orange and apart from the text, even where it is the working
/// state's colour, as honey is in the app. Without one, the theme's accent
/// when it stands apart from the text and reads on the background.
/// Otherwise, as in grey themes, the one of the theme's `others` furthest
/// from the text, red and every window hue, readable ones first. Never a
/// colour from outside the theme.
fn keeper_for(
    theme: &Theme,
    text: Option<Color>,
    background: Option<Color>,
    yellows: &[Color],
    others: &[Color],
) -> Color {
    let readable = |c: Color| background.is_none_or(|bg| contrast(c, bg).is_some_and(|r| r >= 3.0));
    let from_text = |c: Color| text.and_then(|t| distance(c, t)).unwrap_or(f64::MAX);
    let yellow_ish = |c: Color| hue(c).is_some_and(|h| YELLOW_HUES.contains(&h));
    if let Some(&yellow) = yellows
        .iter()
        .find(|&&c| yellow_ish(c) && from_text(c) >= APART)
    {
        return yellow;
    }
    if from_text(theme.accent) >= APART && readable(theme.accent) {
        return theme.accent;
    }
    let mut avoid: Vec<Color> = theme.hues().to_vec();
    avoid.push(theme.danger);
    avoid.extend(text);
    let apart = |c: Color| {
        avoid
            .iter()
            .map(|&a| distance(c, a).unwrap_or(f64::MAX))
            .fold(f64::MAX, f64::min)
    };
    others
        .iter()
        .map(|&c| (readable(c), apart(c), c))
        .max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
        .map_or(theme.accent, |(_, _, c)| c)
}

/// A colour's linear sRGB channels; `None` for a terminal's own colours,
/// which have no known value.
fn linear(colour: Color) -> Option<[f64; 3]> {
    let Color::Rgb(red, green, blue) = colour else {
        return None;
    };
    Some([red, green, blue].map(|channel| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }))
}

/// Black or white, whichever reads better on `background`. The terminal's
/// named colours have no known value: the light ones (`LightRed`, `Gray`, …)
/// take black, the others white.
pub fn readable_on(background: Color) -> Color {
    let light = match background {
        Color::Rgb(..) => luminance(background).is_some_and(|l| l > 0.18),
        Color::Black | Color::Red | Color::Blue | Color::Magenta | Color::DarkGray => false,
        _ => true,
    };
    if light { Color::Black } else { Color::White }
}

/// A colour's relative luminance (WCAG).
fn luminance(colour: Color) -> Option<f64> {
    let [red, green, blue] = linear(colour)?;
    Some(0.2126 * red + 0.7152 * green + 0.0722 * blue)
}

/// The contrast ratio of two colours (WCAG), 1 to 21.
fn contrast(a: Color, b: Color) -> Option<f64> {
    let (a, b) = (luminance(a)?, luminance(b)?);
    Some((a.max(b) + 0.05) / (a.min(b) + 0.05))
}

/// A colour in CIE L*a*b* (D65).
fn lab(colour: Color) -> Option<[f64; 3]> {
    let [red, green, blue] = linear(colour)?;
    let f = |t: f64| {
        if t > 0.008_856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    };
    let fx = f((0.4124 * red + 0.3576 * green + 0.1805 * blue) / 0.950_47);
    let fy = f(0.2126 * red + 0.7152 * green + 0.0722 * blue);
    let fz = f((0.0193 * red + 0.1192 * green + 0.9505 * blue) / 1.088_83);
    Some([116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)])
}

/// How different two colours look, CIE76 ΔE.
fn distance(a: Color, b: Color) -> Option<f64> {
    let (a, b) = (lab(a)?, lab(b)?);
    Some(((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt())
}

fn hex(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
    Some(Color::Rgb(byte(0)?, byte(2)?, byte(4)?))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_default(PathBuf::from)
}

fn omarchy_state() -> PathBuf {
    home().join(".local/state/omarchy/current")
}

/// User themes first, so they win over shipped ones with the same name.
fn theme_dirs() -> Vec<PathBuf> {
    vec![
        home().join(".config/omarchy/themes"),
        home().join(".local/share/omarchy/themes"),
    ]
}

fn theme_dir(name: &str) -> Option<PathBuf> {
    // Names come from the config file, never let them leave the theme dirs.
    if name.contains('/') || name.starts_with('.') {
        return None;
    }
    theme_dirs()
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|dir| Path::new(dir).join("colors.toml").is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATPPUCCIN: &str = r##"
mode = "dark"
accent = "#89b4fa"
selection = "#45475a"
background = "#1e1e2e"
red = "#f38ba8"
yellow = "#f9e2af"
green = "#a6e3a1"
"##;

    #[test]
    fn reads_omarchy_colors() {
        let theme = parse(CATPPUCCIN).unwrap();
        assert_eq!(theme.accent, Color::Rgb(0x89, 0xb4, 0xfa));
        assert_eq!(theme.on_accent, Color::Rgb(0x1e, 0x1e, 0x2e));
        assert_eq!(theme.subtle, Color::Rgb(0x45, 0x47, 0x5a));
        assert_eq!(theme.danger, Color::Rgb(0xf3, 0x8b, 0xa8));
        assert_eq!(theme.warning, Color::Rgb(0xf9, 0xe2, 0xaf));
    }

    #[test]
    fn reads_the_extra_hues_and_gives_workspaces_colors() {
        let theme = parse("accent = \"#00ff00\"\nblue = \"#0000ff\"\nmagenta = \"#ff00ff\"\nlighter_background = \"#222222\"").unwrap();
        assert_eq!(theme.blue, Color::Rgb(0, 0, 255));
        assert_eq!(theme.surface, Color::Rgb(0x22, 0x22, 0x22));
        assert_eq!(theme.workspace(1), theme.blue);
        assert_eq!(theme.workspace(2), theme.magenta);
        // No yellow: the keeper is the accent, also the warning's: five hues.
        assert_eq!(theme.workspace(6), theme.blue);
        assert_eq!(theme.cyan, HONEY.cyan);
    }

    #[test]
    fn missing_colors_fall_back_and_no_accent_means_no_theme() {
        let theme = parse("accent = \"#112233\"").unwrap();
        assert_eq!(theme.danger, HONEY.danger);
        assert_eq!(theme.warning, Color::Rgb(0x11, 0x22, 0x33));
        assert_eq!(parse("red = \"#ff0000\""), None);
        assert_eq!(parse("not toml ["), None);
    }

    fn text_of(name: &str) -> String {
        omarchy_themes()
            .into_iter()
            .find(|(n, _)| n == name)
            .unwrap()
            .1
    }

    /// Omarchy's shipped themes, by name, with their `colors.toml` text.
    fn omarchy_themes() -> Vec<(String, String)> {
        let all: toml::Table =
            toml::from_str(include_str!("../tests/fixtures/omarchy_themes.toml")).unwrap();
        all.into_iter()
            .map(|(name, colors)| (name, toml::to_string(&colors).unwrap()))
            .collect()
    }

    /// In every theme a keeper's colour is neither the text's nor any
    /// window's, and one of the theme's own: the windows leave it out.
    #[test]
    fn a_keepers_colour_is_neither_texts_nor_a_windows() {
        let mut themes = vec![(BUILTIN.to_owned(), HONEY, None)];
        for (name, text) in omarchy_themes() {
            let table: toml::Table = toml::from_str(&text).unwrap();
            let foreground = table["foreground"].as_str().and_then(hex);
            themes.push((name, parse(&text).unwrap(), foreground));
        }
        assert!(themes.len() > 20, "{}", themes.len());
        for (name, theme, foreground) in themes {
            assert_ne!(Some(theme.keeper), foreground, "{name}");
            assert_ne!(theme.keeper, Color::Reset, "{name}");
            if name != BUILTIN {
                let table: toml::Table = toml::from_str(&text_of(&name)).unwrap();
                let own = table.values().filter_map(|v| v.as_str().and_then(hex));
                assert!(own.into_iter().any(|c| c == theme.keeper), "{name}");
            }
            for n in 1..=9 {
                assert_ne!(theme.keeper, theme.workspace(n), "{name}: window {n}");
            }
        }
    }

    /// imkr's own theme: a keeper in honey, as in the app; the window that
    /// was honey takes the next hue.
    #[test]
    fn honeys_keeper_is_honey_and_no_window_is() {
        assert_eq!(HONEY.keeper, Color::Rgb(250, 190, 0));
        assert_eq!(HONEY.palette().len(), 5);
        assert_eq!(HONEY.workspace(6), HONEY.blue);
        assert_eq!(HONEY.workspace(5), HONEY.orange);
    }

    /// A keeper takes its theme's yellow, as the app's keeper is honey,
    /// even where that is the working state's colour, and the windows
    /// leave it out: Catppuccin Latte's keeper is its #df8e1d, Tokyo Night's
    /// its #e0af68, and their windows keep five hues.
    #[test]
    fn a_keeper_takes_the_themes_yellow_and_the_windows_give_it_up() {
        for (name, yellow) in [
            ("catppuccin-latte", Color::Rgb(0xdf, 0x8e, 0x1d)),
            ("tokyo-night", Color::Rgb(0xe0, 0xaf, 0x68)),
        ] {
            let theme = parse(&text_of(name)).unwrap();
            assert_eq!(theme.keeper, yellow, "{name}");
            assert_eq!(theme.keeper, theme.warning, "{name}");
            assert_eq!(theme.palette().len(), 5, "{name}");
            assert!((1..=9).all(|n| theme.workspace(n) != yellow), "{name}");
            assert_eq!(theme.workspace(1), theme.blue, "{name}");
        }
    }

    /// A theme's `yellow` that is no yellow is passed over: Matte Black's
    /// is red (#b91c1c) and takes its orange accent's place no more, Lumon's
    /// is blue; their keepers are yellow or orange, or the old fallback.
    #[test]
    fn a_yellow_that_is_no_yellow_is_passed_over() {
        let red = Color::Rgb(0xb9, 0x1c, 0x1c);
        let theme = parse(&text_of("matte-black")).unwrap();
        assert_ne!(theme.keeper, red);
        assert_ne!(theme.keeper, theme.danger);
        assert!(
            hue(theme.keeper).is_some_and(|h| YELLOW_HUES.contains(&h)),
            "{:?}",
            theme.keeper
        );
        let theme = parse(&text_of("lumon")).unwrap();
        assert_ne!(theme.keeper, Color::Rgb(0x6f, 0xa4, 0xc9));
        assert_eq!(
            hue(Color::Rgb(0xdf, 0x8e, 0x1d)).map(f64::round),
            Some(35.0)
        );
        assert_eq!(hue(Color::Rgb(0xb9, 0xb9, 0xb9)), None);
    }

    /// A yellow too close to the text gives way to the other yellow, then to
    /// the orange; without any, the accent.
    #[test]
    fn a_yellow_like_the_text_gives_way_to_the_next() {
        let base = "accent = \"#7aa2f7\"\nforeground = \"#cccccc\"\nbackground = \"#111111\"\n";
        let keeper = |rest: &str| parse(&format!("{base}{rest}")).unwrap().keeper;
        let near = "yellow = \"#cdcbc0\"\n";
        assert_eq!(
            keeper(&format!(
                "{near}bright_yellow = \"#ffd700\"\norange = \"#ff8800\""
            )),
            Color::Rgb(0xff, 0xd7, 0x00)
        );
        assert_eq!(
            keeper(&format!("{near}orange = \"#ff8800\"")),
            Color::Rgb(0xff, 0x88, 0x00)
        );
        assert_eq!(keeper(near), Color::Rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(keeper(""), Color::Rgb(0x7a, 0xa2, 0xf7));
    }

    /// A theme's own `keeper` wins, and a window of that colour gives it up.
    #[test]
    fn a_themes_own_keeper_wins() {
        let theme =
            parse("accent = \"#7aa2f7\"\nmagenta = \"#ad8ee6\"\nkeeper = \"#ad8ee6\"").unwrap();
        assert_eq!(theme.keeper, Color::Rgb(0xad, 0x8e, 0xe6));
        assert_eq!(theme.workspace(2), theme.cyan);
    }

    /// Without a yellow, an accent that is the text's colour gives way to
    /// another of the theme's own colours, never the text and never honey.
    #[test]
    fn an_accent_like_the_text_gives_way_to_another_of_the_themes_colours() {
        let text = "accent = \"#cccccc\"\nforeground = \"#cccccc\"\nbackground = \"#111111\"\nbrown = \"#888888\"\nbright_red = \"#ff55aa\"";
        assert_eq!(parse(text).unwrap().keeper, Color::Rgb(0xff, 0x55, 0xaa));
    }

    /// A window's number on a state's colour reads: black on honey, light
    /// Latte green and the terminal's light named colours, white on dark.
    #[test]
    fn a_chips_text_reads_on_its_colour() {
        assert_eq!(readable_on(HONEY.warning), Color::Black);
        assert_eq!(readable_on(HONEY.danger), Color::Black);
        assert_eq!(readable_on(Color::Rgb(0x40, 0xa0, 0x2b)), Color::Black);
        assert_eq!(readable_on(Color::Rgb(0x28, 0x69, 0x83)), Color::White);
        assert_eq!(readable_on(Color::Blue), Color::White);
    }

    #[test]
    fn hex_colors() {
        assert_eq!(hex("#FFa000"), Some(Color::Rgb(255, 160, 0)));
        assert_eq!(hex("fff"), None);
        assert_eq!(hex("#12345"), None);
        assert_eq!(hex("#zz0000"), None);
    }

    #[test]
    fn names_cannot_escape_the_theme_folders() {
        assert_eq!(theme_dir("../../etc"), None);
        assert_eq!(theme_dir(".hidden"), None);
        assert_eq!(load("../../etc"), HONEY);
    }

    #[test]
    fn builtin_and_follow_come_first() {
        let names = available();
        assert_eq!(&names[..2], &[BUILTIN.to_owned(), FOLLOW.to_owned()]);
    }
}
