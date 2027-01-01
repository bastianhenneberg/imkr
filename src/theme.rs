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
    /// A keeper's hive and name, and the bee before a bee's name: in every
    /// theme the yellow Claude Code writes "Update available" in, 256-colour
    /// 220 (`KEEPER`), on a light theme's ground its darker 94
    /// (`LIGHT_KEEPER`), as Bastian chose (14.12.2026); a theme's own
    /// `keeper` in its `colors.toml` wins.
    pub keeper: Color,
    /// The hue windows leave out, so that none looks like the keeper: the
    /// theme's yellow (`set_apart_for`), or its own `keeper`.
    pub set_apart: Color,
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
    keeper: KEEPER,
    set_apart: HONEY_RGB,
};

/// imkr's honey, the app's accent.
const HONEY_RGB: Color = Color::Rgb(250, 190, 0);

/// The keeper's yellow: the 256-colour palette's 220 (`#ffd700`), in which
/// Claude Code writes "Update available", measured with `imkr read
/// --styled`. Brighter and more yellow than honey, the working state's
/// colour, which reads as orange beside it.
pub const KEEPER: Color = Color::Indexed(220);

/// The keeper's yellow on a light theme's ground (`mode = "light"` in its
/// `colors.toml`): the palette's 94 (`#875f00`), the same gold darker, at
/// least 3:1 on every light theme's ground. 178 and 136 were too pale on
/// Catppuccin Latte (1.85:1 and 2.95:1).
pub const LIGHT_KEEPER: Color = Color::Indexed(94);

impl Theme {
    /// The hues windows take, the theme's yellow left out (`set_apart`): a
    /// window never looks like a keeper.
    pub fn palette(&self) -> Vec<Color> {
        let hues = self.hues();
        let apart = self.set_apart;
        let kept: Vec<Color> = hues
            .iter()
            .copied()
            .filter(|&c| c != apart && distance(c, apart).is_none_or(|d| d >= SAME))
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
    if name == BUILTIN {
        return HONEY;
    }
    colors_file(name)
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| parse(&text))
        .unwrap_or(HONEY)
}

/// Where the colours of theme `name` are. The built-in one has none of its
/// own and is drawn on the terminal's, which are the desktop's.
fn colors_file(name: &str) -> Option<PathBuf> {
    match name {
        BUILTIN | FOLLOW => Some(omarchy_state().join("theme/colors.toml")),
        name => theme_dir(name).map(|dir| dir.join("colors.toml")),
    }
}

/// The name of Omarchy's current theme, e.g. `catppuccin`.
pub fn omarchy_current() -> Option<String> {
    current_in(&omarchy_state())
}

fn current_in(state: &Path) -> Option<String> {
    let name = fs::read_to_string(state.join("theme.name")).ok()?;
    Some(name.trim().to_owned()).filter(|n| !n.is_empty())
}

/// Omarchy's current theme as last looked at: its name and its colours.
/// The colours can land after the name, so both count.
#[derive(Debug, Default)]
pub struct Followed {
    name: Option<String>,
    colors: crate::seen::Contents,
}

impl Followed {
    /// Whether Omarchy switched themes since the last look. Never without
    /// Omarchy.
    pub fn changed(&mut self) -> bool {
        self.changed_in(&omarchy_state())
    }

    fn changed_in(&mut self, state: &Path) -> bool {
        let name = current_in(state);
        let named = name != self.name;
        self.name = name;
        // Both looked at, whatever the name says.
        self.colors
            .changed(&state.join("theme/colors.toml"))
            .is_some()
            || named
    }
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
        keeper: KEEPER,
        set_apart: accent,
    };
    let light = table.get("mode").and_then(toml::Value::as_str) == Some("light");
    let own = color("keeper");
    theme.keeper = own.unwrap_or(if light { LIGHT_KEEPER } else { KEEPER });
    theme.set_apart = own.unwrap_or_else(|| {
        let yellows: Vec<Color> = YELLOWS.iter().filter_map(|k| color(k)).collect();
        let others: Vec<Color> = OTHER_COLOURS.iter().filter_map(|k| color(k)).collect();
        set_apart_for(
            &theme,
            color("foreground"),
            color("background"),
            &yellows,
            &others,
        )
    });
    Some(theme)
}

/// The colours windows leave out in a theme's `colors.toml`, the first there
/// and apart from the text taken: its yellow, which the keeper's was until
/// it became 220, then its other yellow, then its orange.
const YELLOWS: [&str; 3] = ["yellow", "bright_yellow", "orange"];

