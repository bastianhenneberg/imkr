//! `imkr update`: the server replaces itself with a new binary and the
//! session goes on. It execs the new binary in its own process, which keeps
//! every pane's pty, the socket and the attached clients' connections open,
//! and hands over the rest in a file. The shells and agents never notice,
//! they are still the children of the same process.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use portable_pty::{Child, ChildKiller, ExitStatus, MasterPty, PtySize};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

use crate::agent::AgentState;
use crate::layout::PaneId;
use crate::persist::Saved;
use crate::protocol::Caps;

/// Set for the new binary: the path of the handover file.
const ENV: &str = "IMKR_UPGRADE";

/// The most of an unfinished command or copy that goes along where room is
/// short.
pub const MOST_CUT: usize = 256 << 10;

/// Everything the new server needs besides the open file descriptors.
#[derive(Serialize, Deserialize)]
pub struct Handover {
    pub listener: RawFd,
    /// The first attached client's connection, for servers from before
    /// `clients`. Only read when `clients` is missing.
    pub client: Option<RawFd>,
    pub screen: (u16, u16),
    pub caps: Caps,
    /// Every attached client.
    #[serde(default)]
    pub clients: Vec<HandoverClient>,
    /// The popups: name, pane and title.
    #[serde(default)]
    pub popups: Vec<(String, PaneId, String)>,
    /// The popup shown or shown last, and whether it is shown now.
    #[serde(default)]
    pub popup: Option<(String, bool)>,
    /// Whether popups fill everything but the bars.
    #[serde(default)]
    pub popup_full: bool,
    pub focus_mode: bool,
    /// Agents done whose pane was not looked at since: they stay done.
    #[serde(default)]
    pub unseen: Vec<PaneId>,
    /// Messages for agents not delivered yet (`imkr msg`): an update while
    /// one waits for its agent must not drop it. Written for servers from
    /// before, which know only pane and text; `mail` is what is read.
    #[serde(default)]
    pub mailbox: Vec<(PaneId, String)>,
    /// The same messages with their sender, number and time. Empty
    /// in a handover from a server that did not know them: `mailbox` is
    /// taken then.
    #[serde(default)]
    pub mail: Vec<crate::protocol::Mail>,
    /// Messages typed in that their agent has not taken yet: watched on,
    /// and still outstanding should the server crash.
    #[serde(default)]
    pub typed: Vec<TypedMail>,
    /// The panes whose agent was picked up again after a crash and has not
    /// shown that it is ready: their mail waits on.
    #[serde(default)]
    pub coming_back: Vec<PaneId>,
    /// Who messaged whom, for the orchestration view.
    #[serde(default)]
    pub mail_log: Vec<crate::protocol::MailNote>,
    /// Bees' stops the keeper here has not been told of yet (`App::pings`).
    #[serde(default)]
    pub pings: Vec<crate::protocol::Ping>,
    /// Agents brought back at boot as their shell only, waiting for the
    /// first client to be picked up again: agent and line by pane.
    #[serde(default)]
    pub resume_later: BTreeMap<PaneId, (String, String)>,
    #[serde(default)]
    pub resume_note: Option<String>,
    pub saved: Saved,
    pub panes: BTreeMap<PaneId, HandoverPane>,
}

/// A message typed into a pane whose agent has not taken it.
#[derive(Serialize, Deserialize)]
pub struct TypedMail {
    pub mail: crate::protocol::Mail,
    /// Whether that agent says which prompts it takes.
    pub speaks: bool,
}

/// A window moving to another session: its layout and its panes, whose
/// `fd` is the index into the descriptors sent along with it.
#[derive(Serialize, Deserialize)]
pub struct MovedWindow {
    /// Its number, kept if it is free there.
    #[serde(default)]
    pub number: u8,
    pub workspace: crate::workspace::Workspace,
    pub panes: BTreeMap<PaneId, MovedPane>,
    /// The receiving session was started for it: its first shell goes.
    pub fresh: bool,
}

