//! macOS: libproc (`proc_pidinfo` and friends) and sysctl instead of
//! `/proc`, a kqueue instead of a pidfd.

use std::ffi::{CStr, OsStr};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The slave of the pty whose master is `master`, opened without becoming
/// anyone's terminal and without blocking: by its name, which
/// `TIOCPTYGNAME` gives (`ptsname` is not thread-safe).
pub(super) fn open_slave(master: std::os::fd::RawFd) -> Option<OwnedFd> {
    let mut name = [0 as libc::c_char; 128];
    // SAFETY: TIOCPTYGNAME writes a NUL-terminated name of at most 128
    // bytes into `name`, which lives for the call.
    if unsafe {
        libc::ioctl(
            master,
            libc::c_ulong::from(libc::TIOCPTYGNAME),
            name.as_mut_ptr(),
        )
    } != 0
    {
        return None;
    }
    let flags = libc::O_RDONLY | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // SAFETY: the kernel wrote a NUL-terminated name into `name`.
    let fd = unsafe { libc::open(name.as_ptr(), flags) };
    // SAFETY: a descriptor just opened, owned by no one else.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// How long `ProcessHandle::ended` waits at a time.
const SLICE: Duration = Duration::from_millis(50);

/// `proc_pidinfo(pid, flavor, 0, out, size_of::<T>())`, filled exactly.
fn pidinfo<T>(pid: u32, flavor: libc::c_int) -> Option<T> {
    let size = libc::c_int::try_from(size_of::<T>()).ok()?;
    let mut out = std::mem::MaybeUninit::<T>::zeroed();
    // SAFETY: the kernel writes at most `size` bytes into `out`.
    let got = unsafe {
        libc::proc_pidinfo(
            libc::c_int::try_from(pid).ok()?,
            flavor,
            0,
            out.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: filled to the full size; a plain C struct with no invalid
    // bit patterns, zeroed before.
    (got == size).then(|| unsafe { out.assume_init() })
}

/// A NUL-terminated C string out of a fixed field, as a path.
fn field_path(field: &[libc::c_char]) -> Option<PathBuf> {
    // SAFETY: c_char and u8 have the same size and alignment.
    let bytes = unsafe { std::slice::from_raw_parts(field.as_ptr().cast::<u8>(), field.len()) };
    let path = CStr::from_bytes_until_nul(bytes).ok()?.to_bytes();
    (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path)))
}

/// The working directory of process `pid`.
pub fn cwd(pid: u32) -> Option<PathBuf> {
    let info: libc::proc_vnodepathinfo = pidinfo(pid, libc::PROC_PIDVNODEPATHINFO)?;
    field_path(info.pvi_cdir.vip_path.as_flattened())
}

/// `KERN_PROCARGS2` of `pid`: its argument count, the path it was started
/// from, padding, then its arguments and its environment, NUL-separated.
fn procargs(pid: u32) -> Option<Vec<u8>> {
    let mut max: libc::c_int = 0;
    let mut size = size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: `max` is an int and `size` says so.
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&raw mut max).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 {
        return None;
    }
    let mut buffer = vec![0u8; usize::try_from(max).ok()?];
    let mut size = buffer.len();
    let mut mib = [
        libc::CTL_KERN,
        libc::KERN_PROCARGS2,
        libc::c_int::try_from(pid).ok()?,
    ];
    // SAFETY: the kernel writes at most `size` bytes into `buffer`.
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 {
        return None;
    }
    buffer.truncate(size);
    Some(buffer)
}

/// NUL-separated strings, borrowed from the buffer they were in.
type Strings<'a> = Vec<&'a [u8]>;

/// The arguments and the environment out of a `KERN_PROCARGS2` buffer.
fn split_procargs(buffer: &[u8]) -> Option<(Strings<'_>, Strings<'_>)> {
    let count = usize::try_from(i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?)).ok()?;
    let rest = buffer.get(4..)?;
    // The path it was started from, then NULs up to the first argument.
    let rest = &rest[rest.iter().position(|b| *b == 0)?..];
    let rest = &rest[rest.iter().position(|b| *b != 0)?..];
    let mut strings = rest.split(|b| *b == 0);
    let args: Vec<&[u8]> = strings.by_ref().take(count).collect();
    let env = strings.take_while(|s| !s.is_empty()).collect();
    Some((args, env))
}

