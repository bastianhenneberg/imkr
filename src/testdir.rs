//! Where unit tests put their files: one directory per test process,
//! `$TMPDIR/imkr-test-PID`, and the test worlds inside it.
//!
//! Each test used to make `$TMPDIR/imkr-NAME-PID` and removed it at its
//! end, if it got there: a failed assertion, a counter-proof or a killed
//! run left it behind. By 13.12.2026 there were 5046 of them in `/tmp`, a
//! tmpfs, 2.7 GB of memory, most of it swapped out. Now the directory goes
//! when the test process exits — the harness exits normally after failed
//! tests as well — and the directories of test processes that were killed
//! go when the next test process makes its own.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const PREFIX: &str = "imkr-test-";

static ROOT: OnceLock<PathBuf> = OnceLock::new();

/// This test process's directory, made on first use. Test worlds go in
/// it: `testdir::root().join(...)`.
pub fn root() -> PathBuf {
    ROOT.get_or_init(|| {
        let tmp = std::env::temp_dir();
        sweep(&tmp);
        let dir = tmp.join(format!("{PREFIX}{}", std::process::id()));
        std::fs::create_dir_all(&dir)
            .unwrap_or_else(|e| panic!("cannot create {}: {e}", dir.display()));
        // SAFETY: `remove_own` is an `extern "C" fn()` that never unwinds
        // (it ignores every error), as `atexit` requires.
        unsafe { libc::atexit(remove_own) };
        dir
    })
    .clone()
}

extern "C" fn remove_own() {
    if let Some(dir) = ROOT.get() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Removes the directories in `tmp` of test processes that no longer run.
fn sweep(tmp: &Path) {
    let Ok(entries) = std::fs::read_dir(tmp) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|name| name.strip_prefix(PREFIX))
            .and_then(|pid| pid.parse::<libc::pid_t>().ok());
        if pid.is_some_and(|pid| pid > 0 && !runs(pid)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether a process `pid` exists: signal 0 checks without sending. Another
/// user's process answers EPERM, and exists.
fn runs(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 sends nothing; kill only checks the process.
    let sent = unsafe { libc::kill(pid, 0) };
    sent == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A process id that ran and has ended: a child that was waited for.
    fn ended_pid() -> u32 {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    #[test]
    fn a_killed_test_process_leaves_nothing_for_the_next_one() {
        let tmp = root().join("sweep");
        std::fs::create_dir_all(&tmp).unwrap();
        let gone = tmp.join(format!("{PREFIX}{}", ended_pid()));
        let running = tmp.join(format!("{PREFIX}{}", std::process::id()));
        let other = tmp.join("imkr-test-notapid");
        for dir in [&gone, &running, &other] {
            std::fs::create_dir_all(dir.join("world")).unwrap();
        }
        sweep(&tmp);
        assert!(!gone.exists(), "the ended process's directory stayed");
        assert!(running.exists(), "a running process's directory went");
        assert!(other.exists(), "a directory that names no process went");
    }

    /// Run by `a_failed_test_leaves_nothing_behind` in a process of its own.
    #[test]
    #[ignore = "run by a_failed_test_leaves_nothing_behind"]
    fn fails_with_a_world() {
        let world = root().join("world");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("file"), "x").unwrap();
        println!("root={}", root().display());
        panic!("failed on purpose");
    }

    #[test]
    fn a_failed_test_leaves_nothing_behind() {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "testdir::tests::fails_with_a_world"])
            .args(["--ignored", "--nocapture"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success(), "the test did not fail: {said}");
        let dir = said
            .lines()
            // With one test thread (one CPU) the harness prints the test's
            // name first, on the same line.
            .find_map(|line| line.split_once("root=").map(|(_, dir)| dir))
            .unwrap_or_else(|| panic!("no root said: {said}"));
        assert_ne!(
            Path::new(dir),
            root(),
            "the child used this process's directory"
        );
        assert!(!Path::new(dir).exists(), "{dir} outlived its failed test");
    }
}