#[derive(Serialize, Deserialize)]
pub struct MovedPane {
    pub pane: HandoverPane,
    pub name: Option<String>,
    pub session: Option<String>,
    /// Its notepad goes along to the other session.
    #[serde(default)]
    pub notes: Vec<crate::persist::Note>,
}

#[derive(Serialize, Deserialize)]
pub struct HandoverClient {
    pub fd: RawFd,
    /// The size of its terminal.
    pub size: (u16, u16),
    pub caps: Caps,
    /// The window it showed; 0 for servers from before.
    #[serde(default)]
    pub workspace: u8,
}

#[derive(Serialize, Deserialize)]
pub struct HandoverPane {
    /// The master side of the pane's pty.
    pub fd: RawFd,
    pub pid: u32,
    pub rows: u16,
    pub cols: u16,
    /// The history as text and the screen as escape codes, to fill the new
    /// terminal state with.
    pub history: String,
    pub screen: Vec<u8>,
    pub reported: Option<AgentState>,
    /// Why the agent failed, see `Pane::failure`.
    #[serde(default)]
    pub failure: Option<String>,
    /// What the agent asked, see `Pane::asked`: no hook says it again while
    /// it waits.
    #[serde(default)]
    pub asked: Vec<crate::conversation::Asks>,
    /// The last of it, as 0.21.228 handed it over.
    #[serde(default, skip_serializing)]
    pub asks: Option<crate::conversation::Asks>,
    /// The agent's transcript, see `Pane::transcript`.
    #[serde(default)]
    pub transcript: Option<PathBuf>,
    /// The turns its agent ended, see `Pane::turns`.
    #[serde(default)]
    pub turns: u64,
    /// See `Pane::failed_turn`.
    #[serde(default)]
    pub failed_turn: Option<u64>,
    /// The terminal title the program set, see `Pane::title`.
    #[serde(default)]
    pub title: Option<String>,
    /// The agent on another machine the pane shows, see `Pane::remote`.
    #[serde(default)]
    pub remote: Option<(String, AgentState)>,
    /// Whether its agent fetches its messages itself, see
    /// `Pane::takes_mail`.
    #[serde(default)]
    pub takes_mail: bool,
    /// Mail handed to its agent that it has not shown it acted on, see
    /// `Pane::handed`. It travels, unlike `takes_mail`: losing it would
    /// mean losing a message, and carrying it can at worst deliver one
    /// twice — which is said out loud.
    #[serde(default)]
    pub handed: Vec<crate::protocol::Mail>,
    /// What tells which turn of a shared Codex server is this pane's. `None`
    /// from a server of before 0.21.229, which went by the environment: what its Codex
    /// hooks said may be another pane's.
    #[serde(default)]
    pub codex: Option<crate::codex_turn::Turns>,
    /// Where its reader stopped, `None` from a server before that said so.
    #[serde(default, deserialize_with = "if_readable")]
    pub cut: Option<crate::pane::Cut>,
    /// The rows of history there were. Rows above count from the first of
    /// them, and the next server may make more or fewer of `history`.
    #[serde(default)]
    pub history_rows: usize,
    /// Its images. They do not go along when a window moves to another
    /// session, which has given their ids to images of its own.
    #[serde(default, deserialize_with = "if_readable")]
    pub images: Option<crate::graphics::handed::Handed>,
}

impl Handover {
    /// Everything but the images and what has come of one.
    fn drop_images(&mut self) {
        for pane in self.panes.values_mut() {
            if let Some(images) = &mut pane.images {
                images.drop_images();
            }
            if let Some(cut) = &mut pane.cut {
                cut.shorten(MOST_CUT);
            }
        }
    }

