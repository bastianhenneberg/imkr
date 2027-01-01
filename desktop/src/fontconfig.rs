//! Asks fontconfig through its program, `fc-match`.

use std::io::Read as _;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

/// How long it may take beside the window. It answers in a tenth of a second.
/// On the first start after fonts were installed it reads them all before,
/// which takes some. Longer than this something is wrong, such as a folder of
/// fonts on a machine that is away.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// How long it may take while there is no window yet. Reading 2400 fonts anew
/// took 3 seconds: given up before, the window would have another font.
pub const PATIENCE_AT_START: Duration = Duration::from_secs(5);

/// What `command` prints, or `None` if it cannot or takes longer than
/// `patience`. It is gone afterwards.
pub fn said_within(command: &mut Command, patience: Duration) -> Option<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let (tell, told) = channel();
    // Of its own, as nothing can interrupt the reading.
    thread::spawn(move || {
        let mut said = Vec::new();
        let _ = tell.send(out.read_to_end(&mut said).is_ok().then_some(said));
    });
    let said = told.recv_timeout(patience).ok().flatten();
    // Also when it said all: it may have closed its output and go on.
    let _ = child.kill();
    let _ = child.wait();
    said
}

#[cfg(test)]
mod tests {
    use super::said_within;
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn shell(script: &str, patience: Duration) -> Option<Vec<u8>> {
        said_within(Command::new("/bin/sh").args(["-c", script]), patience)
    }

    /// The window would have waited for its fonts for good.
    #[test]
    fn one_that_never_answers_is_given_up() {
        let long = Duration::from_secs(60);
        assert_eq!(shell("echo fonts", long).unwrap(), b"fonts\n");
        // More than fits into the pipe at once.
        let much = shell("head -c 300000 /dev/zero", long).unwrap();
        assert_eq!(much.len(), 300_000);

        let began = Instant::now();
        let never = shell("echo half; exec sleep 50", Duration::from_millis(300));
        assert_eq!(never, None);
        // It said all there is, and stays.
        let stays = shell("echo fonts; exec sleep 50 >&-", long).unwrap();
        assert_eq!(stays, b"fonts\n");
        assert!(began.elapsed() < Duration::from_secs(30));
        assert_eq!(said_within(&mut Command::new("/nonexistent"), long), None);
    }
}