/// NUL-terminated, as Linux has them in `/proc`.
fn joined(strings: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for string in strings {
        out.extend_from_slice(string);
        out.push(0);
    }
    out
}

/// The command line of `pid`: its arguments, each ended by a NUL.
pub fn cmdline(pid: u32) -> Option<Vec<u8>> {
    let buffer = procargs(pid)?;
    Some(joined(&split_procargs(&buffer)?.0))
}

/// The environment `pid` started with: `NAME=value`, each ended by a NUL.
pub fn environ(pid: u32) -> Option<Vec<u8>> {
    let buffer = procargs(pid)?;
    Some(joined(&split_procargs(&buffer)?.1))
}

/// A list of pids from `list(buffer, bytes)`, which answers how many it
/// wrote, or with no buffer how many there are about.
fn pid_list(list: impl Fn(*mut libc::c_void, libc::c_int) -> libc::c_int) -> Vec<u32> {
    let Ok(about) = usize::try_from(list(std::ptr::null_mut(), 0)) else {
        return Vec::new();
    };
    // Room for some that start meanwhile.
    let mut pids: Vec<libc::pid_t> = vec![0; about + 64];
    let Ok(bytes) = libc::c_int::try_from(size_of_val(pids.as_slice())) else {
        return Vec::new();
    };
    let Ok(got) = usize::try_from(list(pids.as_mut_ptr().cast(), bytes)) else {
        return Vec::new();
    };
    pids.truncate(got.min(pids.len()));
    pids.into_iter()
        .filter_map(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0)
        .collect()
}

/// The children of `pid`.
pub fn children(pid: u32) -> Vec<u32> {
    let Ok(parent) = libc::pid_t::try_from(pid) else {
        return Vec::new();
    };
    // SAFETY: the buffer holds `bytes` bytes, or is null with 0.
    pid_list(|buffer, bytes| unsafe { libc::proc_listchildpids(parent, buffer, bytes) })
}

/// Every process there is.
pub fn pids() -> Vec<u32> {
    // SAFETY: as in `children`.
    pid_list(|buffer, bytes| unsafe { libc::proc_listallpids(buffer, bytes) })
}

/// `struct proc_fileinfo` of `<sys/proc_info.h>`, which libc lacks.
#[repr(C)]
struct FileInfo {
    openflags: u32,
    status: u32,
    offset: libc::off_t,
    kind: i32,
    guardflags: u32,
}

/// `struct vnode_fdinfowithpath`, likewise.
#[repr(C)]
struct VnodeFdInfoWithPath {
    file: FileInfo,
    vnode: libc::vnode_info_path,
}

/// `PROC_PIDFDVNODEPATHINFO`, likewise.
const PIDFD_VNODE_PATH_INFO: libc::c_int = 2;

/// Where the files `pid` has open are. Pipes and sockets have no path and
/// are left out.
pub fn open_files(pid: u32) -> Vec<PathBuf> {
    let Ok(pid) = libc::c_int::try_from(pid) else {
        return Vec::new();
    };
    // SAFETY: no buffer: the answer is how many bytes the list takes.
    let Ok(bytes) = usize::try_from(unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0)
    }) else {
        return Vec::new();
    };
    let entry = size_of::<libc::proc_fdinfo>();
    let mut fds = vec![
        libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        bytes / entry + 16
    ];
    let Ok(room) = libc::c_int::try_from(size_of_val(fds.as_slice())) else {
        return Vec::new();
    };
    // SAFETY: the kernel writes at most `room` bytes into `fds`.
    let got =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), room) };
    let Ok(got) = usize::try_from(got) else {
        return Vec::new();
    };
    fds.truncate((got / entry).min(fds.len()));
    let Ok(size) = libc::c_int::try_from(size_of::<VnodeFdInfoWithPath>()) else {
        return Vec::new();
    };
    fds.iter()
        .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32)
        .filter_map(|fd| {
            let mut info = std::mem::MaybeUninit::<VnodeFdInfoWithPath>::zeroed();
            // SAFETY: the kernel writes at most `size` bytes into `info`.
            let got = unsafe {
                libc::proc_pidfdinfo(
                    pid,
                    fd.proc_fd,
                    PIDFD_VNODE_PATH_INFO,
                    info.as_mut_ptr().cast(),
                    size,
                )
            };
            if got != size {
                return None;
            }
            // SAFETY: filled to the full size; plain C data, zeroed before.
            let info = unsafe { info.assume_init() };
            field_path(info.vnode.vip_path.as_flattened())
        })
        .collect()
}