    /// Gives `write` the handover. Should that fail the images stay behind:
    /// they may be what there is no room for, and an update goes on without.
    fn write(&mut self, mut write: impl FnMut(&[u8]) -> io::Result<()>) -> Result<()> {
        let Err(e) = write(&serde_json::to_vec(self)?) else {
            return Ok(());
        };
        eprintln!("update: the handover cannot be written, again without images: {e}");
        self.drop_images();
        Ok(write(&serde_json::to_vec(self)?)?)
    }
}

impl HandoverPane {
    /// What its agent asked, as far as it can be told.
    pub fn asked(&self) -> Vec<crate::conversation::Asks> {
        // What 0.21.228 cut it did not say.
        let before = self.asks.iter().filter(|asks| !asks.may_be_cut());
        self.asked.iter().chain(before).cloned().collect()
    }
}

/// Keeps what the panes' readers have the start of to `most` bytes in the
/// file together. A program can have one of them read up to 64 MiB, and as
/// control characters that is six times as much there.
pub fn shorten_begun(panes: &mut BTreeMap<PaneId, HandoverPane>, most: usize) {
    let mut left = most;
    for (id, pane) in panes {
        let Some(cut) = &mut pane.cut else { continue };
        let room = cut.room();
        if room <= left {
            left -= room;
            continue;
        }
        eprintln!("update: pane {id} is in the middle of too long a command, it is dropped");
        cut.shorten(0);
        if let Some(images) = &mut pane.images {
            images.drop_unfinished();
        }
    }
}

/// What a pane can go on without: another version may have written it in a
/// way not known here, which is not worth a session.
fn if_readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    from: D,
) -> Result<Option<T>, D::Error> {
    let written = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(written).unwrap_or_else(|e| {
        eprintln!("update: part of a pane is left behind, it cannot be read: {e}");
        None
    }))
}

/// Bytes as a string, one character each: JSON has them as a list of
/// numbers otherwise, which takes four times the room.
pub mod as_text {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], to: S) -> Result<S::Ok, S::Error> {
        let text: String = bytes.iter().copied().map(char::from).collect();
        to.serialize_str(&text)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<u8>, D::Error> {
        String::deserialize(from).map(|text| bytes(&text))
    }

    /// How long `bytes` get in the file: JSON has six characters for one
    /// control character.
    pub fn room(bytes: &[u8]) -> usize {
        let room = |&b: &u8| match b {
            0..=0x1f => 6,
            b'"' | b'\\' | 0x80.. => 2,
            _ => 1,
        };
        bytes.iter().map(room).sum()
    }

    /// A character no byte was written as is not worth losing a session for.
    pub(super) fn bytes(text: &str) -> Vec<u8> {
        text.chars()
            .map(|c| u8::try_from(c).unwrap_or(b'?'))
            .collect()
    }
}

/// `as_text` for bytes that may not be there.
pub mod as_text_if_any {
    use serde::{Deserialize, Deserializer, Serializer};

    #[expect(clippy::ref_option, reason = "what serde calls it with")]
    pub fn serialize<S: Serializer>(bytes: &Option<Vec<u8>>, to: S) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(bytes) => super::as_text::serialize(bytes, to),
            None => to.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Vec<u8>>, D::Error> {
        let text = Option::<String>::deserialize(from)?;
        Ok(text.map(|text| super::as_text::bytes(&text)))
    }
}

/// The handover left by the server this process was before, if any. The
/// file is removed, so a crash later does not pick it up again.
pub fn take() -> Option<Handover> {
    let path = PathBuf::from(std::env::var_os(ENV)?);
    // SAFETY: called first thing in the server, before any thread starts.
    unsafe { std::env::remove_var(ENV) };
    let text = fs::read_to_string(&path);
    let _ = fs::remove_file(&path);
    match text
        .map_err(anyhow::Error::from)
        .and_then(|text| serde_json::from_str(&text).context("the handover file is broken"))
    {
        Ok(handover) => Some(handover),
        Err(e) => {
            eprintln!("update: cannot read {}: {e:#}", path.display());
            None
        }
    }
}

