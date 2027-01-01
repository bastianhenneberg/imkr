//! Copies text to the system clipboard of the client's terminal with OSC 52.
//! This works over SSH too, and without any clipboard tool on the server.

use serde::{Deserialize, Serialize};

/// The escape sequence that asks the terminal to put `text` into the
/// clipboard.
pub fn osc52(text: &str) -> Vec<u8> {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes())).into_bytes()
}

pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 back to bytes; `None` for anything else.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut bits = 0u32;
    let mut count = 0;
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count).to_le_bytes()[0]);
        }
    }
    Some(out)
}

/// An image in this machine's clipboard, with its file ending (`png` …),
/// read with `wl-paste` under Wayland, else `xclip`. `None` when the
/// clipboard holds no image or no tool answers within two seconds.
pub fn local_image() -> Option<(Vec<u8>, &'static str)> {
    const KINDS: [(&str, &str); 4] = [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/webp", "webp"),
        ("image/gif", "gif"),
    ];
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    let types = if wayland {
        run_for(&["wl-paste", "--list-types"])?
    } else if x11 {
        run_for(&["xclip", "-selection", "clipboard", "-t", "TARGETS", "-o"])?
    } else {
        return None;
    };
    let types = String::from_utf8_lossy(&types);
    let (kind, ending) = KINDS
        .iter()
        .find(|(kind, _)| types.lines().any(|l| l.trim() == *kind))?;
    let bytes = if wayland {
        run_for(&["wl-paste", "--no-newline", "--type", kind])?
    } else {
        run_for(&["xclip", "-selection", "clipboard", "-t", kind, "-o"])?
    };
    (!bytes.is_empty()).then_some((bytes, *ending))
}

/// Runs `argv` and returns what it printed, if it succeeds within two
/// seconds: a clipboard tool must not hold up the keyboard.
fn run_for(argv: &[&str]) -> Option<Vec<u8>> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut out);
        let _ = tx.send(out);
    });
    if let Ok(out) = rx.recv_timeout(std::time::Duration::from_secs(2)) {
        let status = child.wait().ok()?;
        status.success().then_some(out)
    } else {
        let _ = child.kill();
        let _ = child.wait();
        None
    }
}

/// Picks the OSC 52 sequences, "put this into the clipboard", out of a
/// program's output, so they reach the client's terminal: a pane shows the
/// program through imkr, which would swallow them otherwise. That is what
/// copying in an imkr on another machine, reached by ssh in a pane, or in
/// nvim relies on. Sequences may span reads.
///
/// They go to the user's terminal past every other filter, so nothing but
/// what copies text may be in one: an escape in it is a command there, e.g.
/// one that opens a file (#2075).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Osc52Scanner {
    /// The sequence being read, `ESC ] 52 ;` included.
    #[serde(with = "crate::upgrade::as_text_if_any")]
    current: Option<Vec<u8>>,
    /// The end of the last read, if it could be the start of one.
    #[serde(with = "crate::upgrade::as_text")]
    tail: Vec<u8>,
}

const START: &[u8] = b"\x1b]52;";
/// Large copies are fine, endless ones are not.
const MAX_SEQUENCE: usize = 8 * 1024 * 1024;