/// The parent of `pid` and its name (`p_comm`, at most 16 bytes).
pub fn parent_and_name(pid: u32) -> Option<(u32, String)> {
    let info: libc::proc_bsdshortinfo = pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO)?;
    let name = field_path(&info.pbsi_comm).unwrap_or_default();
    Some((info.pbsi_ppid, name.to_string_lossy().into_owned()))
}

/// The user `pid` runs as, by what it may do (the effective one).
pub fn user(pid: u32) -> Option<u32> {
    let info: libc::proc_bsdshortinfo = pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO)?;
    Some(info.pbsi_uid)
}

/// When `pid` started as Linux counts it (ticks since boot): only the Wabe
/// asks, which runs on Linux alone.
pub fn started_at(_pid: u32) -> Option<u64> {
    None
}

/// The machine's load over the last minute, as `uptime` says it.
pub fn load() -> Option<f64> {
    let mut load = 0.0f64;
    // SAFETY: getloadavg writes at most the one number asked for.
    let got = unsafe { libc::getloadavg(&raw mut load, 1) };
    (got == 1).then_some(load)
}

/// The process at the other end of a Unix socket: only the Wabe asks
/// (which clients are attached, by where they came from), on Linux alone.
pub fn peer_pid(_stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    None
}

/// The device and inode of the binary as it is on disk now.
fn exe_identity() -> Option<(u64, u64)> {
    let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    Some((meta.dev(), meta.ino()))
}

/// The binary this process started from, by device and inode.
static STARTED_FROM: OnceLock<Option<(u64, u64)>> = OnceLock::new();

/// Notes which binary this process runs, for `exe_replaced`. macOS keeps
/// no `… (deleted)` mark: what a path leads to has to be compared.
pub fn remember_exe() {
    STARTED_FROM.get_or_init(exe_identity);
}

/// The system in the name of the Wabe's bundle, or why there is none for
/// this machine.
pub const WABE_SYSTEM: Result<&str, &str> = Err("does not run on macOS yet");

/// Whether the user's systemd answers: there is none here.
pub fn user_services() -> bool {
    false
}

/// No systemd here: a server starts in its starter's process group, as
/// it always did.
pub fn in_own_scope(_program: &std::path::Path, _name: &str) -> Option<std::process::Command> {
    None
}

/// Whether the binary this process runs was replaced on disk since
/// `remember_exe`: its path leads to another file now. Unknown counts as
/// not replaced.
pub fn exe_replaced() -> bool {
    let Some(Some(then)) = STARTED_FROM.get() else {
        return false;
    };
    exe_identity().is_some_and(|now| now != *then)
}

/// This machine's name, as `hostname` prints it.
pub fn hostname() -> Option<String> {
    let mut name = [0u8; 256];
    // SAFETY: the buffer holds `len` bytes; the name is NUL-terminated
    // within it, as the last byte stays 0.
    if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) } != 0 {
        return None;
    }
    let name = CStr::from_bytes_until_nul(&name).ok()?;
    Some(name.to_string_lossy().trim().to_owned())
}

