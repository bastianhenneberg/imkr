//! Linux: everything from `/proc`, signals through a pidfd.

use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// The working directory of process `pid`. A directory that was removed
/// reads back as `… (deleted)`, which is no directory any more.
pub fn cwd(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// The command line of `pid`: its arguments, each ended by a NUL.
pub fn cmdline(pid: u32) -> Option<Vec<u8>> {
    fs::read(format!("/proc/{pid}/cmdline")).ok()
}

/// The environment `pid` started with: `NAME=value`, each ended by a NUL.
pub fn environ(pid: u32) -> Option<Vec<u8>> {
    fs::read(format!("/proc/{pid}/environ")).ok()
}

/// The children of `pid`'s main thread.
pub fn children(pid: u32) -> Vec<u32> {
    fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).map_or_else(
        |_| Vec::new(),
        |children| {
            children
                .split_whitespace()
                .filter_map(|p| p.parse().ok())
                .collect()
        },
    )
}

/// Where the descriptors `pid` has open lead: files by their path, pipes and
/// sockets by a name that is no path.
pub fn open_files(pid: u32) -> Vec<PathBuf> {
    let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    fds.flatten()
        .filter_map(|fd| fs::read_link(fd.path()).ok())
        .collect()
}

/// Every process there is.
pub fn pids() -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect()
}

/// The parent of `pid` and its name (`comm`, at most 15 bytes).
pub fn parent_and_name(pid: u32) -> Option<(u32, String)> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `pid (comm) state ppid …`; comm may hold spaces and brackets.
    let (head, tail) = stat.rsplit_once(')')?;
    let comm = head.split_once('(').map_or("", |(_, c)| c);
    let parent = tail.split_whitespace().nth(1)?.parse().ok()?;
    Some((parent, comm.to_owned()))
}

/// The user `pid` runs as, by what it may do (the effective one). Read from
/// its status: the files of a process that hides its memory belong to root.
pub fn user(pid: u32) -> Option<u32> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let ids = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    ids.split_whitespace().nth(1)?.parse().ok()
}

/// The pid of a process named exactly `name`, as `pgrep -x` finds it.
pub fn pid_named(name: &str) -> Option<u32> {
    pids().into_iter().find(|pid| {
        fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|comm| comm.trim() == name)
    })
}

/// When process `pid` started, in clock ticks since boot (field 22 of
/// `/proc/<pid>/stat`): with the pid, it names one process for good.
pub fn started_at(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

/// The machine's load over the last minute, as `uptime` says it.
pub fn load() -> Option<f64> {
    let text = fs::read_to_string("/proc/loadavg").ok()?;
    text.split_whitespace().next()?.parse().ok()
}

/// The process at the other end of the Unix socket `stream`, as it was
/// when it connected.
pub fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>()).ok()?;
    // SAFETY: `cred` and `size` live for the call and fit SO_PEERCRED's
    // answer; the descriptor is the stream's, open while it is borrowed.
    let asked = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast::<libc::c_void>(),
            &raw mut size,
        )
    };
    (asked == 0)
        .then(|| u32::try_from(cred.pid).ok())
        .flatten()
        .filter(|pid| *pid != 0)
}

/// How long process `pid` has been running.
pub fn running_for(pid: u32) -> Option<Duration> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Field 22 (1-based) is the start time in clock ticks since boot; the
    // command in field 2 may hold spaces, so count from its closing brace.
    let after = stat.rsplit_once(')')?.1;
    let ticks: u64 = after.split_whitespace().nth(19)?.parse().ok()?;
    let hz = 100; // CLOCK_TCK is 100 on every Linux imkr runs on.
    let uptime = fs::read_to_string("/proc/uptime").ok()?;
    let up: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "ticks since boot, far below 2^52"
    )]
    let started = ticks as f64 / f64::from(hz);
    Some(Duration::from_secs_f64((up - started).max(0.0)))
}

/// Nothing to remember on Linux: `/proc/self/exe` tells.
pub fn remember_exe() {}

/// Whether the binary this process runs was replaced or removed on disk
/// since it started: the kernel then names it `… (deleted)`.
pub fn exe_replaced() -> bool {
    fs::read_link("/proc/self/exe").is_ok_and(|now| now.to_string_lossy().ends_with(" (deleted)"))
}

/// This machine's name, as `hostname` prints it.
pub fn hostname() -> Option<String> {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
}

/// What is mounted where: each mount point with its file system type.
pub fn mounts() -> Vec<(PathBuf, String)> {
    let table = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    table
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (_, target, kind) = (fields.next()?, fields.next()?, fields.next()?);
            // Mount tables escape spaces as octal.
            Some((PathBuf::from(target.replace("\\040", " ")), kind.to_owned()))
        })
        .collect()
}

