//! What the operating system is asked about other processes and itself, in
//! one place: Linux reads `/proc`, macOS asks libproc and sysctl. Everything
//! else in imkr calls these and never names a system.
//!
//! Each function answers for processes of the same user; for others the
//! system may refuse, and the answer is then empty, as it is for a process
//! that ended meanwhile.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

/// Makes `cmd` start detached from whoever started it: in a session of its
/// own, without the caller's terminal or process group, so a hangup or a
/// Ctrl-C there does not reach it.
pub fn detach(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe, and nothing else runs between
    // fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// The process group `pid` is in.
pub fn group(pid: u32) -> Option<u32> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: getpgid only looks at the process.
    u32::try_from(unsafe { libc::getpgid(pid) }).ok()
}

/// Whether `a` and `b` name the same file, links followed: a session's
/// socket under its name and under an old name that links to it. Paths
/// that do not exist are the same only when they are equal.
pub fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => a == b,
    }
}

/// Whether `path` belongs to the user this process runs as: not so for the
/// HOME that `sudo` may leave as it was.
pub fn owned_by_us(path: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let us = unsafe { libc::geteuid() };
    std::fs::metadata(path).is_ok_and(|meta| meta.uid() == us)
}

/// Makes the file `path`, which must not exist yet, as a program: this
/// account alone may read, write and run it.
pub fn new_program(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(path)
}

/// Lets every account run the program at `path`, and only this one change it.
pub fn runnable_by_all(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// Runs `cmd` in place of this process: the same process id, session and
/// inherited files (a log on stderr stays the log). Returns only if that
/// failed.
pub fn restart_as(cmd: &mut std::process::Command) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    cmd.exec()
}

/// Opens the lock file at `path`, made with its folder if missing, and
/// holds it locked until the file returned is dropped: for one process of
/// this machine at a time. With `wait` it waits for another holder; without,
/// it is `None` while one holds it. std's lock: `flock` on Unix, as before,
/// and `LockFileEx` on Windows.
pub fn lock_file(path: &std::path::Path, wait: bool) -> std::io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)?;
    if wait {
        file.lock()?;
        return Ok(Some(file));
    }
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Whether two file names mean the same file here: on macOS the spelling of
/// its letters usually does not count.
pub fn same_file_name(one: &str, other: &str) -> bool {
    if cfg!(target_os = "macos") {
        one.eq_ignore_ascii_case(other)
    } else {
        one == other
    }
}

