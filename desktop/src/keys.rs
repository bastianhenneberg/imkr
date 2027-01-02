//! Keys as GPUI reports them, turned into the events a terminal hands imkr.
//!
//! imkr and the programs in it know the keys a terminal can send, so what a
//! terminal cannot tell apart arrives here as it would from one: Ctrl+I is
//! Tab, Ctrl+[ is Esc.

use gpui_kit::Keystroke;
use imkr::embed::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, PartialEq, Eq)]
pub enum Pressed {
    /// Typed into the session.
    Keys(Vec<KeyEvent>),
    /// Text. It goes to the input method first, which may have more to say
    /// to it, and comes back from there.
    Text(String),
    /// The clipboard goes in as a paste.
    Paste,
    /// Kept from the session: nothing it could know, or a copy. imkr copies
    /// what is marked by itself, and Ctrl+Shift+C must not end up there as
    /// Ctrl+C, which stops programs.
    Nothing,
}

/// What Alt, or a Mac's Option, does to a key with a character on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alt {
    /// It is held beside the key, as on Linux.
    Held,
    /// It writes what the layout has there: `@` with Option+L on a German
    /// Mac, where many a bracket cannot be typed without it.
    Writes,
    /// A Mac's Option as an Alt that is held. macOS says what it would
    /// write all the same.
    Option,
}

impl Alt {
    /// On a Mac or not, where `option_as_alt` is the user's setting.
    pub fn of(mac: bool, option_as_alt: bool) -> Self {
        match (mac, option_as_alt) {
            (false, _) => Self::Held,
            (true, false) => Self::Writes,
            (true, true) => Self::Option,
        }
    }
}

pub fn pressed(stroke: &Keystroke, alt: Alt) -> Pressed {
    let held = &stroke.modifiers;
    // The desktop's own key.
    if held.platform {
        return Pressed::Nothing;
    }
    match stroke.key.as_str() {
        "v" if held.control && held.shift => return Pressed::Paste,
        "insert" if held.shift => return Pressed::Paste,
        "c" if held.control && held.shift => return Pressed::Nothing,
        "insert" if held.control => return Pressed::Nothing,
        "paste" => return Pressed::Paste,
        _ => {}
    }

    let mut modifiers = KeyModifiers::NONE;
    modifiers.set(KeyModifiers::SHIFT, held.shift);
    modifiers.set(KeyModifiers::ALT, held.alt);
    modifiers.set(KeyModifiers::CONTROL, held.control);

    if let Some(code) = named(&stroke.key, held.shift) {
        return Pressed::Keys(vec![KeyEvent::new(code, modifiers)]);
    }
    if held.control {
        // For a key whose character is not ASCII, GPUI names the one an
        // American keyboard has in its place: `[` for a German `ü`, and with
        // Ctrl that would be Esc. A letter stays: Ctrl+C has to work with a
        // Russian layout too.
        let typed = stroke.key_char.as_deref().unwrap_or_default();
        if !typed.is_ascii() && !stroke.key.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Pressed::Nothing;
        }
        return with_control(&stroke.key, modifiers);
    }
    // What the layout makes of it: AltGr, dead keys and compose are in
    // there. A dead key by itself has nothing yet.
    let text = stroke.key_char.clone().unwrap_or_default();
    let keys = match alt {
        Alt::Held if held.alt => typed(&text, KeyModifiers::ALT),
        Alt::Option if held.alt => {
            let key = if held.shift {
                stroke.key.to_uppercase()
            } else {
                stroke.key.clone()
            };
            // More than one character is the name of a key without any.
            let one = key.chars().nth(1).is_none();
            typed(if one { &key } else { "" }, KeyModifiers::ALT)
        }
        _ if text.chars().all(char::is_control) => return Pressed::Nothing,
        _ => return Pressed::Text(text),
    };
    if keys.is_empty() {
        Pressed::Nothing
    } else {
        Pressed::Keys(keys)
    }
}

/// `text` as the keys a terminal says it was typed with. None for control
/// characters: composed text is text, whatever the input method makes of it.
pub fn typed(text: &str, held: KeyModifiers) -> Vec<KeyEvent> {
    text.chars()
        .filter(|c| !c.is_control())
        .map(|c| {
            // As a terminal says it: Shift belongs to capital letters, in
            // everything else it is part of the character.
            let mut modifiers = held;
            modifiers.set(KeyModifiers::SHIFT, c.is_uppercase());
            KeyEvent::new(KeyCode::Char(c), modifiers)
        })
        .collect()
}

/// Ctrl with the character `key`. Shift makes no difference to a terminal.
fn with_control(key: &str, modifiers: KeyModifiers) -> Pressed {
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return Pressed::Nothing;
    };
    let alt = modifiers & KeyModifiers::ALT;
    let (code, modifiers) = match c.to_ascii_lowercase() {
        'i' => (KeyCode::Tab, alt),
        'm' => (KeyCode::Enter, alt),
        '[' => (KeyCode::Esc, alt),
        '/' => (KeyCode::Char('7'), alt | KeyModifiers::CONTROL),
        c if c.is_ascii() => (KeyCode::Char(c), alt | KeyModifiers::CONTROL),
        _ => return Pressed::Nothing,
    };
    Pressed::Keys(vec![KeyEvent::new(code, modifiers)])
}