impl Osc52Scanner {
    /// The complete sequences in `bytes` and what came before, each ended
    /// with BEL. Requests to read the clipboard (`?`) are left out: a
    /// program in a pane does not get to see what the user copied.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut data = std::mem::take(&mut self.tail);
        data.extend_from_slice(bytes);
        let mut found = Vec::new();
        let mut i = 0;
        while i < data.len() {
            if let Some(current) = &mut self.current {
                let rest = &data[i..];
                // Ended by BEL or by ST, `ESC \`. Any other escape breaks it
                // off and may start the next one.
                let end = rest
                    .iter()
                    .enumerate()
                    .find_map(|(j, &b)| match (b, rest.get(j + 1)) {
                        (0x07, _) => Some((j, 1)),
                        (0x1b, Some(b'\\')) => Some((j, 2)),
                        (0x1b, Some(_)) => Some((j, 0)),
                        _ => None,
                    });
                if let Some((j, len)) = end {
                    current.extend_from_slice(&rest[..j]);
                    let mut sequence = std::mem::take(current);
                    self.current = None;
                    // `base64` breaks its lines. Terminals skip that.
                    sequence.retain(|b| !matches!(b, b'\r' | b'\n'));
                    if len > 0 && keep(&sequence) {
                        sequence.push(0x07);
                        found.push(sequence);
                    }
                    i += j + len;
                } else {
                    // A lone ESC at the end may start ST.
                    let cut = if rest.ends_with(b"\x1b") {
                        rest.len() - 1
                    } else {
                        rest.len()
                    };
                    current.extend_from_slice(&rest[..cut]);
                    self.tail = rest[cut..].to_vec();
                    if current.len() > MAX_SEQUENCE {
                        self.current = None;
                    }
                    break;
                }
                continue;
            }
            if let Some(at) = find(&data[i..], START) {
                self.current = Some(START.to_vec());
                i += at + START.len();
            } else {
                // Hold back an end that may be the start of one.
                let rest = &data[i..];
                let keep = (1..START.len())
                    .rev()
                    .find(|&n| rest.ends_with(&START[..n]))
                    .unwrap_or(0);
                self.tail = rest[rest.len() - keep..].to_vec();
                break;
            }
        }
        found
    }

    /// What the copy read in part takes up in the handover.
    pub fn room(&self) -> usize {
        self.current
            .as_deref()
            .map_or(0, crate::upgrade::as_text::room)
    }

    /// Forgets a copy of more than `most` bytes so far.
    pub fn shorten(&mut self, most: usize) {
        self.current.take_if(|current| current.len() > most);
    }
}

/// The text a sequence of `Osc52Scanner` puts on the clipboard; `None` when
/// it holds none.
pub fn copied(sequence: &[u8]) -> Option<String> {
    let body = sequence.strip_prefix(START)?.strip_suffix(b"\x07")?;
    let at = body.iter().position(|&b| b == b';')?;
    let text = unbase64(std::str::from_utf8(&body[at + 1..]).ok()?)?;
    String::from_utf8(text).ok()
}

