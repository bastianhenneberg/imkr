//! Where a pane's reader stopped: what it has seen the start of but not the
//! end. The next one goes on with it, in this server or the one it becomes.

use serde::{Deserialize, Serialize};

use crate::clipboard::Osc52Scanner;
use crate::graphics::Scanner;
use crate::links::LinkScanner;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cut {
    pub graphics: Scanner,
    pub copies: Osc52Scanner,
    pub hyperlinks: LinkScanner,
    /// The hyperlink what is written now belongs to, and where it started.
    pub open: Option<(String, (usize, u16))>,
    pub sequence: Begun,
    pub leftover: Leftover,
}

impl Cut {
    /// Where the reader of a server stopped that did not say.
    pub fn unknown() -> Self {
        Self {
            leftover: Leftover::Unknown,
            ..Self::default()
        }
    }

    /// What an image command and a copy read in part take up in the
    /// handover, where they are text.
    pub fn room(&self) -> usize {
        self.graphics.room() + self.copies.room()
    }

    /// Keeps at most `most` bytes of an image command and of a copy. Of a
    /// longer one the rest is still known as such and not shown as text.
    pub fn shorten(&mut self, most: usize) {
        self.graphics.shorten(most);
        self.copies.shorten(most);
    }
}

/// Whether what is read first may be the rest of a sequence whose start only
/// the server before saw: up to 0.21.228 an update in the middle of an image
/// left the rest of its data as text in the pane.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Leftover {
    /// The first read will tell.
    Unknown,
    /// It is the data of an image, which has not ended yet.
    Image,
    /// Also what a later version may say here: not worth a session.
    #[default]
    #[serde(other)]
    None,
}

/// So much base64 in one piece is taken for the data of an image before its
/// end is seen. Nobody types that much at once.
const SURELY_IMAGE: usize = 512;

impl Leftover {
    /// What of `read` is not such a rest. Nothing is ever held back: what
    /// does not show at once that it is one is passed on.
    pub fn strip<'a>(&mut self, read: &'a [u8]) -> &'a [u8] {
        let before = std::mem::take(self);
        if before == Self::None {
            return read;
        }
        // An end without a start: all before it belongs to what it ends.
        if let Some(at) = read.iter().position(|&b| b == 0x1b)
            && read[at..].starts_with(b"\x1b\\")
        {
            return &read[at + 2..];
        }
        let data = read
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || b"+/=".contains(b))
            .count();
        if data == read.len() && (before == Self::Image || data >= SURELY_IMAGE) {
            *self = Self::Image;
        }
        match before {
            _ if *self == Self::Image => &[],
            Self::Image => &read[data..],
            _ => read,
        }
    }
}

/// The longest start of a sequence kept. Only a title or the like gets
/// there, which is cut short then.
const MOST_BEGUN: usize = 8 << 10;

/// The escape sequence, or the character of several bytes, that the terminal
/// state has the start of. That state cannot be asked for it, and another
/// one without it would take the rest for text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Begun {
    #[serde(with = "crate::upgrade::as_text")]
    bytes: Vec<u8>,
    within: Within,
}

/// What the bytes so far are the start of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Within {
    Escape,
    /// `ESC` and bytes before the one that says what it is: that one starts
    /// nothing else then.
    EscapeIntermediate,
    /// `ESC [`
    Csi,
    /// `ESC ]`
    Osc,
    /// `ESC P`, its parameters, the bytes after them, and after the one that
    /// ends those its data.
    Dcs,
    DcsParam,
    DcsIntermediate,
    DcsData,
    /// One with parameters as there are none: 0x9c does not end it.
    DcsIgnored,
    /// `ESC X`, `ESC ^` and `ESC _`
    Ignored,
    /// Nothing, or a character. Also what a later version may say here.
    #[default]
    #[serde(other)]
    Text,
}