/// Makes the folder `dir` with its parents if missing, for this account
/// alone (0700 on Unix), and takes it back to that if it was open to
/// others.
pub fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    if std::fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Makes a command that prints end the way other tools do once whoever
/// reads its output has gone (`imkr ls | head`): killed by SIGPIPE, without
/// a word. Only then: a pipe to a program it started that closes early
/// (ssh to a machine out of reach, before it read the message) is no more
/// than a failed write, which the command answers itself. Rust ignores
/// SIGPIPE; the default action would end the command on either pipe.
pub fn end_when_stdout_closes() {
    extern "C" fn on_sigpipe(_: libc::c_int) {
        let mut out = libc::pollfd {
            fd: libc::STDOUT_FILENO,
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: poll, signal and raise are async-signal-safe; `out` lives
        // on this handler's stack for the call. A pipe or socket nobody
        // reads any more polls as an error or a hangup. Raised again with
        // the default action, the signal (blocked while its handler runs)
        // ends the process as soon as the handler returns.
        unsafe {
            if libc::poll(&raw mut out, 1, 0) == 1
                && out.revents & (libc::POLLERR | libc::POLLHUP) != 0
            {
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                libc::raise(libc::SIGPIPE);
            }
        }
    }
    // SAFETY: the handler only makes async-signal-safe calls; installing
    // it changes no memory of this process.
    unsafe {
        libc::signal(
            libc::SIGPIPE,
            on_sigpipe as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
    }
}

/// How the terminal behind `fd` (a pty's master, as its program set the
/// slave) reads input now: (line by line, echoing what is typed). `None`
/// when it cannot be asked.
pub fn tty_mode(fd: std::os::fd::RawFd) -> Option<(bool, bool)> {
    // SAFETY: termios is plain data, zeroed is a valid value for it, and
    // tcgetattr only writes into it.
    let mut termios: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is a descriptor the caller holds open; `termios` lives
    // for the call.
    if unsafe { libc::tcgetattr(fd, &raw mut termios) } != 0 {
        return None;
    }
    Some((
        termios.c_lflag & libc::ICANON != 0,
        termios.c_lflag & libc::ECHO != 0,
    ))
}

/// Bytes typed into the pty behind `master` that its program has not read
/// yet, the kernel's buffers on the way included: what was written to the
/// master is still there until this is 0. `None` when it cannot be asked.
///
/// Asked on the slave side (the master side reports nothing), which is
/// opened for the question only: a slave held open would keep the pty from
/// hanging up when its program ends.
pub fn unread_input(master: std::os::fd::RawFd) -> Option<usize> {
    unread(&open_slave(master)?)
}

/// Whether something typed into the terminal this process runs in was not
/// read yet: in the one crossterm reads, stdin or else `/dev/tty`.
pub fn input_waits() -> bool {
    use std::io::IsTerminal;
    let stdin = std::io::stdin();
    let waiting = if stdin.is_terminal() {
        unread(&stdin)
    } else {
        std::fs::File::open("/dev/tty")
            .ok()
            .as_ref()
            .and_then(unread)
    };
    waiting.is_some_and(|bytes| bytes > 0)
}

/// Bytes that wait to be read from `terminal`.
fn unread(terminal: &impl std::os::fd::AsRawFd) -> Option<usize> {
    let mut unread: libc::c_int = 0;
    // SAFETY: FIONREAD writes one c_int into `unread`, which lives for the
    // call; `terminal` is open as long as it is borrowed.
    if unsafe { libc::ioctl(terminal.as_raw_fd(), libc::FIONREAD, &raw mut unread) } != 0 {
        return None;
    }
    usize::try_from(unread).ok()
}

/// What came of setting a timeout on a socket, one whose other end is closed
/// counted as done: macOS refuses it there (EINVAL). Nothing waits on such a
/// socket. A read gives what was sent before and then the end, a write fails
/// and says so better than "Invalid argument".
pub fn timeout_set(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        result => result,
    }
}

/// Connects to the Unix socket at `path`, giving up at `deadline`: also when
/// the listener's queue is full, where a plain `connect` waits for as long
/// as the listener does not accept. The stream returned blocks again.
pub fn connect_until(
    path: &std::path::Path,
    deadline: std::time::Instant,
) -> std::io::Result<std::os::unix::net::UnixStream> {
    use std::io::{Error, ErrorKind};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: sockaddr_un is plain data, zeroed is a valid value for it.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err(Error::from(ErrorKind::InvalidInput));
    }
    addr.sun_family = libc::sa_family_t::try_from(libc::AF_UNIX).unwrap_or_default();
    for (to, from) in addr.sun_path.iter_mut().zip(bytes) {
        *to = libc::c_char::from_ne_bytes([*from]);
    }
    // SAFETY: socket only makes a new descriptor.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: `fd` is the new socket's, owned by nobody else.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: fcntl only changes the flags of the descriptor just made.
    let flags_set = unsafe {
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == 0
            && libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) == 0
    };
    if !flags_set {
        return Err(Error::last_os_error());
    }
    let len = libc::socklen_t::try_from(std::mem::size_of::<libc::sockaddr_un>())
        .map_err(|_| Error::from(ErrorKind::InvalidInput))?;
    loop {
        // SAFETY: `addr` is a valid sockaddr_un of `len` bytes for the call.
        let done = unsafe { libc::connect(fd, (&raw const addr).cast::<libc::sockaddr>(), len) };
        if done == 0 {
            break;
        }
        let error = Error::last_os_error();
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match error.raw_os_error() {
            Some(libc::EINTR) => {}
            // Linux: the queue is full; nothing is pending, so ask again.
            Some(libc::EAGAIN) if !left.is_zero() => {
                std::thread::sleep(left.min(std::time::Duration::from_millis(5)));
            }
            Some(libc::EAGAIN) => return Err(ErrorKind::TimedOut.into()),
            Some(libc::EINPROGRESS) => {
                let mut out = libc::pollfd {
                    fd,
                    events: libc::POLLOUT,
                    revents: 0,
                };
                let ms = libc::c_int::try_from(left.as_millis()).unwrap_or(libc::c_int::MAX);
                // SAFETY: `out` lives on this stack for the call.
                if unsafe { libc::poll(&raw mut out, 1, ms) } != 1 {
                    return Err(ErrorKind::TimedOut.into());
                }
                let mut failed: libc::c_int = 0;
                let mut size = libc::socklen_t::try_from(std::mem::size_of::<libc::c_int>())
                    .map_err(|_| Error::from(ErrorKind::InvalidInput))?;
                // SAFETY: `failed` and `size` live for the call and fit
                // SO_ERROR's answer.
                let asked = unsafe {
                    libc::getsockopt(
                        fd,
                        libc::SOL_SOCKET,
                        libc::SO_ERROR,
                        (&raw mut failed).cast::<libc::c_void>(),
                        &raw mut size,
                    )
                };
                if asked != 0 {
                    return Err(Error::last_os_error());
                }
                if failed != 0 {
                    return Err(Error::from_raw_os_error(failed));
                }
                break;
            }
            _ => return Err(error),
        }
    }
    let stream = std::os::unix::net::UnixStream::from(socket);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// The NUL-separated parts of a `cmdline` or `environ` as `cmdline` and