/// The keys that are no character. GPUI calls the keypad's by the same names.
fn named(key: &str, shift: bool) -> Option<KeyCode> {
    Some(match key {
        "enter" => KeyCode::Enter,
        "tab" if shift => KeyCode::BackTab,
        "tab" => KeyCode::Tab,
        "space" => KeyCode::Char(' '),
        "backspace" => KeyCode::Backspace,
        "escape" => KeyCode::Esc,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "insert" => KeyCode::Insert,
        "delete" => KeyCode::Delete,
        key => match key.strip_prefix('f')?.parse() {
            Ok(n @ 1..=24) => KeyCode::F(n),
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{Alt, Pressed, pressed, typed};
    use gpui_kit::{Keystroke, Modifiers};
    use imkr::embed::event::{KeyCode, KeyEvent, KeyModifiers as M};

    /// A key held with `held` (c, a, s, p) as GPUI reports it.
    fn press_with(alt: Alt, held: &str, key: &str, text: Option<&str>) -> Pressed {
        let stroke = Keystroke {
            modifiers: Modifiers {
                control: held.contains('c'),
                alt: held.contains('a'),
                shift: held.contains('s'),
                platform: held.contains('p'),
                function: false,
            },
            key: key.into(),
            key_char: text.map(Into::into),
        };
        pressed(&stroke, alt)
    }

    /// On Linux.
    fn press(held: &str, key: &str, text: Option<&str>) -> Pressed {
        press_with(Alt::Held, held, key, text)
    }

    fn one(code: KeyCode, modifiers: M) -> Pressed {
        Pressed::Keys(vec![KeyEvent::new(code, modifiers)])
    }

    #[test]
    fn keys_arrive_as_from_a_terminal() {
        use KeyCode::{BackTab, Backspace, Char, Delete, Down, Enter, Esc, F, PageUp, Tab, Up};
        for (held, key, text, code, modifiers) in [
            // Letters, capitals, and the layout's own.
            ("", "a", Some("a"), Char('a'), M::NONE),
            ("s", "a", Some("A"), Char('A'), M::SHIFT),
            ("", "ö", Some("ö"), Char('ö'), M::NONE),
            ("s", "ö", Some("Ö"), Char('Ö'), M::SHIFT),
            ("", "!", Some("!"), Char('!'), M::NONE),
            ("s", "/", Some("/"), Char('/'), M::NONE),
            // AltGr is in the text, not among the modifiers.
            ("", "@", Some("@"), Char('@'), M::NONE),
            ("", "[", Some("["), Char('['), M::NONE),
            ("", "|", Some("|"), Char('|'), M::NONE),
            // A dead key once its letter came.
            ("", "ecircumflex", Some("ê"), Char('ê'), M::NONE),
            ("", "space", Some(" "), Char(' '), M::NONE),
            ("", "7", Some("7"), Char('7'), M::NONE),
            // Ctrl, also where a terminal knows only one of two.
            ("c", "b", None, Char('b'), M::CONTROL),
            ("cs", "b", None, Char('b'), M::CONTROL),
            ("c", "space", Some(" "), Char(' '), M::CONTROL),
            ("c", "i", None, Tab, M::NONE),
            ("c", "m", None, Enter, M::NONE),
            ("c", "[", None, Esc, M::NONE),
            ("c", "/", Some("/"), Char('7'), M::CONTROL),
            // Alt, and both.
            ("a", "x", Some("x"), Char('x'), M::ALT),
            ("as", "x", Some("X"), Char('X'), M::ALT.union(M::SHIFT)),
            ("a", "1", Some("1"), Char('1'), M::ALT),
            ("ca", "x", None, Char('x'), M::CONTROL.union(M::ALT)),
            // The others.
            ("", "enter", None, Enter, M::NONE),
            ("s", "enter", None, Enter, M::SHIFT),
            ("a", "enter", None, Enter, M::ALT),
            ("", "tab", None, Tab, M::NONE),
            ("s", "tab", None, BackTab, M::SHIFT),
            ("", "escape", None, Esc, M::NONE),
            ("", "backspace", None, Backspace, M::NONE),
            ("c", "backspace", None, Backspace, M::CONTROL),
            ("", "delete", None, Delete, M::NONE),
            ("", "up", None, Up, M::NONE),
            ("s", "down", None, Down, M::SHIFT),
            ("", "pageup", None, PageUp, M::NONE),
            ("", "f1", None, F(1), M::NONE),
            ("c", "f12", None, F(12), M::CONTROL),
        ] {
            let got = match press(held, key, text) {
                // No input method had anything to say to it.
                Pressed::Text(text) => Pressed::Keys(typed(&text, M::NONE)),
                got => got,
            };
            assert_eq!(got, one(code, modifiers), "{held}-{key} {text:?}");
        }
    }

    /// An input method, and on a Mac a dead key, makes something of it.
    #[test]
    fn text_goes_to_the_input_method_and_the_rest_does_not() {
        for (key, text) in [("a", "a"), ("@", "@"), ("ecircumflex", "ê")] {
            assert_eq!(press("", key, Some(text)), Pressed::Text(text.into()));
        }
        for (held, key, text) in [("", "enter", "\n"), ("", "space", " "), ("a", "x", "x")] {
            let got = press(held, key, Some(text));
            assert!(matches!(got, Pressed::Keys(_)), "{held}-{key}: {got:?}");
        }
    }

    /// As GPUI reports a German Mac: without Option's own characters there
    /// was no `@` and no bracket.
    #[test]
    fn option_writes_what_is_on_the_key_unless_it_is_to_be_alt() {
        let press = |alt, key, held, text| press_with(alt, held, key, Some(text));
        for (key, text) in [("l", "@"), ("5", "["), ("n", "~")] {
            let got = press(Alt::Writes, key, "a", text);
            assert_eq!(got, Pressed::Text(text.into()));
            let c = key.chars().next().unwrap();
            let alt = one(KeyCode::Char(c), M::ALT);
            assert_eq!(press(Alt::Option, key, "a", text), alt);
        }
        let capital = one(KeyCode::Char('L'), M::ALT.union(M::SHIFT));
        assert_eq!(press(Alt::Option, "l", "as", "ﬂ"), capital);
        // The name of a key that has no character is not typed out.
        for held in ["a", "as"] {
            assert_eq!(press_with(Alt::Option, held, "f25", None), Pressed::Nothing);
        }
        assert_eq!(Alt::of(true, false), Alt::Writes);
        assert_eq!(Alt::of(true, true), Alt::Option);
        // Linux has no such key, whatever the settings say.
        assert_eq!(Alt::of(false, true), Alt::Held);
        // Word by word, whatever Option is.
        for alt in [Alt::Writes, Alt::Option] {
            let left = press_with(alt, "a", "left", None);
            assert_eq!(left, one(KeyCode::Left, M::ALT));
        }
    }

    #[test]
    fn pasting_is_one_of_three_keys() {
        for (held, key) in [("cs", "v"), ("s", "insert"), ("", "paste")] {
            assert_eq!(press(held, key, None), Pressed::Paste, "{held}-{key}");
        }
        // Ctrl+V goes to the program: it may want the picture itself.
        assert_eq!(press("c", "v", None), one(KeyCode::Char('v'), M::CONTROL));
    }

    /// Ctrl+Shift+C copies in a terminal. As Ctrl+C it would stop the
    /// program.
    #[test]
    fn a_copy_never_stops_a_program() {
        assert_eq!(press("cs", "c", None), Pressed::Nothing);
        assert_eq!(press("c", "insert", None), Pressed::Nothing);
        assert_eq!(press("c", "c", None), one(KeyCode::Char('c'), M::CONTROL));
    }

    /// As GPUI reports them on a German, French and Russian keyboard: Ctrl
    /// with `ü` came as Ctrl and `[`, which is Esc and stops an agent.
    #[test]
    fn ctrl_goes_by_what_is_on_the_key() {
        for (held, key, text) in [
            ("c", "[", "ü"),
            ("ca", "[", "ü"),
            ("c", ";", "ö"),
            ("c", "'", "ä"),
            ("c", "-", "ß"),
            ("c", "2", "é"),
            ("c", "[", "х"),
        ] {
            assert_eq!(press(held, key, Some(text)), Pressed::Nothing, "{text}");
        }
        // AltGr+8 on a German keyboard is a `[`.
        assert_eq!(press("c", "[", None), one(KeyCode::Esc, M::NONE));
        let stop = one(KeyCode::Char('c'), M::CONTROL);
        assert_eq!(press("c", "c", Some("с")), stop, "a Cyrillic letter");
    }

    #[test]
    fn what_says_nothing_sends_nothing() {
        // A dead key waiting for its letter, by GPUI's name for the key.
        assert_eq!(press("", "`", None), Pressed::Nothing);
        assert_eq!(press("", "dead_acute", None), Pressed::Nothing);
        assert_eq!(press("p", "v", Some("v")), Pressed::Nothing);
        assert_eq!(press("", "f99", None), Pressed::Nothing);
        assert_eq!(press("", "find", None), Pressed::Nothing);
        assert_eq!(press("c", "ä", None), Pressed::Nothing);
        assert_eq!(press("", "a", Some("\x1b\u{9b}")), Pressed::Nothing);
        assert_eq!(typed("\x1b\u{9b}\r\n", M::NONE), Vec::new());
    }
}