/// Writes `handover` next to the socket, lets its descriptors survive the
/// exec and becomes `exe`. Returns only when that fails, with everything
/// as it was.
pub fn exec(exe: &Path, socket: &Path, handover: &mut Handover) -> anyhow::Error {
    let path = socket.with_extension("upgrade.json");
    let fds: Vec<RawFd> = handover
        .panes
        .values()
        .map(|p| p.fd)
        .chain([handover.listener])
        .chain(handover.clients.iter().map(|c| c.fd))
        .collect();
    let result = (|| -> Result<()> {
        if !exe.is_file() {
            bail!("{} does not exist", exe.display());
        }
        handover.write(|json| {
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?
                .write_all(json)
        })?;
        for &fd in &fds {
            set_cloexec(fd, false)?;
        }
        Ok(())
    })();
    let error = match result {
        Ok(()) => anyhow::Error::from(
            Command::new(exe)
                .arg("server")
                .env(ENV, &path)
                // It may have been renamed since it started.
                .env("IMKR_SESSION", crate::protocol::session_name())
                .exec(),
        )
        .context(format!("cannot run {}", exe.display())),
        Err(e) => e,
    };
    for &fd in &fds {
        let _ = set_cloexec(fd, true);
    }
    let _ = fs::remove_file(&path);
    error
}

pub fn set_cloexec(fd: RawFd, on: bool) -> io::Result<()> {
    // SAFETY: plain fcntl on a descriptor this process owns.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        let flags = if on {
            flags | libc::FD_CLOEXEC
        } else {
            flags & !libc::FD_CLOEXEC
        };
        if libc::fcntl(fd, libc::F_SETFD, flags) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// A pty master taken over from the server before, which portable-pty
/// cannot open from a descriptor.
pub struct AdoptedMaster {
    file: File,
}

impl AdoptedMaster {
    /// # Safety
    /// `fd` must be an open pty master that nothing else owns.
    pub unsafe fn from_raw_fd(fd: RawFd) -> Self {
        // Descriptors of this process close on the next exec, as those
        // portable-pty opens do.
        let _ = set_cloexec(fd, true);
        Self {
            // SAFETY: see above.
            file: unsafe { File::from_raw_fd(fd) },
        }
    }
}