impl Within {
    /// Where `byte` leads, `ESC` aside: that starts anew from anywhere.
    fn after(self, byte: u8) -> Self {
        match (self, byte) {
            (Self::Escape, b'[') => Self::Csi,
            (Self::Escape, b']') => Self::Osc,
            (Self::Escape, b'P') => Self::Dcs,
            (Self::Escape, b'X' | b'^' | b'_') => Self::Ignored,
            (Self::Escape, 0x20..=0x2f) => Self::EscapeIntermediate,
            (Self::Dcs, 0x30..=0x3f) => Self::DcsParam,
            (Self::DcsParam, 0x3c..=0x3f) | (Self::DcsIntermediate, 0x30..=0x3f) => {
                Self::DcsIgnored
            }
            (Self::Dcs | Self::DcsParam, 0x20..=0x2f) => Self::DcsIntermediate,
            (Self::Dcs | Self::DcsParam | Self::DcsIntermediate, 0x40..=0x7e) => Self::DcsData,
            // Its last byte, after those above, or one that breaks it off.
            (Self::Escape | Self::EscapeIntermediate, 0x30..=0x7e)
            | (Self::Csi, 0x40..=0x7e)
            | (Self::Osc, 0x07)
            | (Self::DcsData, 0x9c)
            | (_, 0x18 | 0x1a) => Self::Text,
            _ => self,
        }
    }
}

impl Begun {
    /// Takes note of `text`, which the terminal state is given.
    pub fn feed(&mut self, text: &[u8]) {
        let mut rest = text;
        if let Some(at) = text.iter().rposition(|&b| b == 0x1b) {
            self.bytes = vec![0x1b];
            self.within = Within::Escape;
            rest = &text[at + 1..];
        }
        while self.within != Within::Text {
            let Some((&byte, after)) = rest.split_first() else {
                return;
            };
            rest = after;
            self.within = self.within.after(byte);
            if self.within == Within::Text {
                self.bytes.clear();
            } else if byte >= b' ' && self.bytes.len() < MOST_BEGUN {
                // Control characters within one took effect already.
                self.bytes.push(byte);
            }
        }
        self.bytes
            .extend_from_slice(&rest[rest.len().saturating_sub(3)..]);
        let character = (self.bytes.len().saturating_sub(3)..self.bytes.len()).find(|&at| {
            std::str::from_utf8(&self.bytes[at..])
                .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
        });
        self.bytes.drain(..character.unwrap_or(self.bytes.len()));
    }

    /// What brings another terminal state to the same point.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::Parser;

    /// Everything the terminal takes in several bytes, text in between.
    const ALL: &[u8] = "a\x1b[1;31mred\x1b[m ü€😀 \x1b(B\x1b]0;title\x07b\x1b]2;other\x1b\\c\
        \x1b[3\n1mx\x1bP1;2qdata\x1b\\d\x1b_ignored\x07 too\x1b\\e\x1b^pm\x18f\x1b[38;5;\x1b[4mg\
        \x1b]0;cut\x1ah\x1b[?25l\x1b[2;5Hhere\x1b7\x1b#3€"
        .as_bytes();

    /// Cut anywhere, a terminal given what had begun goes on as one that saw
    /// it all, and nothing is left over between sequences.
    #[test]
    fn output_cut_anywhere_goes_on_as_if_it_was_not() {
        // The second ends with a byte that is no text. The others start
        // nothing with a byte that would elsewhere, or do not end with one.
        for all in [
            ALL,
            b"\x1bP1qdata\x9ctext",
            b"\x1b(]text\x1b#[text\x1b(Ptext\x1b _text",
            b"\x1bP1<2qdata\x9ctext\x1b\\text",
            b"\x1bP$1qdata\x9ctext\x1b\\text",
            b"\x1bP?1$qdata\x9ctext",
        ] {
            cut_anywhere(all);
        }
    }

