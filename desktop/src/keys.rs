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
    /// The clipboard goes in as a paste.
    Paste,
    /// Kept from the session: nothing it could know, or a copy. imkr copies
    /// what is marked by itself, and Ctrl+Shift+C must not end up there as
    /// Ctrl+C, which stops programs.
    Nothing,
}

pub fn pressed(stroke: &Keystroke) -> Pressed {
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
    let keys: Vec<KeyEvent> = stroke
        .key_char
        .iter()
        .flat_map(|text| text.chars())
        .filter(|c| !c.is_control())
        .map(|c| {
            // As a terminal says it: Shift belongs to capital letters, in
            // everything else it is part of the character.
            let mut modifiers = modifiers;
            modifiers.set(KeyModifiers::SHIFT, c.is_uppercase());
            KeyEvent::new(KeyCode::Char(c), modifiers)
        })
        .collect();
    if keys.is_empty() {
        Pressed::Nothing
    } else {
        Pressed::Keys(keys)
    }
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
    use super::{Pressed, pressed};
    use gpui_kit::{Keystroke, Modifiers};
    use imkr::embed::event::{KeyCode, KeyEvent, KeyModifiers as M};

    /// A key held with `held` (c, a, s, p) as GPUI on Linux reports it.
    fn press(held: &str, key: &str, text: Option<&str>) -> Pressed {
        pressed(&Keystroke {
            modifiers: Modifiers {
                control: held.contains('c'),
                alt: held.contains('a'),
                shift: held.contains('s'),
                platform: held.contains('p'),
                function: false,
            },
            key: key.into(),
            key_char: text.map(Into::into),
        })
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
            let got = press(held, key, text);
            assert_eq!(got, one(code, modifiers), "{held}-{key} {text:?}");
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
        // Composed text is text, whatever the input method makes of it.
        assert_eq!(press("", "a", Some("\x1b\u{9b}")), Pressed::Nothing);
    }
}