/// `environ` return them, without empty ones.
pub fn parts(raw: &[u8]) -> impl Iterator<Item = &[u8]> {
    raw.split(|b| *b == 0).filter(|part| !part.is_empty())
}

#[cfg(test)]
mod tests {
    //! The same tests prove both implementations: each one starts a real
    //! process with a known answer and asks for it, so an implementation
    //! that reads the wrong field, or nothing, fails here.

    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn a_process_runs_as_its_user() {
        // SAFETY: geteuid has no preconditions and cannot fail.
        let own = unsafe { libc::geteuid() };
        assert_eq!(user(std::process::id()), Some(own));
        assert_eq!(user(u32::MAX / 2), None);
    }

    /// A pty pair with the slave in raw mode: what is written to the
    /// master reaches the slave byte for byte.
    fn raw_pty() -> (std::os::fd::OwnedFd, std::fs::File) {
        use std::os::fd::FromRawFd;
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty writes two descriptors; name, termios and size
        // may be null.
        let got = unsafe {
            libc::openpty(
                &raw mut master,
                &raw mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(got, 0, "{}", std::io::Error::last_os_error());
        // SAFETY: both were just opened for us and are owned by no one else.
        let (master, slave) = unsafe {
            (
                std::os::fd::OwnedFd::from_raw_fd(master),
                std::fs::File::from_raw_fd(slave),
            )
        };
        // SAFETY: termios is plain data; tcgetattr fills it, cfmakeraw and
        // tcsetattr only read and change it.
        unsafe {
            let mut termios: libc::termios = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(slave.as_raw_fd(), &raw mut termios), 0);
            libc::cfmakeraw(&raw mut termios);
            assert_eq!(
                libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &raw const termios),
                0
            );
        }
        (master, slave)
    }