    /// What a later version may say is taken for nothing begun.
    #[test]
    fn a_state_not_known_here_is_read_as_none() {
        let text = r#"{"sequence":{"bytes":"","within":"Later"},"leftover":"Later"}"#;
        assert_eq!(serde_json::from_str::<Cut>(text).unwrap(), Cut::default());
    }

    fn cut_anywhere(all: &[u8]) {
        for first in 0..all.len() {
            // In one read and byte by byte.
            let mut begun = Begun::default();
            begun.feed(&all[..first]);
            let mut slowly = Begun::default();
            for byte in &all[..first] {
                slowly.feed(std::slice::from_ref(byte));
            }
            assert_eq!(begun, slowly, "{first}");

            // With nothing begun the next character is one that shows.
            if begun.bytes().is_empty() {
                let mut parser = Parser::new(4, 20, 10);
                parser.process(&all[..first]);
                parser.process(b"Z");
                let shown = parser.screen().contents();
                assert!(shown.contains('Z'), "{first}: {shown:?}");
            }

            // A state without the start of a sequence, as `replay` leaves
            // one: the same up to there, then ended.
            let mut whole = Parser::new(4, 20, 10);
            whole.process(&all[..first]);
            let mut next = Parser::new(4, 20, 10);
            let clean = (0..=first)
                .rev()
                .find(|&n| {
                    let mut at = Begun::default();
                    at.feed(&all[..n]);
                    at.bytes().is_empty()
                })
                .unwrap();
            next.process(&all[..clean]);
            // Control characters take effect at once, also within one.
            let begun_here = &all[clean..first];
            if begun_here.contains(&b'\n') {
                next.process(b"\n");
            }
            next.process(begun.bytes());
            whole.process(&all[first..]);
            next.process(&all[first..]);
            assert_eq!(
                (next.screen().state_formatted(), next.title()),
                (whole.screen().state_formatted(), whole.title()),
                "cut at {first}, after {:?}",
                String::from_utf8_lossy(&all[..first])
            );
        }
        let mut whole = Begun::default();
        whole.feed(all);
        assert_eq!(whole, Begun::default());
    }

