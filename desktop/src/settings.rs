//! `desktop.toml`, beside imkr's own config: how the window looks. An own
//! file, since imkr's servers write theirs as a whole.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fontconfig;

/// As terminals count it, in points: 12 are 16 pixels.
const FONT_SIZE: f32 = 12.;
const SMALLEST: f32 = 5.;
const LARGEST: f32 = 72.;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `None`: the desktop's monospace font.
    pub font: Option<String>,
    pub font_size: f32,
    /// On a Mac: Option is an Alt that is held, and writes nothing itself.
    pub option_as_alt: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font: None,
            font_size: FONT_SIZE,
            option_as_alt: false,
        }
    }
}

pub fn path() -> Option<PathBuf> {
    Some(
        imkr::embed::config_path()
            .ok()?
            .with_file_name("desktop.toml"),
    )
}

/// Whether the system tells fonts apart by capital letters. macOS finds
/// `menlo` too.
const CAPITALS_COUNT: bool = cfg!(not(target_os = "macos"));

/// The settings in the file at `path`, and what in it could not be used.
/// None at all is no problem, and a problem with one leaves the others. A
/// font counts only if the system `knows` it.
pub fn load(path: &Path, knows: impl Fn(&str) -> bool) -> (Settings, Vec<String>) {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text, knows),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Settings::default(), Vec::new()),
        Err(e) => (Settings::default(), vec![format!("cannot be read: {e}")]),
    }
}

fn parse(text: &str, knows: impl Fn(&str) -> bool) -> (Settings, Vec<String>) {
    let mut settings = Settings::default();
    let table: toml::Table = match toml::from_str(text) {
        Ok(table) => table,
        Err(e) => return (settings, vec![e.message().to_owned()]),
    };
    let mut problems = Vec::new();
    for (key, value) in &table {
        match key.as_str() {
            "font" => match value.as_str().map(str::trim) {
                Some(name) if knows(name) => settings.font = Some(name.to_owned()),
                Some(name) if !name.is_empty() => problems.push(unknown(name, CAPITALS_COUNT)),
                _ => problems.push("font: the name of a font, in quotes".to_owned()),
            },
            "font_size" => match number(value) {
                Some(size) if (SMALLEST..=LARGEST).contains(&size) => settings.font_size = size,
                _ => problems.push(format!("font_size: a number from {SMALLEST} to {LARGEST}")),
            },
            // No problem elsewhere: one file may serve several machines.
            "option_as_alt" => match value.as_bool() {
                Some(held) => settings.option_as_alt = held,
                None => problems.push("option_as_alt: true or false".to_owned()),
            },
            other => problems.push(format!("{other}: there is no such setting")),
        }
    }
    (settings, problems)
}

/// That there is no font `name`, and what may be wrong with the name.
fn unknown(name: &str, capitals_count: bool) -> String {
    let hint = if capitals_count {
        " Capital letters count."
    } else {
        ""
    };
    format!("font: no font here is called \"{name}\", so the system's is used.{hint}")
}

fn number(value: &toml::Value) -> Option<f32> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "a font size, checked against its limits by the caller"
    )]
    match value {
        toml::Value::Integer(n) => Some(*n as f32),
        toml::Value::Float(n) => Some(*n as f32),
        _ => None,
    }
}

/// Fonts of one width that systems bring along, the usual ones first.
const OF_ONE_WIDTH: [&str; 4] = [
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Noto Sans Mono",
    "Adwaita Mono",
];

/// The font the window writes in: the one set, else the desktop's, which
/// `asked` says. If nobody does, one of those `installed`. For a name it does
/// not know GPUI takes a font for text, whose letters differ in width.
pub fn family(
    set: Option<&str>,
    asked: impl FnOnce() -> Option<String>,
    installed: impl FnOnce() -> Vec<String>,
) -> String {
    set.map(str::to_owned).or_else(asked).unwrap_or_else(|| {
        let installed = installed();
        let mut usual = OF_ONE_WIDTH.into_iter();
        let there = usual.find(|name| installed.iter().any(|there| there == name));
        there.unwrap_or("monospace").to_owned()
    })
}

/// The desktop's monospace font. Omarchy keeps the user's choice there.
pub fn monospace() -> Option<String> {
    if cfg!(target_os = "macos") {
        return Some("Menlo".to_owned());
    }
    monospace_of(&mut Command::new("fc-match"))
}