    /// `unread_input` while the kernel still moves what was written on.
    fn unread_settled(master: std::os::fd::RawFd, want: usize) -> Option<usize> {
        let start = std::time::Instant::now();
        loop {
            let got = unread_input(master);
            if got == Some(want) || start.elapsed() > std::time::Duration::from_secs(2) {
                return got;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// `unread_input` once it is above 0, or after 2 s what it is.
    fn unread_settled_some(master: std::os::fd::RawFd) -> Option<usize> {
        let start = std::time::Instant::now();
        loop {
            let got = unread_input(master);
            if got.is_some_and(|n| n > 0) || start.elapsed() > std::time::Duration::from_secs(2) {
                return got;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// What is written to a pty's master counts as unread until the
    /// program on the slave reads it, then it is 0 (#1974); also more than
    /// the pty holds at once, written meanwhile by a thread. A write the pty
    /// cannot take waits for the program to read: on macOS past 1 KiB, on a
    /// loaded Linux at times below 13 KiB; written before the reads, as
    /// before, the test hung there (#1981).
    #[test]
    fn unread_input_counts_what_the_program_has_not_read() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (master, mut slave) = raw_pty();
        assert_eq!(unread_input(master.as_raw_fd()), Some(0));
        let mut writer = std::fs::File::from(master.try_clone().unwrap());
        // Less than any pty takes at once.
        writer.write_all(&[b'w'; 600]).unwrap();
        assert_eq!(unread_settled(master.as_raw_fd(), 600), Some(600));
        let mut buf = vec![0; 200];
        slave.read_exact(&mut buf).unwrap();
        assert_eq!(unread_settled(master.as_raw_fd(), 400), Some(400));
        let mut buf = vec![0; 400];
        slave.read_exact(&mut buf).unwrap();
        assert_eq!(unread_settled(master.as_raw_fd(), 0), Some(0));
        // More than any pty takes at once, more than Linux's line buffer
        // (4 KiB) too: not 0 while some of it is in the pty.
        const TOTAL: usize = 64 << 10;
        let written = std::sync::Arc::new(AtomicUsize::new(0));
        let feeder = {
            let written = written.clone();
            std::thread::spawn(move || {
                let piece = [b'w'; 1000];
                let mut sent = 0;
                while sent < TOTAL {
                    let n = writer.write(&piece[..piece.len().min(TOTAL - sent)])?;
                    sent += n;
                    written.store(sent, Ordering::Release);
                }
                std::io::Result::Ok(())
            })
        };
        let start = std::time::Instant::now();
        let mut read = 0;
        let mut buf = vec![0; 1000];
        while read < TOTAL {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(20),
                "stuck: {read} of {TOTAL} read, {} written",
                written.load(Ordering::Acquire)
            );
            if written.load(Ordering::Acquire) == read {
                // Nothing in the pty to read: a read would wait.
                assert!(!feeder.is_finished(), "the writer gave up");
                std::thread::yield_now();
                continue;
            }
            // Written and not read: in the pty, so it counts, once the
            // kernel moved it to where the program reads from.
            let unread = unread_settled_some(master.as_raw_fd());
            assert!(
                unread.is_some_and(|n| n > 0),
                "{unread:?} with {} bytes in the pty",
                written.load(Ordering::Acquire) - read
            );
            read += slave.read(&mut buf).unwrap();
        }
        feeder.join().unwrap().unwrap();
        assert_eq!(unread_settled(master.as_raw_fd(), 0), Some(0));
    }

    /// Asking does not make the pty anyone's terminal: a process without
    /// a controlling terminal (the server, after `setsid`) still has none
    /// after it asked.
    #[test]
    fn unread_input_gives_the_asker_no_terminal() {
        let (master, slave) = raw_pty();
        drop(slave);
        let master = master.as_raw_fd();
        let tty = c"/dev/tty";
        // SAFETY: the child only calls setsid, ioctl, open, close and
        // _exit, and allocates nothing, until it exits.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "{}", std::io::Error::last_os_error());
        if pid == 0 {
            // SAFETY: see above; the child ends in _exit and never returns
            // into the test harness.
            unsafe {
                if libc::setsid() < 0 {
                    libc::_exit(2);
                }
                if unread_input(master).is_none() {
                    libc::_exit(3);
                }
                let fd = libc::open(tty.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
                libc::_exit(i32::from(fd >= 0));
            }
        }
        let mut status = 0;
        // SAFETY: waits for the child just forked.
        assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid);
        assert!(libc::WIFEXITED(status));
        match libc::WEXITSTATUS(status) {
            0 => {}
            1 => panic!("asking made the pty the asker's terminal"),
            code => panic!("the child could not ask: {code}"),
        }
    }

    /// Asking keeps nothing open: when the program on the slave ends, its
    /// reader still sees the pty hang up, as without asking.
    #[test]
    fn unread_input_keeps_the_hangup() {
        use std::io::Read;
        let (master, slave) = raw_pty();
        let mut child = std::process::Command::new("sleep")
            .arg("0.3")
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave)
            .spawn()
            .unwrap();
        for _ in 0..5 {
            assert!(unread_input(master.as_raw_fd()).is_some());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child.wait().unwrap();
        assert!(unread_input(master.as_raw_fd()).is_some());
        let mut fds = libc::pollfd {
            fd: master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd for the call.
        let ready = unsafe { libc::poll(&raw mut fds, 1, 2000) };
        assert_eq!(ready, 1, "the pty did not hang up");
        let mut reader = std::fs::File::from(master);
        let mut buf = [0; 64];
        // Linux reports EIO, other systems an end.
        assert!(
            matches!(reader.read(&mut buf), Err(_) | Ok(0)),
            "the pty did not hang up"
        );
    }

    /// A session's socket under an old name, a link to it, is the same
    /// file; another session's is not, nor are two that do not exist.
    #[test]
    fn same_file_follows_links() {
        let dir = crate::testdir::root().join("same-file");
        std::fs::create_dir_all(&dir).unwrap();
        let (new, old, other) = (dir.join("new"), dir.join("old"), dir.join("other"));
        std::fs::write(&new, "").unwrap();
        std::fs::write(&other, "").unwrap();
        std::os::unix::fs::symlink(&new, &old).unwrap();
        assert!(same_file(&old, &new));
        assert!(same_file(&new, &new));
        assert!(!same_file(&new, &other));
        assert!(!same_file(&dir.join("gone-a"), &dir.join("gone-b")));
        assert!(!same_file(&new, &dir.join("gone-a")));
    }

    /// One holder at a time: a second one is refused without waiting, gets
    /// it once the first is dropped, and one that waits gets it only after
    /// the holder lets go.
    ///
    /// Two things here are not this test's to time. The waiting thread may
    /// start late on a busy machine, so its lock is ordered against the
    /// release, not timed. And another test may be forking a child at the
    /// moment of a drop: until that child execs it shares the descriptor,
    /// and with it the lock, so "free again" is asked until it comes.
    #[test]
    fn a_lock_file_has_one_holder() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let path = crate::testdir::root().join("lock-file/sub/one.lock");
        let first = lock_file(&path, false).unwrap().expect("free");
        assert!(lock_file(&path, false).unwrap().is_none());
        drop(first);
        let second = once_free(&path);
        let released = std::sync::Arc::new(AtomicBool::new(false));
        let (started, has_started) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn({
            let path = path.clone();
            let released = released.clone();
            move || {
                started.send(()).unwrap();
                let held = lock_file(&path, true).unwrap();
                (held.is_some(), released.load(Ordering::SeqCst))
            }
        });
        has_started.recv().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        released.store(true, Ordering::SeqCst);
        drop(second);
        let (got, after_release) = waiter.join().unwrap();
        assert!(got);
        assert!(after_release, "the waiter took the lock while it was held");
    }

    /// The lock at `path` without waiting, asked again for up to ten
    /// seconds while a forked child of another test still shares it.
    fn once_free(path: &Path) -> std::fs::File {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(file) = lock_file(path, false).unwrap() {
                return file;
            }
            assert!(Instant::now() < deadline, "not free again");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    /// A child process that is killed when the test ends, pass or fail.
    struct Running(Child);

    impl Running {
        fn sh(script: &str, dir: &Path) -> Self {
            let child = Command::new("/bin/sh")
                .args(["-c", script, "imkr-platform-test", "first arg"])
                .current_dir(dir)
                .env("IMKR_PLATFORM_TEST", "the value")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            Self(child)
        }

        fn pid(&self) -> u32 {
            self.0.id()
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Asks until `check` holds or two seconds passed: a started process
    /// needs a moment for its `exec`, its children and its files.
    fn eventually<T>(mut ask: impl FnMut() -> Option<T>) -> Option<T> {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(found) = ask() {
                return Some(found);
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            crate::testdir::root().join(format!("imkr-platform-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn cwd_is_where_the_process_runs() {
        let dir = scratch("cwd");
        let child = Running::sh("exec sleep 30", &dir);
        let found = eventually(|| cwd(child.pid()).filter(|d| *d == dir));
        assert_eq!(found, Some(dir.clone()), "{:?}", cwd(child.pid()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cmdline_holds_every_argument() {
        let dir = scratch("cmdline");
        let child = Running::sh("exec sleep 31", &dir);
        // After the exec the command line is sleep's.
        let found = eventually(|| {
            let raw = cmdline(child.pid())?;
            let args: Vec<&[u8]> = parts(&raw).collect();
            (args.last() == Some(&&b"31"[..])).then_some(args.len())
        });
        assert_eq!(found, Some(2), "{:?}", cmdline(child.pid()));
        // Before it: the shell's, with an argument holding a space.
        let shell = Running::sh("sleep 32; :", &dir);
        let found = eventually(|| {
            let raw = cmdline(shell.pid())?;
            parts(&raw).any(|a| a == b"first arg").then_some(())
        });
        assert!(found.is_some(), "{:?}", cmdline(shell.pid()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Not a test: the process `environ_holds_the_variables_it_was_given`
    /// reads. It has to be a binary of our own, not `sh` or `sleep`: macOS
    /// hides the environment of its system binaries even from their owner.
    #[test]
    #[ignore = "a helper process, started by environ_holds_the_variables_it_was_given"]
    fn waits_as_a_helper() {
        if std::env::var_os("IMKR_PLATFORM_TEST").is_some() {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    #[test]
    fn environ_holds_the_variables_it_was_given() {
        let helper = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "platform::tests::waits_as_a_helper", "--ignored"])
            .env("IMKR_PLATFORM_TEST", "the value")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let child = Running(helper);
        let found = eventually(|| {
            let raw = environ(child.pid())?;
            parts(&raw)
                .any(|v| v == b"IMKR_PLATFORM_TEST=the value")
                .then_some(())
        });
        assert!(found.is_some(), "{:?}", environ(child.pid()));
        // The command line is no part of it.
        let raw = environ(child.pid()).unwrap();
        assert!(!parts(&raw).any(|v| v == b"--ignored"), "{raw:?}");
    }

    #[test]
    fn children_are_found_and_strangers_are_not() {
        let dir = scratch("children");
        let child = Running::sh("sleep 30 & sleep 31 & wait", &dir);
        // A child of sh is a forked sh until it execs sleep: wait for both
        // names, not only for two children.
        let found = eventually(|| {
            let kids = children(child.pid());
            let slept = kids
                .iter()
                .all(|kid| parent_and_name(*kid).is_some_and(|(_, n)| n == "sleep"));
            (kids.len() == 2 && slept).then_some(kids)
        });
        let kids = found.unwrap_or_else(|| panic!("{:?}", children(child.pid())));
        for kid in &kids {
            assert_eq!(parent_and_name(*kid).map(|(p, _)| p), Some(child.pid()));
            assert_eq!(
                parent_and_name(*kid).map(|(_, n)| n).as_deref(),
                Some("sleep")
            );
        }
        assert!(!kids.contains(&std::process::id()));
        for kid in kids {
            // SAFETY: kill only sends a signal, to a child of our child.
            unsafe { libc::kill(kid as libc::pid_t, libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn this_process_has_its_parent_and_is_listed() {
        let me = std::process::id();
        let (parent, name) = parent_and_name(me).unwrap();
        assert_eq!(parent, std::os::unix::process::parent_id());
        let exe = std::env::current_exe().unwrap();
        let own = exe.file_name().unwrap().to_string_lossy().into_owned();
        // Both systems cut the name short: 15 bytes on Linux, 16 on macOS.
        assert!(
            !name.is_empty() && own.starts_with(&name),
            "{name} vs {own}"
        );
        assert!(pids().contains(&me));
        assert!(pids().contains(&parent));
        assert!(parent_and_name(u32::MAX >> 2).is_none());
    }

    #[test]
    fn open_files_name_what_the_process_has_open() {
        let dir = scratch("files");
        let file = dir.join("rollout.jsonl");
        std::fs::write(&file, "{}\n").unwrap();
        let child = Running::sh("exec 3<rollout.jsonl; exec sleep 30", &dir);
        let found = eventually(|| {
            open_files(child.pid())
                .iter()
                .any(|path| path.canonicalize().ok().as_deref() == Some(file.as_path()))
                .then_some(())
        });
        assert!(found.is_some(), "{:?}", open_files(child.pid()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_handle_sees_the_end_and_signals_only_its_process() {
        let dir = scratch("handle");
        let mut child = Running::sh("exec sleep 30", &dir);
        let handle = ProcessHandle::open(child.pid()).expect("a handle on a live process");
        assert!(!handle.ended(0));
        assert!(!handle.ended(50), "it does not end by itself");
        handle.signal(libc::SIGTERM).unwrap();
        // Ended counts from the exit, before anyone reaps it.
        assert!(handle.ended(2000));
        assert!(handle.ended(0), "and stays ended");
        let status = child.0.wait().unwrap();
        assert!(!status.success());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_handle_on_a_process_that_is_not_there() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        // Reaped: the pid names nothing now (or, rarely, someone else, who
        // then has a handle of their own and is alive).
        if let Some(handle) = ProcessHandle::open(pid) {
            assert!(!handle.ended(0));
        }
    }

    #[test]
    fn the_hostname_is_the_one_hostname_prints() {
        let printed = Command::new("hostname").output().unwrap();
        let printed = String::from_utf8_lossy(&printed.stdout).trim().to_owned();
        assert_eq!(hostname().as_deref(), Some(printed.as_str()));
    }

    #[test]
    fn mounts_have_the_root() {
        let mounts = mounts();
        let root = mounts.iter().find(|(target, _)| target == Path::new("/"));
        let (_, kind) = root.unwrap_or_else(|| panic!("{mounts:?}"));
        assert!(
            !kind.is_empty() && kind.chars().all(|c| c.is_ascii_graphic()),
            "{kind}"
        );
    }

    /// Not a test: a copy of this binary that `exe_replaced` is asked in.
    /// It says `ready`, waits for a line, then says what it sees.
    #[test]
    #[ignore = "a helper process, started by a_replaced_binary_is_noticed"]
    fn answers_whether_replaced() {
        if std::env::var_os("IMKR_PLATFORM_TEST").is_none() {
            return;
        }
        remember_exe();
        println!("ready");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        println!("replaced={}", exe_replaced());
    }

    /// Starts a binary this process has just written. Another test that
    /// forks while the copy's write handle is open hands it to its child,
    /// and until that child has exec'd, `exec` of the copy fails with
    /// "Text file busy" (ETXTBSY, bug #1754). A lock cannot help here: every
    /// test that starts a process forks. The window closes by itself, so wait
    /// it out.
    fn spawn_when_not_busy(command: &mut Command) -> Child {
        for _ in 0..100 {
            match command.spawn() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                started => return started.unwrap(),
            }
        }
        command.spawn().unwrap()
    }

    /// Runs a copy of this binary as `answers_whether_replaced`, replaces
    /// the copy on disk (or not) while it runs, and returns its answer.
    fn replaced_answer(replace: bool) -> String {
        use std::io::{BufRead, BufReader, Write};
        let dir = scratch(if replace { "replaced" } else { "kept" });
        let copy = dir.join("imkr-test");
        std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
        let mut child = Running(spawn_when_not_busy(
            Command::new(&copy)
                .args(["--exact", "platform::tests::answers_whether_replaced"])
                .args(["--ignored", "--nocapture"])
                .env("IMKR_PLATFORM_TEST", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped()),
        ));
        let mut out = BufReader::new(child.0.stdout.take().unwrap());
        let mut line = String::new();
        while out.read_line(&mut line).unwrap() > 0 && !line.contains("ready") {
            line.clear();
        }
        if replace {
            // As an install does it: a new file in the old one's place.
            let staged = dir.join("staged");
            std::fs::copy(std::env::current_exe().unwrap(), &staged).unwrap();
            std::fs::rename(&staged, &copy).unwrap();
        }
        child.0.stdin.take().unwrap().write_all(b"go\n").unwrap();
        let answer = out
            .lines()
            .map_while(Result::ok)
            .find(|l| l.starts_with("replaced="))
            .unwrap_or_default();
        let _ = std::fs::remove_dir_all(dir);
        answer
    }

    #[test]
    fn a_replaced_binary_is_noticed() {
        assert_eq!(replaced_answer(false), "replaced=false");
        assert_eq!(replaced_answer(true), "replaced=true");
    }

    #[test]
    fn received_descriptors_are_closed_on_exec() {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let (read, _write) = std::io::pipe().unwrap();
        crate::fdpass::send(&a, &[read.as_raw_fd()]).unwrap();
        let got = crate::fdpass::recv(&b, 1).unwrap();
        assert_eq!(got.len(), 1);
        // SAFETY: F_GETFD on a descriptor we own.
        let flags = unsafe { libc::fcntl(got[0].as_raw_fd(), libc::F_GETFD) };
        assert!(flags & libc::FD_CLOEXEC != 0, "{flags}");
    }
}
