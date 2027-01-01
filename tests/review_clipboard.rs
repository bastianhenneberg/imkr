//! What a program in a pane gets onto the user's terminal as a copy is a
//! copy and nothing else (#2075), however the output is cut into reads.

use imkr::embed::clipboard::{Osc52Scanner, copied};

const PIECES: &[&[u8]] = &[
    b"\x1b]52;",
    b"\x1b]52;c;",
    b"\x1b]52;c;aGk=",
    b"\x1b]52;c;aGk=\x07",
    b"\x1b]52;cp;aG\r\nk=\x1b\\",
    b"\x1b]52;c;?\x07",
    b"\x1b]52;x;aGk=\x07",
    b"\x1b]52;c;aGk=;c;aGk=\x07",
    b"\x1b",
    b"\x1b\\",
    b"\x1b]",
    b"\x1b]5",
    b"\x1b]8;;file:///x\x07",
    b"\x1b[6n",
    b"\x07",
    b"\x9c",
    b"\x9d52;c;aGk=\x07",
    b"\x18",
    b"\x1a",
    b"\0",
    b"\x7f",
    b"\xff",
    b"aGk",
    b"=",
    b";",
    b"?",
    b"\r",
    b"\n",
    b" ",
    b"c",
    b"7",
];

/// One copy, by the rules of #2075 written down once more.
fn is_copy(sequence: &[u8]) -> bool {
    let body = sequence.strip_prefix(b"\x1b]52;");
    let Some(body) = body.and_then(|body| body.strip_suffix(b"\x07")) else {
        return false;
    };
    let mut parts = body.splitn(2, |b| *b == b';');
    let (Some(names), Some(data)) = (parts.next(), parts.next()) else {
        return false;
    };
    let base64 = |b: &u8| b.is_ascii_alphanumeric() || b"+/=".contains(b);
    names.iter().all(|b| b"cpqs01234567".contains(b)) && data.iter().all(base64)
}

#[test]
fn nothing_but_copies_is_passed_on_however_it_is_cut() {
    let mut state = 0x2075_u64;
    let mut below = |end: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        usize::try_from(state >> 33).unwrap() % end
    };
    let mut passed = 0;
    for round in 0..20_000 {
        let written: Vec<u8> = (0..below(14))
            .flat_map(|_| PIECES[below(PIECES.len())].to_vec())
            .collect();
        let whole = Osc52Scanner::default().feed(&written);
        let mut scanner = Osc52Scanner::default();
        let mut cut = Vec::new();
        let mut rest = &written[..];
        while !rest.is_empty() {
            let (now, later) = rest.split_at(1 + below(rest.len().min(6)));
            cut.extend(scanner.feed(now));
            rest = later;
        }
        assert_eq!(
            cut,
            whole,
            "round {round}: {:?}",
            written.escape_ascii().to_string()
        );
        for copy in &whole {
            assert!(
                is_copy(copy),
                "round {round}: {:?}",
                copy.escape_ascii().to_string()
            );
            let _ = copied(copy);
        }
        passed += whole.len();
    }
    assert!(passed > 5_000, "the test reaches the copies: {passed}");
}