/// The colours of a theme besides its yellows and accent set apart from the
/// windows when none of those stands out, in its `colors.toml`.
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

/// The colour windows leave out in a theme without a `keeper` of its own:
/// the first of its `yellows` that is yellow or orange and apart from the
/// text, even where it is the working state's colour. Without one, the
/// theme's accent when it stands apart from the text and reads on the
/// background. Otherwise, as in grey themes, the one of the theme's
/// `others` furthest from the text, red and every window hue, readable
/// ones first. Never a colour from outside the theme. The windows as they
/// were when this was the keeper's colour (0.21.191).
fn set_apart_for(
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

/// Red, green and blue.
pub type Rgb = [u8; 3];

/// The colours a terminal has of its own, which programs name by number or
/// not at all. A program that shows imkr in a window of its own (`embed`)
/// is that terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalColours {
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    /// Black, red, green, yellow, blue, magenta, cyan and white, then the
    /// bright ones.
    pub sixteen: [Rgb; 16],
}

impl TerminalColours {
    /// Without a theme: dark, with the background and the foreground that
    /// programs asking for them are told (`term::Listener`).
    pub const DARK: Self = Self {
        background: [0x1e, 0x1e, 0x2e],
        foreground: [0xcd, 0xd6, 0xf4],
        cursor: [0xcd, 0xd6, 0xf4],
        sixteen: [
            [0x1e, 0x1e, 0x2e],
            [0xf3, 0x8b, 0xa8],
            [0xa6, 0xe3, 0xa1],
            [0xf9, 0xe2, 0xaf],
            [0x89, 0xb4, 0xfa],
            [0xf5, 0xc2, 0xe7],
            [0x94, 0xe2, 0xd5],
            [0xcd, 0xd6, 0xf4],
            [0x58, 0x5b, 0x70],
            [0xf3, 0x8b, 0xa8],
            [0xa6, 0xe3, 0xa1],
            [0xf9, 0xe2, 0xaf],
            [0x89, 0xb4, 0xfa],
            [0xf5, 0xc2, 0xe7],
            [0x94, 0xe2, 0xd5],
            [0xcd, 0xd6, 0xf4],
        ],
    };

    /// What Omarchy calls the sixteen in a `colors.toml`, as it hands them
    /// to the terminals (its `ghostty.conf.tpl`).
    const NAMES: [&str; 16] = [
        "background",
        "red",
        "green",
        "yellow",
        "blue",
        "magenta",
        "cyan",
        "foreground",
        "muted",
        "bright_red",
        "bright_green",
        "bright_yellow",
        "bright_blue",
        "bright_magenta",
        "bright_cyan",
        "bright_foreground",
    ];

    /// Reads an Omarchy `colors.toml`. `None` without a background and a
    /// foreground: half a theme could leave text that cannot be read. A
    /// bright colour that is missing is the plain one, any other the
    /// foreground.
    fn parse(text: &str) -> Option<Self> {
        let table: toml::Table = toml::from_str(text).ok()?;
        let color = |key: &str| match table.get(key)?.as_str().and_then(hex)? {
            Color::Rgb(red, green, blue) => Some([red, green, blue]),
            _ => None,
        };
        let background = color("background")?;
        let foreground = color("foreground")?;
        let mut sixteen = [foreground; 16];
        for (i, name) in Self::NAMES.iter().enumerate() {
            sixteen[i] = color(name)
                .or_else(|| color(name.strip_prefix("bright_")?))
                .unwrap_or(foreground);
        }
        Some(Self {
            background,
            foreground,
            cursor: color("bright_foreground").unwrap_or(foreground),
            sixteen,
        })
    }
}

/// Keeps a window's colours those of the theme in imkr's settings, also
/// when the desktop switches its own.
#[derive(Debug, Default)]
pub struct FollowedColours {
    config: crate::seen::Seen,
    theme: String,
    file: Option<PathBuf>,
    colors: crate::seen::Contents,
    shown: Option<TerminalColours>,
}

impl FollowedColours {
    /// The colours to show if they are others than at the last look; always
    /// some at the first one.
    pub fn changed(&mut self) -> Option<TerminalColours> {
        let config = crate::config::path().unwrap_or_default();
        if self.config.changed(&config) || self.theme.is_empty() {
            self.theme = crate::config::Config::load().0.theme;
        }
        self.changed_in(colors_file(&self.theme))
    }