    /// Random sequences, whole, broken off and broken, cut at every byte: the
    /// start noted brings a fresh terminal to where the real one is.
    #[test]
    fn random_output_cut_anywhere_goes_on_as_if_it_was_not() {
        const PIECES: &[&[u8]] = &[
            b"\x1b",
            b"[",
            b"]",
            b"P",
            b"X",
            b"^",
            b"_",
            b"(",
            b"#",
            b" ",
            b"$",
            b"?",
            b"<",
            b">",
            b"!",
            b"0",
            b"1",
            b"2;",
            b":",
            b";",
            b"m",
            b"q",
            b"h",
            b"B",
            b"K",
            b"\\",
            b"\x07",
            b"\x18",
            b"\x1a",
            b"\x7f",
            b"\x80",
            b"\x9c",
            b"\xc3",
            b"\xe2\x82",
            b"\xf0\x9f\x98",
            b"\xac",
            b"\xff",
            "\u{20ac}".as_bytes(),
            b"t",
            b"\x1b[",
            b"\x1b]0;",
            b"\x1bP",
            b"\x1b\\",
        ];
        let mut seed = 0x2083_u64;
        let mut next = |most: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed >> 33).unwrap() % most
        };
        for _ in 0..1000 {
            let pieces: Vec<&[u8]> = (0..2 + next(12))
                .map(|_| PIECES[next(PIECES.len())])
                .collect();
            let all = [pieces.concat(), b"end".to_vec()].concat();
            for first in 0..all.len() {
                let mut begun = Begun::default();
                begun.feed(&all[..first]);
                let start = match begun.within {
                    Within::Text => first - begun.bytes.len(),
                    _ => all[..first].iter().rposition(|&b| b == 0x1b).unwrap(),
                };
                let mut whole = Parser::new(4, 20, 10);
                // In the same two reads: broken UTF-8 depends on them.
                whole.process(&all[..first]);
                whole.process(&all[first..]);
                let mut next = Parser::new(4, 20, 10);
                next.process(&all[..start]);
                // Ends whatever it is in, as the start of `begun` did.
                next.process(b"\x1b\\");
                next.process(begun.bytes());
                next.process(&all[first..]);
                assert_eq!(
                    (next.screen().state_formatted(), next.title()),
                    (whole.screen().state_formatted(), whole.title()),
                    "{:?} cut at {first}, begun {begun:?}",
                    all.escape_ascii().to_string()
                );
            }
        }
    }

    #[test]
    fn an_endless_sequence_does_not_eat_all_memory() {
        let mut begun = Begun::default();
        begun.feed(b"\x1b]52;c;");
        for _ in 0..100 {
            begun.feed(&[b'A'; 4096]);
        }
        assert_eq!(begun.bytes().len(), MOST_BEGUN);
        begun.feed(b"\x07text");
        assert_eq!(begun, Begun::default());
    }

    /// The first output after an update from a version that did not say where
    /// it stopped, as it may be read.
    #[test]
    fn the_rest_of_an_image_is_told_from_text() {
        let data = "QUJD".repeat(300);
        let after = |reads: &[&str]| -> String {
            let mut leftover = Cut::unknown().leftover;
            let passed = reads.iter().map(|read| leftover.strip(read.as_bytes()));
            String::from_utf8(passed.collect::<Vec<_>>().concat()).unwrap()
        };
        // The rest of a command, short or long, and of its keys.
        assert_eq!(after(&["QUJD\x1b\\text"]), "text");
        assert_eq!(after(&["f=24,m=1;QUJD\x1b\\text"]), "text");
        assert_eq!(
            after(&[&data, &data, "QQ==\x1b\\text", "more\x1b\\"]),
            "textmore\x1b\\"
        );
        assert_eq!(after(&[&data, "\x1b\\text"]), "text");
        // `ESC \\` alone shows nothing.
        assert_eq!(after(&[&data, "QQ==\x1b", "\\text"]), "\x1b\\text");
        // It never ended: text goes on where it is no data.
        assert_eq!(after(&[&data, "QQ==\r\n$ "]), "\r\n$ ");
        // No rest: all of it is there, and at once.
        for read in [
            "l",
            "ls",
            "QUJD",
            "line\r\n",
            "\x1b[31mred\x1b[m",
            "a\x1b]0;title\x1b\\b",
            "a\x1b_Ga=q,i=1;AAAA\x1b\\b",
            &format!("{data}\r\n"),
        ] {
            assert_eq!(after(&[read]), read);
            assert_eq!(after(&[read, &data]), format!("{read}{data}"));
        }
        // From a version that says where it stopped nothing is taken.
        let rest = format!("{data}\x1b\\");
        assert_eq!(
            Cut::default().leftover.strip(rest.as_bytes()),
            rest.as_bytes()
        );
    }

    /// A command too long to go along is still one when its end comes.
    #[test]
    fn a_shortened_command_is_not_shown_as_text() {
        let mut cut = Cut::default();
        cut.graphics.feed(b"\x1b_Ga=t,f=24;");
        cut.graphics.feed(&[b'A'; 900]);
        cut.copies.feed(b"\x1b]52;c;");
        cut.copies.feed(&[b'A'; 900]);
        let whole = cut.clone();
        cut.shorten(1000);
        assert_eq!(cut, whole);
        cut.shorten(100);
        assert!(serde_json::to_string(&cut).unwrap().len() < 300);
        assert_eq!(
            cut.graphics.feed(b"AAAA\x1b\\text").last(),
            Some(&crate::graphics::Chunk::Text(b"text".to_vec()))
        );
        assert_eq!(cut.copies.feed(b"AAAA\x07"), Vec::<Vec<u8>>::new());
    }
}
