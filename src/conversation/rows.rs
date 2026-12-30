//! The lines of a transcript, from an offset on.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::FileExt;

/// The longest line read: of the ones that tell something, the longest
/// seen has 1.4 MB. A longer one is passed over.
const LONGEST: u64 = 8 * 1024 * 1024;

/// A whole line of a transcript.
#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    /// Where it begins and ends in the file, its line break included.
    pub start: u64,
    pub end: u64,
    pub bytes: &'a [u8],
}

/// Hands every whole line from offset `from` on to `each`, until that
/// returns `false`, and returns where it stopped: the end of the last whole
/// line. What the agent is still writing is left for the next time.
pub fn read(file: &File, from: u64, mut each: impl FnMut(Row<'_>) -> bool) -> std::io::Result<u64> {
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    reader.seek(SeekFrom::Start(from))?;
    let mut start = from;
    let mut line = Vec::new();
    loop {
        line.clear();
        let length = reader.by_ref().take(LONGEST).read_until(b'\n', &mut line)? as u64;
        if line.ends_with(b"\n") {
            let end = start + length;
            let bytes = &line[..line.len() - 1];
            let goes_on = each(Row { start, end, bytes });
            start = end;
            if !goes_on {
                return Ok(start);
            }
        } else if length == LONGEST {
            let Some(rest) = pass_over(&mut reader)? else {
                return Ok(start);
            };
            start += length + rest;
        } else {
            return Ok(start);
        }
    }
}

/// Reads on to the end of the line and returns how far that was, `None`
/// when it has no end yet.
fn pass_over(reader: &mut BufReader<&File>) -> std::io::Result<Option<u64>> {
    let mut passed = 0;
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let found = bytes.iter().position(|b| *b == b'\n');
        let used = found.map_or(bytes.len(), |at| at + 1);
        reader.consume(used);
        passed += used as u64;
        if found.is_some() {
            return Ok(Some(passed));
        }
    }
}

/// Where the first whole line at or after `offset` begins.
pub fn line_from(file: &File, offset: u64) -> std::io::Result<u64> {
    if offset == 0 {
        return Ok(0);
    }
    // One byte back: a line may begin exactly there.
    let mut reader = BufReader::new(file);
    reader.seek(SeekFrom::Start(offset - 1))?;
    let rest = pass_over(&mut reader)?;
    Ok(rest.map_or(file.metadata()?.len(), |rest| offset - 1 + rest))
}

/// Where the line that holds `offset` begins, one near its beginning.
pub fn line_at(file: &File, offset: u64) -> std::io::Result<u64> {
    let mut before = [0; 1024];
    let from = offset.saturating_sub(before.len() as u64);
    let length = usize::try_from(offset - from).unwrap_or(before.len());
    file.read_exact_at(&mut before[..length], from)?;
    let begin = before[..length].iter().rposition(|b| *b == b'\n');
    Ok(from + begin.map_or(0, |at| at as u64 + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, bytes: &[u8]) -> File {
        let dir = crate::testdir::root().join("conversation-rows");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), bytes).unwrap();
        File::open(dir.join(name)).unwrap()
    }

    fn lines(file: &File, from: u64) -> (Vec<String>, u64) {
        let mut found = Vec::new();
        let end = read(file, from, |row| {
            found.push(String::from_utf8_lossy(row.bytes).into_owned());
            true
        });
        (found, end.unwrap())
    }

    #[test]
    fn a_line_still_being_written_waits_for_its_end() {
        let file = file("partial", b"one\ntwo\nthr");
        assert_eq!(lines(&file, 0), (vec!["one".into(), "two".into()], 8));
    }

    #[test]
    fn a_line_too_long_is_passed_over() {
        let mut bytes = vec![b'x'; usize::try_from(LONGEST).unwrap() + 100];
        bytes.extend_from_slice(b"\nafter\n");
        let file = file("long", &bytes);
        assert_eq!(
            lines(&file, 0),
            (vec!["after".to_owned()], bytes.len() as u64)
        );
    }

    #[test]
    fn a_look_into_the_middle_begins_with_a_whole_line() {
        let file = file("middle", b"one\ntwo\nthree\n");
        let begins = |offset| line_from(&file, offset).unwrap();
        assert_eq!([begins(0), begins(1), begins(4), begins(5)], [0, 4, 4, 8]);
        assert_eq!(begins(12), 14, "nothing whole after that");
        let holds = |offset| line_at(&file, offset).unwrap();
        assert_eq!([holds(0), holds(2), holds(4), holds(9)], [0, 0, 4, 8]);
    }
}