    fn changed_in(&mut self, file: Option<PathBuf>) -> Option<TerminalColours> {
        let elsewhere = file != self.file;
        if elsewhere {
            self.colors = crate::seen::Contents::default();
            self.file = file;
        }
        let written = self
            .file
            .as_deref()
            .and_then(|file| self.colors.changed(file));
        let read = written
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| TerminalColours::parse(&text));
        // A file that is gone or half written is one being replaced: what
        // is shown stays. Only another theme without colours takes it away.
        let now = match read {
            Some(colours) => colours,
            None if elsewhere || self.shown.is_none() => TerminalColours::DARK,
            None => return None,
        };
        (self.shown.replace(now) != Some(now)).then_some(now)
    }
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

    /// A theme's colours can land after its name, and within the same tick
    /// of the kernel's clock as the ones before.
    #[test]
    fn colours_written_in_the_same_tick_are_followed() {
        let state = crate::testdir::root().join("theme-followed");
        let mut followed = Followed::default();
        assert!(!followed.changed_in(&state), "no Omarchy");
        fs::create_dir_all(state.join("theme")).unwrap();
        fs::write(state.join("theme.name"), "nord\n").unwrap();
        assert!(followed.changed_in(&state), "the name");
        let colors = state.join("theme/colors.toml");
        fs::write(&colors, "accent = \"#111111\"").unwrap();
        assert!(followed.changed_in(&state), "its colours");
        assert!(!followed.changed_in(&state), "said once");
        crate::seen::rewrite_unnoticed(&colors, "accent = \"#222222\"");
        assert!(followed.changed_in(&state), "other colours");
    }

    /// The sixteen as Omarchy gives them to Ghostty, so that imkr looks the
    /// same in its own window. Every shipped theme has all of them.
    #[test]
    fn a_terminals_colours_are_the_themes() {
        let colours = TerminalColours::parse(&text_of("catppuccin")).unwrap();
        assert_eq!(colours, TerminalColours::DARK);
        let latte = TerminalColours::parse(&text_of("catppuccin-latte")).unwrap();
        assert_eq!(latte.background, [0xef, 0xf1, 0xf5]);
        assert_eq!(latte.sixteen[0], latte.background);
        assert_eq!(latte.sixteen[7], latte.foreground);
        assert_eq!(latte.sixteen[8], [0xac, 0xb0, 0xbe], "muted");
        for (name, text) in omarchy_themes() {
            let table: toml::Table = toml::from_str(&text).unwrap();
            for key in TerminalColours::NAMES {
                assert!(table.contains_key(key), "{name}: {key}");
            }
            assert!(TerminalColours::parse(&text).is_some(), "{name}");
        }
    }

    #[test]
    fn a_theme_with_gaps_can_still_be_read() {
        let few = "background = \"#000000\"\nforeground = \"#eeeeee\"\nred = \"#aa0000\"";
        let colours = TerminalColours::parse(few).unwrap();
        assert_eq!(colours.sixteen[9], [0xaa, 0, 0], "bright red is red");
        assert_eq!(colours.sixteen[2], colours.foreground, "no green");
        assert_eq!(colours.cursor, colours.foreground);
        assert_eq!(TerminalColours::parse("background = \"#000000\""), None);
        assert_eq!(TerminalColours::parse("not toml ["), None);
    }

    /// A switch of the desktop's theme arrives, the moment its file is not
    /// there does not.
    #[test]
    fn a_windows_colours_follow_the_theme() {
        let dir = crate::testdir::root().join("theme-window");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("colors.toml");
        let text = |ground: &str| format!("background = \"{ground}\"\nforeground = \"#eeeeee\"");
        let mut followed = FollowedColours::default();
        let mut look = |file: Option<&PathBuf>| {
            let now = followed.changed_in(file.cloned())?;
            Some(now.background)
        };
        let none = TerminalColours::DARK.background;
        assert_eq!(look(Some(&file)), Some(none), "the first look");
        assert_eq!(look(Some(&file)), None, "no theme yet");
        fs::write(&file, text("#111111")).unwrap();
        assert_eq!(look(Some(&file)), Some([0x11; 3]));
        assert_eq!(look(Some(&file)), None, "said once");
        fs::remove_file(&file).unwrap();
        assert_eq!(look(Some(&file)), None, "being replaced");
        fs::write(&file, "background = \"#22").unwrap();
        assert_eq!(look(Some(&file)), None, "half written");
        fs::write(&file, text("#222222")).unwrap();
        assert_eq!(look(Some(&file)), Some([0x22; 3]));
        assert_eq!(look(None), Some(none), "a theme that is not installed");
        assert_eq!(look(Some(&file)), Some([0x22; 3]), "and back");
    }

    #[test]
    fn reads_the_extra_hues_and_gives_workspaces_colors() {
        let theme = parse("accent = \"#00ff00\"\nblue = \"#0000ff\"\nmagenta = \"#ff00ff\"\nlighter_background = \"#222222\"").unwrap();
        assert_eq!(theme.blue, Color::Rgb(0, 0, 255));
        assert_eq!(theme.surface, Color::Rgb(0x22, 0x22, 0x22));
        assert_eq!(theme.workspace(1), theme.blue);
        assert_eq!(theme.workspace(2), theme.magenta);
        // No yellow: the accent is set apart, also the warning's: five hues.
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

    /// In every theme the keeper is 220, Claude Code's "Update available"
    /// yellow, in a light one (`mode = "light"`) the darker 94. What the
    /// windows leave out is one of the theme's own colours, not the text's,
    /// and no window takes it.
    #[test]
    fn a_keeper_is_claudes_yellow_and_no_window_takes_the_themes() {
        let mut themes = vec![(BUILTIN.to_owned(), HONEY, None, false)];
        for (name, text) in omarchy_themes() {
            let table: toml::Table = toml::from_str(&text).unwrap();
            let foreground = table["foreground"].as_str().and_then(hex);
            let light = table.get("mode").and_then(toml::Value::as_str) == Some("light");
            themes.push((name, parse(&text).unwrap(), foreground, light));
        }
        assert!(themes.len() > 20, "{}", themes.len());
        let lights = themes.iter().filter(|(.., light)| *light).count();
        assert!(lights >= 3, "{lights}");
        for (name, theme, foreground, light) in themes {
            let keeper = if light { LIGHT_KEEPER } else { KEEPER };
            assert_eq!(theme.keeper, keeper, "{name}");
            assert_ne!(Some(theme.set_apart), foreground, "{name}");
            if name != BUILTIN {
                let table: toml::Table = toml::from_str(&text_of(&name)).unwrap();
                let own = table.values().filter_map(|v| v.as_str().and_then(hex));
                assert!(own.into_iter().any(|c| c == theme.set_apart), "{name}");
            }
            for n in 1..=9 {
                assert_ne!(theme.set_apart, theme.workspace(n), "{name}: window {n}");
                assert_ne!(theme.keeper, theme.workspace(n), "{name}: window {n}");
            }
        }
        assert_eq!(KEEPER, Color::Indexed(220));
        assert_eq!(LIGHT_KEEPER, Color::Indexed(94));
    }

    /// Catppuccin Latte is light: its keeper is 94; Catppuccin and Tokyo
    /// Night are dark: 220. Neither is the working state's colour.
    #[test]
    fn a_light_theme_takes_the_darker_yellow() {
        for (name, keeper) in [
            ("catppuccin-latte", LIGHT_KEEPER),
            ("catppuccin", KEEPER),
            ("tokyo-night", KEEPER),
        ] {
            let theme = parse(&text_of(name)).unwrap();
            assert_eq!(theme.keeper, keeper, "{name}");
            assert_ne!(theme.keeper, theme.warning, "{name}");
        }
        let dark = "accent = \"#7aa2f7\"\nmode = \"dark\"";
        assert_eq!(parse(dark).unwrap().keeper, KEEPER);
        assert_eq!(parse("accent = \"#7aa2f7\"").unwrap().keeper, KEEPER);
        let light = "accent = \"#7aa2f7\"\nmode = \"light\"";
        assert_eq!(parse(light).unwrap().keeper, LIGHT_KEEPER);
    }

    /// The 256-colour palette's colour `n` (16 to 231, the colour cube) as
    /// xterm and most terminals draw it.
    fn cube(n: u8) -> Color {
        let level = |i: u8| if i == 0 { 0 } else { 55 + 40 * i };
        let i = n - 16;
        Color::Rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
    }

    /// The light keeper reads on every light theme's ground: at least 3:1,
    /// the least for text and lines to be told apart.
    #[test]
    fn the_light_keeper_reads_on_every_light_theme() {
        let Color::Indexed(n) = LIGHT_KEEPER else {
            panic!("{LIGHT_KEEPER:?}");
        };
        let colour = cube(n);
        assert_eq!(colour, Color::Rgb(0x87, 0x5f, 0x00));
        assert_eq!(cube(220), Color::Rgb(0xff, 0xd7, 0x00));
        let mut light = 0;
        for (name, text) in omarchy_themes() {
            let table: toml::Table = toml::from_str(&text).unwrap();
            if table.get("mode").and_then(toml::Value::as_str) != Some("light") {
                continue;
            }
            light += 1;
            let ground = table["background"].as_str().and_then(hex).unwrap();
            let ratio = contrast(colour, ground).unwrap();
            assert!(ratio >= 3.0, "{name}: {ratio:.2}");
        }
        assert!(light >= 3, "{light}");
    }

    /// imkr's own theme: a keeper in 220, not in honey, the working state's
    /// colour; the window that was honey still takes the next hue.
    #[test]
    fn honeys_keeper_is_claudes_yellow_and_no_window_is_honey() {
        assert_eq!(HONEY.keeper, Color::Indexed(220));
        assert_ne!(HONEY.keeper, HONEY.warning);
        assert_eq!(HONEY.set_apart, Color::Rgb(250, 190, 0));
        assert_eq!(HONEY.palette().len(), 5);
        assert_eq!(HONEY.workspace(6), HONEY.blue);
        assert_eq!(HONEY.workspace(5), HONEY.orange);
    }

    /// The windows leave the theme's yellow out, as they did while it was
    /// the keeper's, even where that is the working state's colour:
    /// Catppuccin Latte's #df8e1d, Tokyo Night's #e0af68; their windows
    /// keep five hues.
    #[test]
    fn the_windows_give_up_the_themes_yellow() {
        for (name, yellow) in [
            ("catppuccin-latte", Color::Rgb(0xdf, 0x8e, 0x1d)),
            ("tokyo-night", Color::Rgb(0xe0, 0xaf, 0x68)),
        ] {
            let theme = parse(&text_of(name)).unwrap();
            assert_eq!(theme.set_apart, yellow, "{name}");
            assert_eq!(theme.set_apart, theme.warning, "{name}");
            assert_eq!(theme.palette().len(), 5, "{name}");
            assert!((1..=9).all(|n| theme.workspace(n) != yellow), "{name}");
            assert_eq!(theme.workspace(1), theme.blue, "{name}");
        }
    }

    /// A theme's `yellow` that is no yellow is passed over: Matte Black's
    /// is red (#b91c1c), Lumon's blue; the windows give up a yellow or an
    /// orange, or the old fallback, not them.
    #[test]
    fn a_yellow_that_is_no_yellow_is_passed_over() {
        let red = Color::Rgb(0xb9, 0x1c, 0x1c);
        let theme = parse(&text_of("matte-black")).unwrap();
        assert_ne!(theme.set_apart, red);
        assert_ne!(theme.set_apart, theme.danger);
        assert!(
            hue(theme.set_apart).is_some_and(|h| YELLOW_HUES.contains(&h)),
            "{:?}",
            theme.set_apart
        );
        let theme = parse(&text_of("lumon")).unwrap();
        assert_ne!(theme.set_apart, Color::Rgb(0x6f, 0xa4, 0xc9));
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
        let apart = |rest: &str| parse(&format!("{base}{rest}")).unwrap().set_apart;
        let near = "yellow = \"#cdcbc0\"\n";
        assert_eq!(
            apart(&format!(
                "{near}bright_yellow = \"#ffd700\"\norange = \"#ff8800\""
            )),
            Color::Rgb(0xff, 0xd7, 0x00)
        );
        assert_eq!(
            apart(&format!("{near}orange = \"#ff8800\"")),
            Color::Rgb(0xff, 0x88, 0x00)
        );
        assert_eq!(apart(near), Color::Rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(apart(""), Color::Rgb(0x7a, 0xa2, 0xf7));
    }

    /// A theme's own `keeper` wins, light or dark, and a window of that
    /// colour gives it up.
    #[test]
    fn a_themes_own_keeper_wins() {
        for mode in ["dark", "light"] {
            let theme = parse(&format!(
                "accent = \"#7aa2f7\"\nmagenta = \"#ad8ee6\"\nkeeper = \"#ad8ee6\"\nmode = \"{mode}\""
            ))
            .unwrap();
            assert_eq!(theme.keeper, Color::Rgb(0xad, 0x8e, 0xe6), "{mode}");
            assert_eq!(theme.workspace(2), theme.cyan, "{mode}");
        }
    }

    /// Without a yellow, an accent that is the text's colour gives way to
    /// another of the theme's own colours, never the text and never honey.
    #[test]
    fn an_accent_like_the_text_gives_way_to_another_of_the_themes_colours() {
        let text = "accent = \"#cccccc\"\nforeground = \"#cccccc\"\nbackground = \"#111111\"\nbrown = \"#888888\"\nbright_red = \"#ff55aa\"";
        assert_eq!(parse(text).unwrap().set_apart, Color::Rgb(0xff, 0x55, 0xaa));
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
