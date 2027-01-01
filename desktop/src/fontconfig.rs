//! Asks fontconfig through its program, `fc-match`.

use std::io::Read as _;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

/// It answers in a tenth of a second. On the first start after fonts were
/// installed it reads them all before, which takes some. Longer than this
/// something is wrong, such as a folder of fonts on a machine that is away.
const PATIENCE: Duration = Duration::from_secs(10);

/// What `command` prints, or `None` if it cannot or takes too long.
pub fn said(command: &mut Command) -> Option<Vec<u8>> {
    said_within(command, PATIENCE)
}

fn said_within(command: &mut Command, patience: Duration) -> Option<Vec<u8>> {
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
    if said.is_none() {
        let _ = child.kill();
    }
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
        assert!(began.elapsed() < Duration::from_secs(30));
        assert_eq!(said_within(&mut Command::new("/nonexistent"), long), None);
    }
}