impl MasterPty for AdoptedMaster {
    fn resize(&self, size: PtySize) -> Result<(), anyhow::Error> {
        let ws = libc::winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: size.pixel_width,
            ws_ypixel: size.pixel_height,
        };
        // SAFETY: TIOCSWINSZ reads a winsize.
        if unsafe { libc::ioctl(self.file.as_raw_fd(), libc::TIOCSWINSZ, &ws) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    fn get_size(&self) -> Result<PtySize, anyhow::Error> {
        // SAFETY: TIOCGWINSZ writes a winsize, which is plain data.
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: TIOCGWINSZ writes a winsize, which is plain data.
        if unsafe { libc::ioctl(self.file.as_raw_fd(), libc::TIOCGWINSZ, &mut ws) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(PtySize {
            rows: ws.ws_row,
            cols: ws.ws_col,
            pixel_width: ws.ws_xpixel,
            pixel_height: ws.ws_ypixel,
        })
    }

    fn try_clone_reader(&self) -> Result<Box<dyn io::Read + Send>, anyhow::Error> {
        Ok(Box::new(self.file.try_clone()?))
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>, anyhow::Error> {
        Ok(Box::new(self.file.try_clone()?))
    }

    fn process_group_leader(&self) -> Option<libc::pid_t> {
        // SAFETY: tcgetpgrp only reads.
        match unsafe { libc::tcgetpgrp(self.file.as_raw_fd()) } {
            pid if pid > 0 => Some(pid),
            _ => None,
        }
    }

    fn as_raw_fd(&self) -> Option<RawFd> {
        Some(self.file.as_raw_fd())
    }

    fn tty_name(&self) -> Option<PathBuf> {
        None
    }
}

/// A pane's process started by the server before. It is still a child of
/// this process, the exec kept the pid.
#[derive(Debug, Clone)]
pub struct AdoptedChild {
    pid: u32,
}

impl AdoptedChild {
    pub fn new(pid: u32) -> Self {
        Self { pid }
    }

    fn wait_pid(&self, flags: libc::c_int) -> io::Result<Option<ExitStatus>> {
        let mut status = 0;
        // SAFETY: waitpid on our own child.
        match unsafe { libc::waitpid(self.pid as libc::pid_t, &raw mut status, flags) } {
            0 => Ok(None),
            -1 => {
                let e = io::Error::last_os_error();
                // Reaped already, e.g. by an earlier wait.
                if e.raw_os_error() == Some(libc::ECHILD) {
                    Ok(Some(ExitStatus::with_exit_code(0)))
                } else {
                    Err(e)
                }
            }
            _ if libc::WIFEXITED(status) => Ok(Some(ExitStatus::with_exit_code(
                u32::try_from(libc::WEXITSTATUS(status)).unwrap_or(1),
            ))),
            _ => Ok(Some(ExitStatus::with_exit_code(1))),
        }
    }
}

impl ChildKiller for AdoptedChild {
    /// SIGHUP, as closing a terminal does, and SIGKILL if that does not end
    /// it within a moment. Same as portable-pty.
    fn kill(&mut self) -> io::Result<()> {
        let pid = self.pid as libc::pid_t;
        // SAFETY: signals to our own child.
        if unsafe { libc::kill(pid, libc::SIGHUP) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for attempt in 0..5 {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(50));
            }
            if let Ok(Some(_)) = self.try_wait() {
                return Ok(());
            }
        }
        // SAFETY: as above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(self.clone())
    }
}

impl Child for AdoptedChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.wait_pid(libc::WNOHANG)
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        Ok(self
            .wait_pid(0)?
            .unwrap_or_else(|| ExitStatus::with_exit_code(0)))
    }

    fn process_id(&self) -> Option<u32> {
        Some(self.pid)
    }
}

/// A pane's process that came from another session: someone else's child.
/// It is reached through a `platform::ProcessHandle`, so a signal does not
/// hit another process that got its pid after it ended (see there for how
/// sure that is on each system).
#[derive(Debug, Clone)]
pub struct ForeignChild {
    pid: u32,
    handle: Option<std::sync::Arc<crate::platform::ProcessHandle>>,
}

impl ForeignChild {
    pub fn new(pid: u32) -> Self {
        let handle = crate::platform::ProcessHandle::open(pid).map(std::sync::Arc::new);
        Self { pid, handle }
    }

    /// Whether the process ended, waiting up to `timeout` ms (-1: forever).
    /// Without a handle it counts as ended: nothing safe can be done with it.
    fn ended(&self, timeout: libc::c_int) -> bool {
        self.handle
            .as_ref()
            .is_none_or(|handle| handle.ended(timeout))
    }

    fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        self.handle
            .as_ref()
            .map_or(Ok(()), |handle| handle.signal(signal))
    }
}

impl ChildKiller for ForeignChild {
    /// SIGHUP, and SIGKILL if that does not end it within a moment.
    fn kill(&mut self) -> io::Result<()> {
        if self.ended(0) {
            return Ok(());
        }
        self.signal(libc::SIGHUP)?;
        if !self.ended(250) {
            self.signal(libc::SIGKILL)?;
        }
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(self.clone())
    }
}

impl Child for ForeignChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(self.ended(0).then(|| ExitStatus::with_exit_code(0)))
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        self.ended(-1);
        Ok(ExitStatus::with_exit_code(0))
    }

    fn process_id(&self) -> Option<u32> {
        Some(self.pid)
    }
}