fn monospace_of(fc_match: &mut Command) -> Option<String> {
    let asked = fc_match.args(["--format", "%{family[0]}", "monospace"]);
    let said = fontconfig::said_within(asked, fontconfig::PATIENCE_AT_START)?;
    let name = String::from_utf8(said).ok()?;
    Some(name.trim().to_owned()).filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{Settings, family, load, monospace_of, unknown};
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// There is no window before it is answered.
    #[test]
    fn the_monospace_font_is_not_waited_for_long() {
        let answer = |script: &str| monospace_of(Command::new("/bin/sh").args(["-c", script]));
        assert_eq!(answer("echo Mono").as_deref(), Some("Mono"));
        let began = Instant::now();
        assert_eq!(answer("exec sleep 50"), None);
        assert!(began.elapsed() < Duration::from_secs(8));
    }

    /// Without an answer from fontconfig the window had letters of different
    /// widths.
    #[test]
    fn the_font_has_one_width_even_if_nobody_names_one() {
        let installed = |names: &[&str]| names.iter().map(ToString::to_string).collect();
        let silent = || None;
        let some = || installed(&["Noto Sans", "Noto Sans Mono", "Liberation Mono"]);
        assert_eq!(family(None, silent, some), "Liberation Mono");
        let few = || installed(&["Noto Sans", "Noto Sans Mono CJK JP"]);
        assert_eq!(family(None, silent, few), "monospace");
        // Who names one gets it, and nothing else is asked.
        let named = || Some("Victor Mono".to_owned());
        assert_eq!(family(None, named, || unreachable!()), "Victor Mono");
        let set = family(Some("Hack"), || unreachable!(), || unreachable!());
        assert_eq!(set, "Hack");
    }

    fn parse(text: &str) -> (Settings, Vec<String>) {
        super::parse(text, |name| name == "Victor Mono")
    }

    /// GPUI took a font for text in its place, and nothing said why the
    /// letters ran into each other.
    #[test]
    fn a_font_that_is_not_there_is_said_and_left_out() {
        let (settings, problems) = parse("font = \"Viktor Mono\"\nfont_size = 14");
        assert_eq!((settings.font, settings.font_size), (None, 14.));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("\"Viktor Mono\""), "{problems:?}");
    }

    /// On a Mac they do not, and whoever tried again with others found
    /// nothing either.
    #[test]
    fn capital_letters_are_named_only_where_they_count() {
        let (_, problems) = parse("font = \"victor mono\"");
        let named = problems[0].contains("Capital");
        assert_eq!(named, !cfg!(target_os = "macos"), "{problems:?}");
        assert!(unknown("x", true).ends_with("is used. Capital letters count."));
        assert!(unknown("x", false).ends_with("is used."));
    }

    #[test]
    fn a_setting_that_cannot_be_used_leaves_the_others() {
        let (settings, problems) = parse("font = \"Victor Mono\"\nfont_size = 14\n");
        assert_eq!(settings.font.as_deref(), Some("Victor Mono"));
        assert_eq!((settings.font_size, problems.len()), (14., 0));

        let (settings, problems) = parse("option_as_alt = true\nfont_size = 14");
        assert!(
            settings.option_as_alt && problems.is_empty(),
            "{problems:?}"
        );

        let (settings, problems) = parse("font = 3\nfont_size = 11.5\ncolour = \"red\"");
        assert_eq!((settings.font, settings.font_size), (None, 11.5));
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("font:")));
        assert!(problems.iter().any(|p| p.starts_with("colour:")));
    }

    #[test]
    fn a_broken_file_is_named_and_the_defaults_apply() {
        for broken in [
            "font = ",
            "font_size = 0",
            "font_size = nan",
            "font = \"\"",
            "option_as_alt = 1",
        ] {
            let (settings, problems) = parse(broken);
            assert_eq!(settings, Settings::default(), "{broken}");
            assert_eq!(problems.len(), 1, "{broken}: {problems:?}");
        }
    }

    #[test]
    fn no_file_is_no_problem() {
        let gone = Path::new("/nonexistent/desktop.toml");
        assert_eq!(load(gone, |_| true), (Settings::default(), Vec::new()));
        let (_, problems) = load(Path::new("/"), |_| true);
        assert_eq!(problems.len(), 1, "a folder in its place");
    }
}