/// What is mounted where: each mount point with its file system type.
pub fn mounts() -> Vec<(PathBuf, String)> {
    // SAFETY: no buffer: the answer is how many file systems there are.
    let Ok(count) =
        usize::try_from(unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) })
    else {
        return Vec::new();
    };
    let mut all: Vec<libc::statfs> = Vec::with_capacity(count + 8);
    let Ok(bytes) = libc::c_int::try_from(all.capacity() * size_of::<libc::statfs>()) else {
        return Vec::new();
    };
    // SAFETY: the kernel fills at most `bytes` bytes, whole entries.
    let got = unsafe { libc::getfsstat(all.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    let Ok(got) = usize::try_from(got) else {
        return Vec::new();
    };
    // SAFETY: getfsstat filled the first `got` entries.
    unsafe { all.set_len(got.min(all.capacity())) };
    all.iter()
        .filter_map(|fs| {
            let target = field_path(&fs.f_mntonname)?;
            let kind = field_path(&fs.f_fstypename)?;
            Some((target, kind.to_string_lossy().into_owned()))
        })
        .collect()
}

/// macOS has no `MSG_CMSG_CLOEXEC`: `received` sets the flag afterwards.
pub const RECV_CLOEXEC: libc::c_int = 0;

/// Closes `fd` on exec. Unlike on Linux this is a step of its own: a thread
/// that forks and execs in the few instructions between the receipt and
/// this could pass the descriptor on.
pub fn received(fd: &OwnedFd) {
    set_cloexec(fd);
}

/// A process watched through a kqueue (`EVFILT_PROC`, `NOTE_EXIT`).
///
/// The guarantee differs from Linux's pidfd: the kernel tells the exit as
/// it happens, before the parent reaps the process, and a pid is only
/// given out again after the reaping. `signal` checks for the exit first,
/// so it can only reach another process if, in the moment between that
/// check and the `kill`, this one exits, is reaped and its pid is given
/// to a new process — which takes macOS cycling through all 99 999 pids.
#[derive(Debug)]
pub struct ProcessHandle {
    pid: libc::pid_t,
    queue: OwnedFd,
    exited: AtomicBool,
}

impl ProcessHandle {
    /// `None` when `pid` is not there.
    pub fn open(pid: u32) -> Option<Self> {
        let pid = libc::pid_t::try_from(pid).ok()?;
        // SAFETY: kqueue takes nothing and returns a new descriptor.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return None;
        }
        // SAFETY: the descriptor was just opened and is ours.
        let queue = unsafe { OwnedFd::from_raw_fd(fd) };
        set_cloexec(&queue);
        let change = libc::kevent {
            ident: usize::try_from(pid).ok()?,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one change, no events out. Fails with ESRCH when there
        // is no such process (any more).
        let added = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &raw const change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        (added == 0).then_some(Self {
            pid,
            queue,
            exited: AtomicBool::new(false),
        })
    }

    /// Whether the process ended, waiting up to `timeout` ms (-1: forever).
    ///
    /// The kernel tells the exit once, to one waiter. Clones of a pane's
    /// child wait from several threads, so each waits in short slices and
    /// looks in between whether another one heard it.
    pub fn ended(&self, timeout: libc::c_int) -> bool {
        let until = u64::try_from(timeout)
            .ok()
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        loop {
            if self.exited.load(Ordering::Acquire) {
                return true;
            }
            let left = until.map_or(SLICE, |until| {
                until.saturating_duration_since(Instant::now()).min(SLICE)
            });
            let wait = libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::c_long::from(left.subsec_nanos()),
            };
            // SAFETY: kevent is plain data; zeroed is an empty event.
            let mut event: libc::kevent = unsafe { std::mem::zeroed() };
            // SAFETY: no changes, room for one event.
            let got = unsafe {
                libc::kevent(
                    self.queue.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    &raw mut event,
                    1,
                    &raw const wait,
                )
            };
            if got > 0 {
                self.exited.store(true, Ordering::Release);
                return true;
            }
            if got < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return true;
            }
            if until.is_some_and(|until| Instant::now() >= until) {
                return self.exited.load(Ordering::Acquire);
            }
        }
    }

    /// Sends `signal` unless the process has already exited (see above).
    pub fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        if self.ended(0) {
            return Ok(());
        }
        // SAFETY: kill only sends a signal.
        if unsafe { libc::kill(self.pid, signal) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procargs_split_into_arguments_and_environment() {
        let mut buffer = 2i32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/bin/sleep\0\0\0\0sleep\0has space\0A=1\0B=2\0\0\0junk\0");
        let (args, env) = split_procargs(&buffer).unwrap();
        assert_eq!(args, [&b"sleep"[..], b"has space"]);
        assert_eq!(env, [&b"A=1"[..], b"B=2"]);
        assert!(split_procargs(b"\x01\0").is_none());
    }
}