/// The system in the name of the Wabe's bundle, or why there is none for
/// this machine.
pub const WABE_SYSTEM: Result<&str, &str> = if cfg!(target_arch = "x86_64") {
    Ok("x86_64-linux")
} else {
    Err("is not offered for this processor yet")
};

/// Whether the user's systemd answers, so that a user service can be
/// installed: not so without systemd, or in a login it does not know.
pub fn user_services() -> bool {
    Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// A command that runs `program` in a systemd scope of its own, named
/// `imkr-NAME-…`, under the user's `app.slice` — or `None` where the user's
/// systemd is not there to ask (no `$XDG_RUNTIME_DIR/systemd/private`, no
/// `systemd-run`). Its arguments go after the returned command's.
///
/// A scope is its own cgroup, and the cgroup is what systemd-oomd kills
/// whole: without one, a server inherited its starter's — all the sessions
/// `imkr boot run` brought back shared `imkr-revive.service` and died
/// together, and a server started over ssh sits in the login's scope,
/// which oomd does not watch. `systemd-run --scope` execs `program` in
/// place, so the process id stays the spawned child's.
///
/// `OOMPolicy=continue`: the kernel's OOM killer ending one process in the
/// session (a compiler, say) leaves the rest of the scope running; the
/// default would stop the whole scope with it.
pub fn in_own_scope(program: &Path, name: &str) -> Option<Command> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty())?;
    if !Path::new(&runtime).join("systemd/private").exists() {
        return None;
    }
    let systemd_run = on_path("systemd-run")?;
    static STARTED: AtomicU32 = AtomicU32::new(0);
    let n = STARTED.fetch_add(1, Ordering::Relaxed);
    let mut cmd = Command::new(systemd_run);
    cmd.args(["--user", "--scope", "--quiet", "--collect"])
        .arg(format!(
            "--unit=imkr-{}-{}-{n}",
            unit_part(name),
            std::process::id()
        ))
        .arg(format!("--description=imkr session {name}"))
        .args(["--property=OOMPolicy=continue", "--"])
        .arg(program);
    Some(cmd)
}

/// `name` as a part of a unit name: letters, digits, `-` and `_` kept,
/// anything else `_`, at most 64 characters.
fn unit_part(name: &str) -> String {
    name.chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Where `program` is in the PATH.
fn on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|file| file.is_file())
}

/// `recvmsg` flags that close received descriptors on exec as they arrive.
pub const RECV_CLOEXEC: libc::c_int = libc::MSG_CMSG_CLOEXEC;

/// Nothing left to do: `RECV_CLOEXEC` did it.
pub fn received(_fd: &OwnedFd) {}

/// A process reached through a pidfd: whether it ended, and a signal that
/// can never hit another process that got its pid after it ended.
#[derive(Debug)]
pub struct ProcessHandle(OwnedFd);

impl ProcessHandle {
    /// `None` when `pid` is not there (or the kernel has no pidfds).
    pub fn open(pid: u32) -> Option<Self> {
        // SAFETY: pidfd_open takes a pid and flags and returns a new fd.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
        if fd < 0 {
            return None;
        }
        // SAFETY: the descriptor was just opened and is ours.
        let fd = unsafe { OwnedFd::from_raw_fd(fd as RawFd) };
        set_cloexec(&fd);
        Some(Self(fd))
    }

    /// Whether the process ended, waiting up to `timeout` ms (-1: forever).
    pub fn ended(&self, timeout: libc::c_int) -> bool {
        let mut poll = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            // SAFETY: one valid pollfd.
            match unsafe { libc::poll(&raw mut poll, 1, timeout) } {
                -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
                -1 => return true,
                n => return n > 0,
            }
        }
    }

    /// Sends `signal`, to this process and no other.
    pub fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        // SAFETY: pidfd_send_signal on our own pidfd, no siginfo.
        let sent = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if sent != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// The slave of the pty whose master is `master`, opened without becoming
/// anyone's terminal and without blocking.
pub(super) fn open_slave(master: RawFd) -> Option<OwnedFd> {
    let flags = libc::O_RDONLY | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // SAFETY: TIOCGPTPEER takes the open flags as its argument and returns
    // a new descriptor, or -1.
    let fd = unsafe { libc::ioctl(master, libc::TIOCGPTPEER, flags) };
    // SAFETY: a descriptor the kernel just opened for us, owned by no one
    // else.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

fn set_cloexec(fd: &OwnedFd) {
    // SAFETY: plain fcntl on a descriptor we own.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFD);
        if flags >= 0 {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC);
        }
    }
}
