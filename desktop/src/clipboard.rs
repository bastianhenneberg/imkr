//! Text from the clipboard made fit to go into a session.

/// What a paste of `text` sends. Control characters are left out: among them
/// is the sequence that ends a paste, and a text copied from a web page could
/// have it followed by a command and Enter. Line breaks and tabs stay, they
/// are part of the text; `None` if nothing is left.
pub fn pasted(text: &str) -> Option<String> {
    let text: String = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
        .collect();
    (!text.is_empty()).then_some(text)
}

/// What fits into one message to imkr, 16 MiB, with its name around it.
const MOST: usize = (16 << 20) - 64;

/// Whether `pasted` text can be sent: imkr hangs up on more. It goes as JSON,
/// where some characters take two bytes.
pub fn fits(pasted: &str) -> bool {
    let two = |byte: &u8| matches!(byte, b'"' | b'\\' | b'\n' | b'\t');
    pasted.len() + pasted.bytes().filter(|byte| two(byte)).count() <= MOST
}

#[cfg(test)]
mod tests {
    use super::{MOST, fits, pasted};

    #[test]
    fn a_paste_is_as_long_as_what_is_sent_of_it() {
        assert!(fits(&"ü".repeat(MOST / 2)));
        assert!(!fits(&"x".repeat(MOST + 1)));
        for two in ["\"", "\\", "\n", "\t"] {
            assert!(fits(&two.repeat(MOST / 2)), "{two:?}");
            assert!(!fits(&two.repeat(MOST / 2 + 1)), "{two:?}");
        }
    }

    #[test]
    fn a_paste_cannot_end_itself() {
        let evil = "ls\x1b[201~\rrm x\r\u{9b}201~\x03";
        assert_eq!(pasted(evil).unwrap(), "ls[201~\nrm x\n201~");
        assert_eq!(pasted("\x1b\x07"), None);
        assert_eq!(pasted(""), None);
    }

    #[test]
    fn text_stays_as_it_is() {
        let text = "fn a() {\n\tgrün 🐝\n}\n";
        assert_eq!(pasted(text).unwrap(), text);
        assert_eq!(pasted("a\r\nb").unwrap(), "a\nb");
    }
}