/// Whether a sequence sets the clipboard, and does nothing else: the names
/// of the selections to set, `;` and base64. `?` would ask for it.
fn keep(sequence: &[u8]) -> bool {
    let body = &sequence[START.len()..];
    let Some(at) = body.iter().position(|&b| b == b';') else {
        return false;
    };
    let (selections, data) = (&body[..at], &body[at + 1..]);
    selections.iter().all(|b| b"cpqs01234567".contains(b))
        && data
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Base64 for other modules' tests.
#[cfg(test)]
pub fn base64_for_tests(bytes: &[u8]) -> String {
    base64(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_from_programs_get_through_whole() {
        let mut scanner = Osc52Scanner::default();
        let found = scanner.feed(b"text\x1b]52;c;aGFsbG8=\x07more");
        assert_eq!(found, vec![b"\x1b]52;c;aGFsbG8=\x07".to_vec()]);
        // Ended by ST, and split across reads, the start included.
        let got = scanner.feed(b"x\x1b]5");
        assert!(got.is_empty(), "{got:?}");
        let got = scanner.feed(b"2;c;d2Vs");
        assert!(got.is_empty(), "{got:?}");
        let got = scanner.feed(b"dA==\x1b");
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(
            scanner.feed(b"\\ rest"),
            vec![b"\x1b]52;c;d2VsdA==\x07".to_vec()]
        );
    }

    /// It goes to the user's terminal as it is, past every other filter: an
    /// escape in it is a command there, as one that opens a file (#2075).
    #[test]
    fn nothing_but_clipboard_data_is_passed_on() {
        let image = "\x1b_Ga=T,t=t,f=100,i=7,q=2;L2V0Yy9wYXNzd2Q=";
        for body in [
            &format!("c;{image}\x1b]0;"),
            &format!("c;{image}\x1b\\"),
            &format!("c;QUJD{image}"),
            &format!("{image};QUJD"),
            "c;\x1b]52;c;?",
            "\x1b[2J;QUJD",
            "c;QUJD\x1b[2J",
            "c;QUJD\t",
            "c;\x1b\n[2J",
            "c;QUJD\n\x1b\r_Ga=d",
            "c;QUJD\u{9b}2J",
            "c;QU?D",
            "?;QUJD",
            "x;QUJD",
            "QUJD",
        ] {
            for end in ["\x07", "\x1b\\"] {
                let sequence = format!("\x1b]52;{body}{end}");
                let none = Vec::<Vec<u8>>::new();
                assert_eq!(
                    Osc52Scanner::default().feed(sequence.as_bytes()),
                    none,
                    "{sequence:?}"
                );
                // The same read byte by byte.
                let mut scanner = Osc52Scanner::default();
                let slowly = sequence.bytes().flat_map(|b| scanner.feed(&[b]));
                assert_eq!(slowly.collect::<Vec<_>>(), none, "{sequence:?}");
            }
        }
    }

    /// One that is broken off takes the next with it no longer than that.
    #[test]
    fn a_copy_after_a_broken_one_gets_through() {
        let whole = b"\x1b]52;c;QUJD\x07".to_vec();
        for before in ["\x1b]52;c;QQ==", "\x1b]52;c;\x1b[2J", "\x1b]52;?\x07"] {
            let sent = [before.as_bytes(), &whole].concat();
            assert_eq!(
                Osc52Scanner::default().feed(&sent),
                std::slice::from_ref(&whole),
                "{before:?}"
            );
        }
        // Every selection there is, several at once, none, and no text.
        for copy in ["cpqs01234567;QUJD+/==", ";QUJD", "c;"] {
            let copy = format!("\x1b]52;{copy}\x07").into_bytes();
            assert_eq!(Osc52Scanner::default().feed(&copy), [copy]);
        }
    }

    /// `base64` breaks its lines, and a pty ends them with CR LF.
    #[test]
    fn a_copy_in_lines_is_passed_on() {
        let copied = Osc52Scanner::default().feed(b"\x1b]52;c;QUJD\r\nRUZH\r\n\x07");
        assert_eq!(copied, [b"\x1b]52;c;QUJDRUZH\x07".to_vec()]);
    }

    #[test]
    fn asking_for_the_clipboard_is_not_passed_on() {
        let mut scanner = Osc52Scanner::default();
        let got = scanner.feed(b"\x1b]52;c;?\x07");
        assert!(got.is_empty(), "{got:?}");
        let got = scanner.feed(b"\x1b]52;?\x07");
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn a_copy_is_the_text_it_was() {
        for text in ["hi", "two\nlines", "grün 🐝", ""] {
            assert_eq!(copied(&osc52(text)).as_deref(), Some(text));
        }
        // No text, not base64, not ended, not a copy at all.
        for other in [
            &b"\x1b]52;c;/w==\x07"[..],
            b"\x1b]52;c;a$b\x07",
            b"\x1b]52;c;aGk=",
            b"\x1b]52;aGk=\x07",
            b"\x1b]0;aGk=\x07",
        ] {
            assert_eq!(copied(other), None, "{other:?}");
        }
    }

    #[test]
    fn base64_matches_the_rfc_examples() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), encoded, "{plain}");
        }
    }

    #[test]
    fn osc52_wraps_the_text() {
        assert_eq!(osc52("hi"), b"\x1b]52;c;aGk=\x07");
    }

    #[test]
    fn base64_goes_both_ways() {
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"\x89PNG\r\n\x1a\n\x00\xff"] {
            assert_eq!(unbase64(&base64(bytes)).unwrap(), bytes);
        }
        assert!(unbase64("a$b").is_none());
    }
}