/// The bytes that bring a fresh terminal state back to `history` above the
/// screen `screen`: the history lines, pushed off a screen of `rows` rows,
/// then the screen itself.
pub fn replay(history: &str, screen: &[u8], rows: u16) -> Vec<u8> {
    let mut out = Vec::new();
    if !history.is_empty() {
        for line in history.split('\n') {
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        // Every history line off the screen, and not one more.
        out.extend(std::iter::repeat_n(
            b'\n',
            usize::from(rows.saturating_sub(1)),
        ));
    }
    out.extend_from_slice(b"\x1b[H\x1b[2J");
    out.extend_from_slice(screen);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handover as 0.21.228 writes it, of one pane.
    fn from_before() -> serde_json::Value {
        serde_json::json!({
            "listener": 3, "client": null, "screen": [80, 24], "caps": Caps::default(),
            "focus_mode": false,
            "saved": { "version": 1, "active": 1, "workspaces": {}, "panes": {} },
            "panes": { "0": {
                "fd": 4, "pid": 5, "rows": 24, "cols": 80, "history": "", "screen": [104, 105],
                "reported": null,
            } },
        })
    }

    /// A handover with an image, one in part and a command in part.
    fn with_images() -> Handover {
        let mut graphics = crate::graphics::PaneGraphics::default();
        graphics.enabled = true;
        for body in ["a=t,i=1,f=24,s=1,v=1;AAAA", "a=t,i=2,f=24,s=1,v=1,m=1;AAAA"] {
            graphics.handle(body.as_bytes(), (0, 0));
        }
        let images = crate::graphics::handed::hand_over(&[(&graphics, 0)], usize::MAX);
        let mut cut = crate::pane::Cut::default();
        cut.graphics.feed(b"\x1b_G");
        cut.graphics.feed(&vec![b'A'; MOST_CUT + 1]);
        let mut handover: Handover = serde_json::from_value(from_before()).unwrap();
        let pane = handover.panes.get_mut(&0).unwrap();
        pane.cut = Some(cut);
        pane.images = images.0.into_iter().next();
        handover
    }

    /// No room for the images does not stop an update.
    #[test]
    fn a_handover_that_cannot_be_written_goes_without_images() {
        let whole = serde_json::to_vec(&with_images()).unwrap().len();
        let mut written = Vec::new();
        let mut room_for = |most: usize| {
            with_images().write(|json| {
                written = json.to_vec();
                if json.len() > most {
                    return Err(io::ErrorKind::StorageFull.into());
                }
                Ok(())
            })
        };
        room_for(whole).unwrap();
        assert!(room_for(100).is_err());
        room_for(whole - 1).unwrap();
        let next: Handover = serde_json::from_slice(&written).unwrap();
        let pane = &next.panes[&0];
        let graphics = pane.images.as_ref().unwrap().graphics(0, 0);
        assert!(graphics.enabled);
        assert_eq!(graphics.known().len(), 0);
        // The rest of the command is still no text, nor part of an image.
        let mut scanner = pane.cut.clone().unwrap().graphics;
        assert_eq!(scanner.room(), 0);
        let rest = scanner.feed(b"AAAA\x1b\\text");
        let text = crate::graphics::Chunk::Text(b"text".to_vec());
        assert_eq!((rest.len(), rest.last()), (2, Some(&text)));
    }

    /// What a pane is in the middle of may be as large as all images.
    #[test]
    fn what_has_begun_in_all_panes_together_is_bounded() {
        let mut panes = BTreeMap::new();
        for id in 0..3 {
            let mut pane = with_images().panes.remove(&0).unwrap();
            let cut = pane.cut.as_mut().unwrap();
            cut.graphics.feed(&vec![1; 10_000]);
            cut.copies.feed(b"\x1b]52;c;QUJD");
            panes.insert(id, pane);
        }
        let room = panes[&0].cut.as_ref().unwrap().room();
        let written = |cut: &Option<crate::pane::Cut>| serde_json::to_vec(cut).unwrap().len();
        let size = written(&panes[&0].cut);
        assert!((room..room + 400).contains(&size), "{room}, written {size}");

        shorten_begun(&mut panes, 2 * room);
        let known = |id| {
            panes[&id]
                .images
                .as_ref()
                .unwrap()
                .graphics(0, 0)
                .known()
                .len()
        };
        assert_eq!([0, 1, 2].map(known), [2, 2, 1]);
        assert!(written(&panes[&1].cut) == size && written(&panes[&2].cut) < 400);
        // The rest of it is no text, and ends no image.
        let pane = panes.remove(&2).unwrap();
        let mut graphics = pane.images.unwrap().graphics(0, 0);
        for chunk in pane.cut.unwrap().graphics.feed(b"AAAA\x1b\\text") {
            match chunk {
                crate::graphics::Chunk::Graphics(body) => drop(graphics.handle(&body, (0, 0))),
                crate::graphics::Chunk::Text(text) => assert_eq!(text, b"text"),
            }
        }
        assert!(graphics.fresh.is_empty() && graphics.replies.len() == 1);
    }

    /// Images another version wrote in a way not known here are not worth a
    /// session.
    #[test]
    fn images_that_cannot_be_read_stay_behind() {
        let written = serde_json::to_value(with_images()).unwrap();
        for (part, field) in [("images", "kept"), ("cut", "graphics")] {
            let mut handover = written.clone();
            handover["panes"]["0"][part][field] = serde_json::json!([{ "later": true }]);
            let read: Handover = serde_json::from_value(handover).unwrap();
            let pane = &read.panes[&0];
            assert_eq!(pane.screen, b"hi");
            assert_eq!(pane.images.is_some(), part != "images");
            assert_eq!(pane.cut.is_some(), part != "cut");
        }
    }

    /// Both ways: this server takes over from 0.21.228, and that one, which
    /// reads only the fields it knows, from this.
    #[test]
    fn a_handover_goes_from_and_to_a_version_without_images() {
        let old: Handover = serde_json::from_value(from_before()).unwrap();
        let pane = &old.panes[&0];
        assert!(pane.images.is_none() && pane.cut.is_none());
        assert_eq!(pane.screen, b"hi");

        let new = serde_json::to_value(with_images()).unwrap();
        let before = from_before();
        for (key, value) in before["panes"]["0"].as_object().unwrap() {
            assert_eq!(&new["panes"]["0"][key], value, "{key}");
        }
    }

    #[test]
    fn replay_restores_history_and_screen() {
        let mut old = crate::term::Parser::new(3, 20, 100);
        for i in 0..8 {
            old.process(format!("line {i}\r\n").as_bytes());
        }
        old.process(b"\x1b[31mred\x1b[m prompt");

        // What the server hands over: the history as text, the screen as
        // escape codes.
        old.screen_mut().set_scrollback(usize::MAX);
        let history_len = old.screen().scrollback();
        old.screen_mut().set_scrollback(0);
        let history: Vec<String> = (0..history_len).map(|i| format!("line {i}")).collect();
        let screen = old.screen().state_formatted();

        let mut new = crate::term::Parser::new(3, 20, 100);
        new.process(&replay(&history.join("\n"), &screen, 3));
        assert_eq!(new.screen().contents(), old.screen().contents());
        assert_eq!(
            new.screen().cursor_position(),
            old.screen().cursor_position()
        );
        assert_eq!(
            new.screen().cell(2, 0).unwrap().fgcolor(),
            crate::term::Color::Idx(1)
        );
        new.screen_mut().set_scrollback(usize::MAX);
        assert_eq!(new.screen().scrollback(), history_len);
        assert!(new.screen().contents().starts_with("line 0"));
    }

    #[test]
    fn adopted_child_waits_and_kills() {
        // Waited on through the adopted child, not this handle.
        #[allow(clippy::zombie_processes)]
        let child = Command::new("sleep").arg("30").spawn().unwrap();
        let mut adopted = AdoptedChild::new(child.id());
        assert!(adopted.try_wait().unwrap().is_none());
        adopted.kill().unwrap();
        assert!(adopted.wait().is_ok());
    }
}
