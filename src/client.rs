//! The client: forwards every event of its surface, a terminal as a rule,
//! to the server and writes whatever the server renders to it.

use crate::locks::Recover;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use crossterm::event::{EnableBracketedPaste, Event};
use crossterm::execute;
use crossterm::terminal::{Clear, ClearType};

use crate::platform::timeout_set;
use crate::protocol::{
    Caps, ClientMsg, Origin, Request, ServerMsg, SessionInfo, session_socket, socket_path,
};
use crate::reconnect::{Away, Back, Ending, News, Tries, reconnect};
use crate::surface::{Surface, Terminal};

/// How a client session ended.
enum Outcome {
    Detached,
    Exited,
    ConnectionLost,
    /// It broke again before the session was told how long it was away.
    LostUntold(Away),
    /// The server sent the client on to another session.
    Switch(String),
}

/// Where the input thread sends the user's events. Swapped when switching
/// sessions.
enum Line {
    /// Nowhere yet.
    None,
    /// To the session shown now.
    Up(Box<dyn Write + Send>),
    /// To `reconnect`, as the machine shown is out of reach, or to `moved`.
    Down(mpsc::Sender<News>),
}

impl Line {
    /// The way to the session, if there is one now.
    fn server(&mut self) -> Option<&mut Box<dyn Write + Send>> {
        match self {
            Line::Up(server) => Some(server),
            Line::None | Line::Down(_) => None,
        }
    }
}

/// Another machine, and the address noted for its name.
type Way = Option<(String, Option<crate::machines::Route>)>;

/// The way to `host` as it is now (`None`: this machine). A machine says
/// itself where it is, so its name alone could lead to another one.
fn way_to(host: Option<&str>) -> Way {
    host.map(|host| (host.to_owned(), crate::machines::noted_route(host)))
}

/// The machine reached by `from`, if its server moves the client away from
/// it by sending it `to` another: the user is asked first (`moved`).
fn sent_off(from: &Way, to: &Way) -> Option<String> {
    let (host, _) = from.as_ref().filter(|_| from != to)?;
    Some(host.clone())
}

/// The way to a server: its socket here, or `imkr proxy` on another
/// machine, reached through ssh.
pub struct Conn {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// The ssh process, ended with the connection.
    ssh: Option<Child>,
    /// The server's socket, when it is on this machine.
    socket: Option<PathBuf>,
    /// The connection to it, hung up with this one.
    stream: Option<UnixStream>,
}

impl Conn {
    /// The way to the server behind `stream`, connected to `socket`. macOS
    /// does not say where a stream went once the server hung up.
    pub fn local(stream: UnixStream, socket: &Path) -> Result<Self> {
        Ok(Conn {
            socket: Some(socket.to_owned()),
            stream: Some(stream.try_clone()?),
            writer: Box::new(stream.try_clone()?),
            reader: Box::new(stream),
            ssh: None,
        })
    }

    /// Runs `imkr proxy` on `host` through ssh, for session `session` or
    /// the default one there, started if needed with `start`. Asks for a
    /// password or host key on the terminal if ssh must.
    pub fn remote(host: &str, session: Option<&str>, start: bool) -> Result<Self> {
        let patience = crate::machines::patience(host);
        let conn = Conn::through(proxy_on(host, session, start, patience)?, None).map_err(|e| {
            match &e {
                // The login shell's "command not found".
                Unreached::Ended {
                    code: Some(127), ..
                } => NotInstalled(host.to_owned()).into(),
                Unreached::Ended { said, .. } if said.is_empty() => {
                    anyhow::anyhow!("could not reach imkr on {host}")
                }
                _ => anyhow::anyhow!("could not reach imkr on {host}: {e}"),
            }
        })?;
        remember_host(host);
        Ok(conn)
    }

    /// Reaches session `session` on `host` again after the connection broke.
    /// Starts nothing there and asks nothing here: the terminal shows
    /// the session still.
    fn remote_again(host: &str, session: &str) -> Result<Self, Unreached> {
        let ssh = proxy_on(host, Some(session), false, &AGAIN)
            .map_err(|e| Unreached::NoSsh(io::Error::other(e)))?;
        Conn::through(ssh, Some(ANSWER_WITHIN))
    }

    /// Runs `ssh`, a `proxy_on`, and waits until the proxy there reached the
    /// server, at most `within`.
    fn through(mut ssh: Command, within: Option<Duration>) -> Result<Self, Unreached> {
        let mut ssh = ssh
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(Unreached::NoSsh)?;
        let reader = ssh.stdout.take().expect("piped");
        let writer = ssh.stdin.take().expect("piped");
        let errors = collect(ssh.stderr.take().expect("piped"));
        let reader = match ready(reader, within) {
            Ready::Yes(reader) => reader,
            Ready::No => {
                let code = ssh.wait().ok().and_then(|status| status.code());
                let said = errors.recv_timeout(SAID_WITHIN).unwrap_or_default();
                let said = said.trim();
                let said = said.strip_prefix("Error: ").unwrap_or(said).to_owned();
                return Err(Unreached::Ended { code, said });
            }
            Ready::Late => {
                let _ = ssh.kill();
                let _ = ssh.wait();
                return Err(Unreached::Silent);
            }
        };
        Ok(Conn {
            reader: Box::new(reader),
            writer: Box::new(writer),
            ssh: Some(ssh),
            socket: None,
            stream: None,
        })
    }
}

/// How long a server that hangs up without a word is tried again.
const UNHEARD_FOR: Duration = Duration::from_secs(5);

/// The pause before each of these tries but the first.
const UNHEARD_PAUSE: Duration = Duration::from_millis(100);

/// A server on this machine that has not said anything yet. One that becomes
/// another binary (`imkr update`) hands over the clients it knows; who came
/// while it waited for the others to be written out is hung up on, and the
/// binary after it answers on the same socket.
struct Unheard {
    socket: PathBuf,
    /// When to give up, once it hung up for the first time.
    until: Option<Instant>,
}

impl Unheard {
    fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            until: None,
        }
    }

    /// Another connection after it hung up, `None` when it is gone or did so
    /// for too long. Starts no server.
    fn again(&mut self) -> Option<Conn> {
        match self.until {
            None => self.until = Some(Instant::now() + UNHEARD_FOR),
            Some(until) if Instant::now() >= until => return None,
            Some(_) => thread::sleep(UNHEARD_PAUSE),
        }
        let stream = UnixStream::connect(&self.socket).ok()?;
        Conn::local(stream, &self.socket).ok()
    }
}

/// ssh's options for reaching a machine again. Nobody answers a question,
/// and the connection is one of its own: a shared one may have died with
/// the network and would hold the try up. ssh takes the first value it is
/// given, so these go before `machines::ssh_to`.
const AGAIN: [&str; 6] = [
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=5",
    "-o",
    "ControlPath=none",
];

/// How long a try to reach a machine again may take in all.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// The ssh command that runs `imkr proxy` on `host`, with `options` for ssh.
fn proxy_on(host: &str, session: Option<&str>, start: bool, options: &[&str]) -> Result<Command> {
    let mut args = Vec::new();
    if let Some(name) = session {
        args.extend(["-s", name]);
    }
    args.push("proxy");
    if start {
        args.push("--start");
    }
    // From a pane: the proxy there tells whether the session asked for
    // is this pane's own, also when `host` is this machine under
    // another name or address.
    let from = crate::protocol::own_server()
        .map(|own| format!("{} {}", crate::protocol::machine_id(), own.display()));
    let env: Vec<(&str, &str)> = from.iter().map(|f| (FROM_PANE_OF, f.as_str())).collect();
    let mut ssh = Command::new("ssh");
    ssh.args(["-C", "-T"])
        .args(options)
        .args(crate::machines::ssh_to(host)?)
        .arg(remote_command_with(&env, &args));
    Ok(ssh)
}

/// How long the end of ssh's messages may take once ssh is gone: something it
/// started can hold them open for as long as it runs.
const SAID_WITHIN: Duration = Duration::from_secs(1);

/// How much of ssh's messages is kept, from the start.
const SAID_KEPT: u64 = 16 * 1024;

/// Reads what ssh says, to be had once it ends. Read on past `SAID_KEPT`, or
/// ssh blocks once the pipe is full; nothing of it is shown while the
/// session is, the terminal belongs to imkr then.
fn collect(mut errors: ChildStderr) -> mpsc::Receiver<String> {
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let mut said = Vec::new();
        let _ = errors.by_ref().take(SAID_KEPT).read_to_end(&mut said);
        let _ = io::copy(&mut errors, &mut io::sink());
        let _ = tell.send(String::from_utf8_lossy(&said).into_owned());
    });
    told
}

/// What came of waiting for `PROXY_READY`.
enum Ready {
    /// It came; the protocol follows.
    Yes(ChildStdout),
    /// Something else, or the end.
    No,
    /// Nothing in the time given.
    Late,
}

/// Waits for the proxy to say it reached the server, before the protocol
/// starts, so a failure comes with ssh's or imkr's own message. On a thread
/// of its own, since a pipe is read without a time limit; killing ssh ends
/// it.
fn ready(mut reader: ChildStdout, within: Option<Duration>) -> Ready {
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let mut byte = [0u8; 1];
        let came = reader.read_exact(&mut byte).is_ok() && byte[0] == PROXY_READY;
        let _ = tell.send(if came { Ready::Yes(reader) } else { Ready::No });
    });
    match within {
        Some(within) => told.recv_timeout(within).unwrap_or(Ready::Late),
        None => told.recv().unwrap_or(Ready::No),
    }
}

/// Why `imkr proxy` on another machine was not reached.
#[derive(Debug)]
pub enum Unreached {
    /// ssh did not start.
    NoSsh(io::Error),
    /// ssh ended, with what it or imkr there said.
    Ended { code: Option<i32>, said: String },
    /// Nothing came in time.
    Silent,
}

/// What ssh says when the machine was reached and the login refused. Tried
/// again, it would be refused again, and a machine that counts refused
/// logins (fail2ban) shuts this one out.
const REFUSALS: [&str; 3] = [
    "Permission denied",
    "Too many authentication failures",
    "Host key verification failed",
];

impl Unreached {
    /// Whether the machine may just be out of reach for now. Not when it
    /// answered (255 is ssh's own code), and not when ssh needs the user.
    pub fn worth_another_try(&self) -> bool {
        match self {
            Unreached::NoSsh(_) => false,
            Unreached::Silent => true,
            Unreached::Ended { code, said } => {
                matches!(code, Some(255) | None) && !REFUSALS.iter().any(|r| said.contains(r))
            }
        }
    }
}

impl std::fmt::Display for Unreached {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Unreached::NoSsh(e) => write!(f, "could not run ssh: {e}"),
            Unreached::Ended { said, .. } => f.write_str(said),
            Unreached::Silent => write!(f, "no answer within {} s", ANSWER_WITHIN.as_secs()),
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(ssh) = &mut self.ssh {
            let _ = ssh.kill();
            let _ = ssh.wait();
        }
        // The input thread may still write to a server that reads nothing
        // any more: that fails now, or the client would wait for it.
        if let Some(stream) = &self.stream {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// A machine in the user's Tailscale network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailnetPeer {
    /// Its `MagicDNS` name, which ssh reaches it by.
    pub name: String,
    pub online: bool,
    pub os: String,
}

/// The other machines of the Tailscale network this one is in, from
/// `tailscale status --json`; empty without Tailscale.
pub fn tailnet_peers() -> Vec<TailnetPeer> {
    let Ok(output) = Command::new("tailscale")
        .args(["status", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let Ok(status) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return Vec::new();
    };
    parse_tailnet(&status)
}

fn parse_tailnet(status: &serde_json::Value) -> Vec<TailnetPeer> {
    let mut peers: Vec<TailnetPeer> = status["Peer"]
        .as_object()
        .into_iter()
        .flat_map(|peers| peers.values())
        .filter_map(|peer| {
            let name = peer["DNSName"]
                .as_str()
                .and_then(|dns| dns.split('.').next())
                .filter(|n| !n.is_empty())
                .or(peer["HostName"].as_str())?
                .to_lowercase();
            Some(TailnetPeer {
                name,
                online: peer["Online"].as_bool().unwrap_or(false),
                os: peer["OS"].as_str().unwrap_or_default().to_owned(),
            })
        })
        // Phones and the like run no imkr.
        .filter(|peer| matches!(peer.os.as_str(), "linux" | "macOS" | "freebsd" | ""))
        .collect();
    peers.sort_by(|a, b| a.name.cmp(&b.name));
    peers
}

/// imkr is not installed on this host.
#[derive(Debug)]
pub struct NotInstalled(pub String);

impl std::fmt::Display for NotInstalled {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "imkr is not installed on {}, `imkr hosts sync` installs it",
            self.0
        )
    }
}

impl std::error::Error for NotInstalled {}

/// For `error` from reaching `host`: if imkr is missing there, asks on
/// `surface` whether to install it, and does. Any other error stays.
fn offer_install(surface: &dyn Surface, host: &str, error: anyhow::Error) -> Result<()> {
    if error.downcast_ref::<NotInstalled>().is_none() || !surface.can_ask() {
        return Err(error);
    }
    let question =
        format!("imkr is not installed on {host}. Install the latest release there? [Y/n]");
    let Some(answer) = surface.ask(&question)? else {
        return Err(error);
    };
    if !matches!(answer.trim(), "" | "y" | "Y" | "yes" | "j" | "ja") {
        return Err(error);
    }
    install_on(host, true).map(|_| ())
}

/// The install script of the releases, run by a shell on another machine.
const INSTALL: &str = "u=https://raw.githubusercontent.com/bastianhenneberg/imkr/main/install.sh; \
     (curl --proto =https -fsSL $u 2>/dev/null || wget -qO- $u) | sh";

/// Installs the latest release on `host` through ssh (into `~/.local/bin`),
/// its output shown if `show`, else only in the error. Gives back the
/// `wabe:` line install.sh printed there when not shown.
pub fn install_on(host: &str, show: bool) -> Result<String> {
    let mut ssh = Command::new("ssh");
    ssh.args(["-T", "-o", "ConnectTimeout=10"])
        .args(crate::machines::ssh_to(host)?)
        .arg(format!("exec \"${{SHELL:-sh}}\" -lc '{INSTALL}'"))
        .stdin(Stdio::null());
    if show {
        if !ssh.status().context("could not run ssh")?.success() {
            bail!("installing imkr on {host} failed");
        }
        return Ok(String::new());
    }
    let output = ssh.output().context("could not run ssh")?;
    let said = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        bail!("installing failed: {}", said.trim());
    }
    Ok(wabe_lines(&said))
}

/// The `wabe:` lines of what an install or upgrade printed, joined.
pub fn wabe_lines(said: &str) -> String {
    said.lines()
        .filter(|line| line.starts_with("wabe:"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// What `installed_on` runs there; `imkr gate` lets it through as it is.
pub const INSTALLED_CHECK: &str =
    "exec \"${SHELL:-sh}\" -lc 'PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH; command -v imkr'";

/// Whether `host` has imkr, without prompting; an error if it cannot be
/// reached.
pub fn installed_on(host: &str) -> Result<bool> {
    let status = Command::new("ssh")
        .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
        .args(crate::machines::ssh_to(host)?)
        .arg(INSTALLED_CHECK)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("could not run ssh")?;
    match status.code() {
        Some(0) => Ok(true),
        Some(255) | None => bail!("not reachable"),
        Some(_) => Ok(false),
    }
}

/// Written by `imkr proxy` once it is connected to the server.
const PROXY_READY: u8 = 0x06;

/// The shell command that runs `imkr args...` on another machine through
/// ssh: in a login shell for the profile's PATH, with ~/.cargo/bin and
/// ~/.local/bin added, which are often only on the PATH of interactive
/// shells. `args` are session names and fixed words, nothing to quote.
pub fn remote_command(args: &[&str]) -> String {
    remote_command_with(&[], args)
}

/// `remote_command` with environment variables set for imkr there, which
/// an older imkr ignores.
pub fn remote_command_with(env: &[(&str, &str)], args: &[&str]) -> String {
    // Each word quoted here: `--from "the user at laptop"` arrived as four
    // words, and the message for pane "user" failed.
    let words: Vec<String> = args.iter().map(|w| sh_quote(w)).collect();
    let vars = env.iter().fold(String::new(), |mut vars, (key, value)| {
        use std::fmt::Write as _;
        let _ = write!(vars, "{key}={} ", sh_quote(value));
        vars
    });
    let command = format!(
        "PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH {vars}exec imkr {}",
        words.join(" ")
    );
    format!("exec \"${{SHELL:-sh}}\" -lc {}", sh_quote(&command))
}

/// `word` as one word for sh, quoted when needed.
pub fn sh_quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// One client: what it shows a session on, and which one it is now.
struct Client {
    surface: Arc<dyn Surface>,
    /// Which client this is, see `Caps::client`.
    id: String,
    /// The machine the client shows a session of, `None` for this one. Read
    /// by `caps`, which tells a server on another machine where the client is.
    host: Mutex<Option<String>>,
    /// The session shown, for coming back to it after an update.
    session: Mutex<String>,
    line: Mutex<Line>,
    /// The last `ServerMsg::Mark` the session has no answer to yet.
    marked: Mutex<Option<u32>>,
}

impl Client {
    fn new(surface: Arc<dyn Surface>, host: Option<&str>, session: &str) -> Self {
        Self {
            surface,
            id: crate::persist::new_session_id(),
            host: Mutex::new(host.map(str::to_owned)),
            session: Mutex::new(session.to_owned()),
            line: Mutex::new(Line::None),
            marked: Mutex::new(None),
        }
    }

    /// Answers the last `Mark`, and with it those before. Waits for the line,
    /// and for a server that reads nothing.
    fn confirm(&self) {
        let mut line = self.line.lock_ok();
        let mark = self.marked.lock_ok().take();
        if let Some((mark, server)) = mark.zip(line.server()) {
            // If it cannot be told, the next read says so.
            let _ = ClientMsg::Marked(mark).write_to(server);
        }
    }

    /// `host:session`, or `session` on this machine.
    fn place(&self) -> String {
        let session = self.session.lock_ok().clone();
        match &*self.host.lock_ok() {
            Some(host) => format!("{host}:{session}"),
            None => session,
        }
    }
}

/// Set for a client that started itself again after its binary was
/// replaced: the place it showed, `host:session` or `session`.
pub const REEXEC: &str = "IMKR_REEXEC";

/// For a client started by `Terminal::follow_update`: where it is to go back to.
pub fn reexec_target() -> Option<Remote> {
    let target = std::env::var(REEXEC).ok()?;
    // SAFETY: called first in main, before any thread starts.
    unsafe { std::env::remove_var(REEXEC) };
    let (host, name) = crate::protocol::split_target(&target);
    if let Some(host) = host {
        Some(Remote {
            host: host.to_owned(),
            session: Some(name.to_owned()),
        })
    } else {
        // SAFETY: as above.
        unsafe { std::env::set_var("IMKR_SESSION", name) };
        None
    }
}

/// The file of hosts `imkr --host` reached, one per line.
fn hosts_file() -> Result<std::path::PathBuf> {
    Ok(crate::persist::state_dir()?.join("hosts"))
}

/// The file naming the session used last, as `host:name` or `name`.
fn last_file() -> Result<std::path::PathBuf> {
    Ok(crate::persist::state_dir()?.join("last-session"))
}

/// Notes where the client is, for the next plain `imkr`.
fn remember_place(host: Option<&str>, name: &str) {
    let target = match host {
        Some(host) => format!("{host}:{name}"),
        None => name.to_owned(),
    };
    if let Ok(path) = last_file() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, target);
    }
}

/// Where the client was last: the host (`None`: this machine) and session.
fn last_place() -> Option<(Option<String>, String)> {
    let text = std::fs::read_to_string(last_file().ok()?).ok()?;
    let (host, name) = crate::protocol::split_target(text.trim());
    if !crate::protocol::valid_session_name(name) {
        return None;
    }
    let host = host.filter(|h| *h != crate::protocol::machine_name());
    Some((host.map(str::to_owned), name.to_owned()))
}

/// The session for a client that named none, on `host` (`None`: here):
/// one that runs there, and whether it was one — or a new one, named by
/// the user. Plain `imkr` and `imkr --host H` used to start `default`,
/// which then stood in every list.
fn unnamed_session(surface: &dyn Surface, host: Option<&str>) -> Result<(String, bool)> {
    let sessions = match host {
        Some(host) => remote_sessions(host)?,
        None => local_sessions(),
    };
    if let Some(running) = sessions.into_iter().find(SessionInfo::runs) {
        return Ok((running.name, true));
    }
    Ok((ask_session_name(surface, host, "")?, false))
}

/// The session here for a client whose last one is on a machine out of reach,
/// for `why`: one that runs, and whether it was one. A new one only under a
/// name the user gives knowing that: an empty session nobody asked for looks
/// as if the work in the other one were gone (#2085).
fn session_here_instead(surface: &dyn Surface, why: &str) -> Result<(String, bool)> {
    if let Some(running) = local_sessions().into_iter().find(SessionInfo::runs) {
        return Ok((running.name, true));
    }
    if !surface.can_ask() {
        bail!("{why}; no session runs on this machine either");
    }
    let name = ask_session_name(surface, None, &format!("{why}\n"))?;
    Ok((name, false))
}

/// Asks for the name of a new session on `host`, after saying `first`; this
/// directory's name is offered here. With nobody to ask that offer is taken,
/// or there is nothing to go on.
fn ask_session_name(surface: &dyn Surface, host: Option<&str>, first: &str) -> Result<String> {
    let place = host.unwrap_or("this machine");
    let offer = host.is_none().then(dir_session_name).flatten();
    if !surface.can_ask() {
        return offer.with_context(|| format!("no session runs on {place}: name one with -s NAME"));
    }
    let shown = offer.as_ref().map_or_default(|o| format!(" [{o}]"));
    let question = format!("No session runs on {place} yet. Name for a new one{shown}:");
    let mut before = first.to_owned();
    loop {
        let Some(line) = surface.ask(&format!("{before}{question}"))? else {
            bail!("no session name given");
        };
        let name = match line.trim() {
            "" => match &offer {
                Some(offer) => offer.clone(),
                None => continue,
            },
            name => name.to_owned(),
        };
        before = if !crate::protocol::valid_session_name(&name) {
            format!("{name:?}: letters, digits, - and _ only, up to 32\n")
        } else if let Err(why) = crate::persist::check_name(&name) {
            format!("{why}\n")
        } else {
            return Ok(name);
        };
    }
}

/// This directory's name as a session name, or `None` when nothing fits.
fn dir_session_name() -> Option<String> {
    let dir = std::env::current_dir().ok()?;
    let name: String = dir
        .file_name()?
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let name = name.trim_matches('-').to_owned();
    (crate::protocol::valid_session_name(&name) && !crate::persist::kept_name(&name))
        .then_some(name)
}

/// Forgets where the client was: that session is gone.
fn forget_place() {
    if let Ok(path) = last_file() {
        let _ = std::fs::remove_file(path);
    }
}

/// A session to go to when the shown one ends: one running on this machine
/// besides `but`, the one used last first — and when this machine has none
/// left, one on another machine. A machine without a session of its own is
/// a workplace like any other, so the client stays in imkr rather than
/// ending there.
fn next_running_session(but: Option<&str>) -> Option<(Option<String>, String)> {
    let running: Vec<String> = local_sessions()
        .into_iter()
        .filter(|s| s.dormant.is_none() && Some(s.name.as_str()) != but)
        .map(|s| s.name)
        .collect();
    let last = last_place();
    if let Some(name) = last
        .as_ref()
        .filter(|(host, _)| host.is_none())
        .map(|(_, name)| name)
        .filter(|name| running.contains(name))
    {
        return Some((None, name.clone()));
    }
    if let Some(name) = running.into_iter().next() {
        return Some((None, name));
    }
    // Nothing here any more: the other machines, the one visited last
    // first. One ssh per machine, and it stops at the first that answers
    // with a session.
    let hosts: Vec<String> = last
        .and_then(|(host, _)| host)
        .into_iter()
        .chain(crate::config::Config::load().0.hosts)
        .chain(remembered_hosts())
        .collect();
    let mut seen: Vec<String> = Vec::new();
    for host in hosts {
        if host == crate::protocol::machine_name() || seen.contains(&host) {
            continue;
        }
        seen.push(host.clone());
        let Ok(sessions) = remote_sessions(&host) else {
            continue;
        };
        // A machine without a session answers with a made-up `default`
        // that has no panes: that is not something to go to.
        if let Some(session) = sessions
            .into_iter()
            .find(|s| s.dormant.is_none() && !s.is_stand_in())
        {
            return Some((Some(host), session.name));
        }
    }
    None
}

/// Notes `host` for the session list, once it was reached.
pub fn remember_host(host: &str) {
    if remembered_hosts().iter().any(|h| h == host) {
        return;
    }
    crate::machines::note_way(host);
    change_hosts(|hosts| {
        if !hosts.iter().any(|h| h == host) {
            hosts.push(host.to_owned());
        }
    });
}

/// Changes the hosts remembered. Returns whether that made a difference.
fn change_hosts(change: impl FnOnce(&mut Vec<String>)) -> bool {
    let _lock = crate::machines::hosts_lock();
    let before = remembered_hosts();
    let mut hosts = before.clone();
    change(&mut hosts);
    if hosts == before {
        return false;
    }
    let mut lines = hosts.join("\n");
    if !lines.is_empty() {
        lines.push('\n');
    }
    if let Ok(path) = hosts_file() {
        let _ = crate::machines::write_whole(&path, lines.as_bytes());
    }
    true
}

/// Forgets `host` again, with its address. False if it was not
/// remembered.
pub fn forget_host(host: &str) -> bool {
    let was_one = change_hosts(|hosts| hosts.retain(|h| h != host));
    // After the host: one without its address would be asked by its bare name.
    crate::machines::forget_route(host);
    was_one
}

/// The hosts `imkr --host` reached before.
pub fn remembered_hosts() -> Vec<String> {
    hosts_file()
        .and_then(|path| Ok(std::fs::read_to_string(path)?))
        .map_or_default(|text| {
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect()
        })
}

/// The sessions on this machine: those running, then those stopped or
/// closed that can come back (`SessionInfo::dormant`).
pub fn local_sessions() -> Vec<SessionInfo> {
    let mut sessions: Vec<SessionInfo> = crate::protocol::sessions()
        .into_iter()
        .map(|name| {
            let mut info = SessionInfo {
                name: name.clone(),
                ..SessionInfo::default()
            };
            // A session that hangs is listed without its panes, after a
            // while: it must not hold up the list of all the others.
            let reply = session_socket(&name).and_then(|path| panes_at(&path));
            if let Ok(panes) = reply {
                let panes = panes.as_array().cloned().unwrap_or_default();
                let mut windows: Vec<u64> = panes
                    .iter()
                    .filter_map(|p| p["workspace"].as_u64())
                    .collect();
                windows.sort_unstable();
                windows.dedup();
                info.panes = panes.len();
                info.windows = windows.len();
                // Session-wide, carried on every pane of the reply like
                // the window's name; older servers send none.
                panes
                    .first()
                    .and_then(|p| p["by"].as_str())
                    .unwrap_or_default()
                    .clone_into(&mut info.by);
                info.keeper = panes.first().and_then(|p| p["keeper"].as_bool()) == Some(true);
                info.later = panes
                    .first()
                    .and_then(|p| serde_json::from_value(p["later"].clone()).ok());
                info.questions = crate::question::open_count(&info.name);
                for pane in &panes {
                    let (state, background) = crate::protocol::AgentInfo::wire(
                        pane["state"]
                            .as_str()
                            .and_then(crate::agent::AgentState::from_name),
                    );
                    let state = Some(state).filter(|s| !s.is_empty());
                    if let Some(state) = &state {
                        *info.agents.entry(state.clone()).or_default() += 1;
                    }
                    let dir = pane["workspace_name"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| {
                            let cwd = pane["cwd"].as_str()?;
                            let name = std::path::Path::new(cwd).file_name()?;
                            Some(name.to_string_lossy().into_owned())
                        })
                        .unwrap_or_default();
                    let entry = crate::protocol::AgentInfo {
                        pane: pane["pane"]
                            .as_u64()
                            .and_then(|p| crate::layout::PaneId::try_from(p).ok())
                            .unwrap_or(0),
                        program: pane["name"]
                            .as_str()
                            .or(pane["program"].as_str())
                            .unwrap_or(if state.is_some() { "agent" } else { "shell" })
                            .to_owned(),
                        workspace: pane["workspace"]
                            .as_u64()
                            .and_then(|w| u8::try_from(w).ok())
                            .unwrap_or(0),
                        dir,
                        state: state.clone().unwrap_or_default(),
                        background,
                        since: pane["since"].as_u64().unwrap_or(0),
                        tail: pane["tail"].as_str().unwrap_or_default().to_owned(),
                        meta: pane["meta"].as_str().unwrap_or_default().to_owned(),
                        title: pane["title"].as_str().unwrap_or_default().to_owned(),
                        rect: serde_json::from_value(pane["rect"].clone()).ok(),
                        notes: pane["notes"]
                            .as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .unwrap_or(0),
                    };
                    if state.is_some() {
                        info.agent_panes.push(entry.clone());
                    }
                    info.all_panes.push(entry);
                }
            }
            info
        })
        .collect();
    // Those that do not run but can come back, after them.
    let running: Vec<String> = sessions.iter().map(|s| s.name.clone()).collect();
    for dormant in crate::persist::dormant_sessions(&running) {
        sessions.push(SessionInfo {
            name: dormant.name,
            panes: dormant.layout.panes.len(),
            windows: dormant.layout.workspaces.len(),
            dormant: Some(if dormant.closed { "closed" } else { "stopped" }.to_owned()),
            dormant_since: dormant.since,
            saved: dormant.layout.summary(),
            by: dormant.layout.by.clone().unwrap_or_default(),
            keeper: dormant.layout.keeper,
            later: dormant.layout.later.clone(),
            ..SessionInfo::default()
        });
    }
    sessions
}

/// `names`, or the default session if none runs: there is always one to
/// go to, started when switched to.
fn or_default(names: Vec<String>) -> Vec<String> {
    if names.is_empty() {
        vec![crate::protocol::DEFAULT_SESSION.to_owned()]
    } else {
        names
    }
}

/// The sessions running on `host`, asked through ssh without prompting.
pub fn remote_sessions(host: &str) -> Result<Vec<SessionInfo>> {
    remote_sessions_asking(host, false, None)
}

/// `remote_sessions`, with `hosts` also the machine's name and id and its
/// register on the first entry, this machine's register going along; given
/// up after `within`, if given.
pub fn remote_sessions_asking(
    host: &str,
    hosts: bool,
    within: Option<std::time::Duration>,
) -> Result<Vec<SessionInfo>> {
    use crate::machines::{CALLER_ENV, HOSTS_ENV};
    let (register, id);
    let mut env = Vec::new();
    if hosts {
        register = crate::machines::register_to_send();
        id = crate::protocol::machine_id();
        env.push((HOSTS_ENV, register.as_str()));
        env.push((CALLER_ENV, id.as_str()));
    }
    // With a phone paired here, the events there come along (`live::relay`).
    let after = crate::live::asking_after(host);
    if let Some(after) = &after {
        env.push((crate::live::EVENTS_ENV, after.as_str()));
    }
    let mut command = Command::new("ssh");
    command
        .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
        .args(crate::machines::ssh_to(host)?)
        .arg(remote_command_with(&env, &["ls", "--json"]));
    let output = output_within(command, "", within)
        .context("could not run ssh")?
        .with_context(|| {
            format!(
                "{host}: no answer within {} s",
                within.unwrap_or_default().as_secs()
            )
        })?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.lines().last().unwrap_or("").trim();
        if after.is_some() {
            crate::live::refused(host, message);
        }
        bail!("{host}: {message}");
    }
    let mut sessions: Vec<SessionInfo> = serde_json::from_slice(&output.stdout)?;
    crate::live::relay(host, &mut sessions);
    if sessions.is_empty() {
        return Ok(vec![SessionInfo {
            name: crate::protocol::DEFAULT_SESSION.to_owned(),
            ..SessionInfo::default()
        }]);
    }
    Ok(sessions)
}

/// A session on another machine: its host for ssh, and the session's name
/// there if not the default one.
pub struct Remote {
    pub host: String,
    pub session: Option<String>,
}

/// What a client is to show, and how it comes to it.
#[derive(Default)]
pub struct Wanted {
    /// The session, if it is on another machine.
    pub remote: Option<Remote>,
    /// Starts a server first if there is none.
    pub start: bool,
    /// Detaches the other clients of the session.
    pub alone: bool,
    /// As plain `imkr` does: goes to the session used last, wherever it is,
    /// and opens the session list there if this machine's settings say so.
    pub last: bool,
}

/// Why a client ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Detached,
    /// The session ended, and there is no other to go to.
    Exited,
    ConnectionLost,
    /// The user left while the machine was out of reach.
    Left,
    /// The machine cannot be reached again, and why.
    Refused(String),
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ended::Detached => f.write_str("detached"),
            Ended::Exited => f.write_str("exited"),
            Ended::ConnectionLost => f.write_str("lost connection to server"),
            Ended::Left => f.write_str("left, the session runs on"),
            Ended::Refused(why) => write!(f, "lost connection to server: {why}"),
        }
    }
}

/// Shows in this terminal what is `wanted`, and says there how it ended.
pub fn run(wanted: Wanted) -> Result<()> {
    let ended = attach(Arc::new(Terminal::new()), wanted)?;
    println!("[{ended}]");
    Ok(())
}

/// Attaches to a running server, here or on another machine, and shows its
/// session on `surface` until the client ends. Blocks that long.
/// An error can quote ssh or the other machine: clean it before it is shown.
pub fn attach(surface: Arc<dyn Surface>, wanted: Wanted) -> Result<Ended> {
    let Wanted {
        mut remote,
        start,
        alone,
        last,
    } = wanted;
    // The session here, where it is not the one this process was started for.
    let mut here = None;
    let mut flash = None;
    if start && crate::config::Config::load().0.revive_sessions {
        let _ = revive_stopped();
    }
    if last && let Some((last_host, last_name)) = last_place() {
        match last_host {
            Some(host) => {
                remote = Some(Remote {
                    host,
                    session: Some(last_name),
                });
            }
            None => here = Some(last_name),
        }
    }
    // No session named and none to go back to: one that runs there, with
    // the session list open, or a new one under a name asked for — never
    // a `default` of its own accord.
    let mut chose = false;
    if start {
        match &mut remote {
            Some(r) if r.session.is_none() => {
                let (name, running) = unnamed_session(&*surface, Some(&r.host))?;
                r.session = Some(name);
                chose = running;
            }
            None if last && here.is_none() && std::env::var_os("IMKR_SESSION").is_none() => {
                let (name, running) = unnamed_session(&*surface, None)?;
                here = Some(name);
                chose = running;
            }
            _ => {}
        }
    }
    // Where the client is now: the host (`None` here) and the session.
    let mut host = remote.as_ref().map(|r| r.host.clone());
    let mut name = remote
        .as_ref()
        .and_then(|r| r.session.clone())
        .or_else(|| here.clone())
        .unwrap_or_else(crate::protocol::session_name);
    // The machine whose server moved the client away from it.
    let mut left = None;
    // Noted before the client goes there and compared with what it is once
    // it is there: what changes in between counts as another machine.
    let mut way = way_to(host.as_deref());
    let client = Arc::new(Client::new(surface, host.as_deref(), &name));
    let conn = if let Some(r) = &remote {
        match Conn::remote(&r.host, r.session.as_deref(), start).or_else(|e| {
            offer_install(&*client.surface, &r.host, e)?;
            Conn::remote(&r.host, r.session.as_deref(), start)
        }) {
            Ok(conn) => conn,
            // The last session was elsewhere and is out of reach: here then.
            Err(e) if last => {
                let why = crate::plain::line(&format!("{e:#}"));
                let running;
                (name, running) = session_here_instead(&*client.surface, &why)?;
                flash = Some(why);
                chose |= running;
                host = None;
                way = None;
                // That machine could ask for something before it refused, and
                // keys meant for it can name the session as well: a bare
                // Enter takes the name offered, maybe that of a stopped
                // session, which comes back with its agent.
                left = Some(r.host.clone());
                // An update of imkr brings the client back to this place.
                *client.host.lock_ok() = None;
                name.clone_into(&mut *client.session.lock_ok());
                connect(None, &name)?
            }
            Err(e) => return Err(e),
        }
    } else {
        let path = match &here {
            Some(name) => session_socket(name)?,
            None => socket_path()?,
        };
        refuse_own_session(&path)?;
        let stream = match UnixStream::connect(&path) {
            Ok(stream) => stream,
            Err(_) if start => start_server(&path, here.as_deref())?,
            Err(_) => bail!("no imkr server running"),
        };
        Conn::local(stream, &path)?
    };
    remember_place(host.as_deref(), &name);

    client.surface.open()?;

    // The setting of this machine, wherever the session is.
    let pick = chose || (last && crate::config::Config::load().0.sessions_on_start);
    // The list would cover the reason for being here.
    let pick = pick && flash.is_none();
    let hello = (last || chose).then_some(Hello::Started { pick, flash });
    let outcome = stay(&client, conn, (host, name), (way, left), alone, hello);

    // Hangs up, also while the input thread still waits for an event.
    *client.line.lock_ok() = Line::None;
    client.surface.close();
    outcome
}

/// Shows the session `name` on `host` (`None`: here) behind `conn`, and those
/// the user goes on to, until the client ends. However that comes, `attach`
/// then gives the surface back. `way` is the one to `host`, and `left` the
/// machine that moved the client there, if one did.
fn stay(
    client: &Arc<Client>,
    mut conn: Conn,
    (mut host, mut name): (Option<String>, String),
    (mut way, mut left): (Way, Option<String>),
    mut alone: bool,
    mut hello: Option<Hello>,
) -> Result<Ended> {
    // What the user does is read at once, whatever the thread below still
    // waits for: `moved` has to know when it was typed. What was held up on
    // its way all the same counts as typed when the one before was.
    let (read, typed) = mpsc::channel();
    let surface = Arc::clone(&client.surface);
    thread::Builder::new().name("typed".into()).spawn(move || {
        let mut at = Instant::now();
        loop {
            let behind = surface.behind();
            let Ok(event) = surface.next_event() else {
                return;
            };
            if !behind {
                at = Instant::now();
            }
            if read.send((event, at)).is_err() {
                return;
            }
        }
    })?;
    // One input thread for the whole run, writing to whichever session is
    // shown.
    let typing = Arc::clone(client);
    thread::Builder::new().name("input".into()).spawn(move || {
        for (event, at) in typed {
            // Ctrl+V in a session on another machine: an image in this
            // machine's clipboard goes there as a file, since the agent
            // there reads that machine's clipboard. That can take seconds, so
            // it is done before the line is locked.
            let shown = || matches!(&*typing.line.lock_ok(), Line::Up(_));
            let image = if is_ctrl_v(&event) && shown() && typing.host.lock_ok().is_some() {
                crate::clipboard::local_image().map(paste_image)
            } else {
                None
            };
            pass_on_input(&typing, (event, at), image);
        }
    })?;

    // Marks are answered beside the thread that hears the session: a server
    // that reads nothing any more can still say that the client ends.
    let (marked, marks) = mpsc::sync_channel(1);
    let confirming = Arc::clone(client);
    thread::Builder::new().name("marks".into()).spawn(move || {
        while marks.recv().is_ok() {
            confirming.confirm();
        }
    })?;

    // On another machine, its server learns every few seconds what runs
    // here, for its sidebar.
    let telling = Arc::downgrade(client);
    thread::Builder::new()
        .name("origin".into())
        .spawn(move || {
            loop {
                thread::sleep(Duration::from_secs(3));
                // The client ended, in a program that goes on.
                let Some(client) = telling.upgrade() else {
                    return;
                };
                // Only while a session is shown: cut off, the updated client
                // would not get there either, and end. On the way to another
                // session it would not ask the user first.
                let line = client.line.lock_ok();
                let shown = matches!(&*line, Line::Up(_));
                if shown {
                    client.surface.follow_update(&client.place());
                }
                drop(line);
                if !shown || client.host.lock_ok().is_none() {
                    continue;
                }
                let caps = caps(&client);
                if let Some(stream) = client.line.lock_ok().server() {
                    let _ = ClientMsg::Caps(caps).write_to(stream);
                }
            }
        })?;

    let mut reveal = None;
    let mut window = false;
    let mut banner = None;
    let mut tries = Tries::default();
    loop {
        let asked = left.take();
        if let Some(from) = &asked
            && let Err(e) = confirm_move(client, from, &way, &name)
        {
            break Err(e.into());
        }
        let started = Instant::now();
        let shown = session(
            (client, &marked),
            conn,
            alone,
            hello.take(),
            reveal.take(),
            std::mem::take(&mut window),
            banner.take(),
        );
        // Nothing more for that machine, and no restart as another client
        // while on the way to another session.
        if way.is_some() {
            *client.line.lock_ok() = Line::None;
        }
        // Only the line to the other machine broke, the session runs on.
        let (shown, away) = match shown {
            Ok(Outcome::LostUntold(away)) => (Ok(Outcome::ConnectionLost), away),
            // Gone while the user was asked about it: on to the next one.
            Ok(Outcome::ConnectionLost) if asked.is_some() && host.is_none() => {
                (Ok(Outcome::Exited), Away::from_now())
            }
            shown => (shown, Away::from_now()),
        };
        match shown {
            // Another session, on this machine, the one shown or another.
            Ok(Outcome::Switch(target)) => {
                reveal = crate::protocol::target_pane(&target);
                window = crate::protocol::target_wants_window(&target);
                let next = switch_place(&target, host.as_deref()).and_then(|(host, name)| {
                    host.clone_into(&mut *client.host.lock_ok());
                    let way = way_to(host.as_deref());
                    Ok((connect(host.as_deref(), &name)?, way, host, name))
                });
                conn = match next {
                    Ok((next, next_way, to_host, to_name)) => {
                        left = sent_off(&way, &way_to(to_host.as_deref()));
                        way = next_way;
                        (host, name) = (to_host, to_name);
                        remember_place(host.as_deref(), &name);
                        name.clone_into(&mut *client.session.lock_ok());
                        // This machine's setting, wherever the session is.
                        let config = crate::config::Config::load().0;
                        if config.session_banner {
                            let text = match &host {
                                Some(h) => format!("{h}: {name}"),
                                None => name.clone(),
                            };
                            banner = Some((text, config.session_banner_at));
                        }
                        next
                    }
                    // Back to where it was, which then tells why.
                    Err(e) => {
                        reveal = None;
                        window = false;
                        host.clone_into(&mut *client.host.lock_ok());
                        match connect(host.as_deref(), &name) {
                            Ok(back) => {
                                let same_way = way_to(host.as_deref());
                                left = sent_off(&way, &same_way);
                                way = same_way;
                                let mut back = back;
                                let why = format!("not switched: {e:#}");
                                let _ = ClientMsg::Request(Request::Flash { text: why })
                                    .write_to(&mut back.writer);
                                back
                            }
                            Err(_) => break Err(e),
                        }
                    }
                };
                clear_for_next(&*client.surface)?;
            }
            // The session ended: on to another one running here, with the
            // session list open, rather than out of imkr.
            Ok(Outcome::Exited) => {
                let ended = name.clone();
                let next = next_running_session(host.is_none().then_some(ended.as_str())).and_then(
                    |(next_host, next)| {
                        Some((connect(next_host.as_deref(), &next).ok()?, next_host, next))
                    },
                );
                let Some((next_conn, next_host, next)) = next else {
                    // Else plain `imkr` would start it again, empty.
                    forget_place();
                    break Ok(Ended::Exited);
                };
                let ended = match &host {
                    Some(h) => format!("{h}:{ended}"),
                    None => ended,
                };
                // That it ended is the word of its server, like a switch.
                let next_way = way_to(next_host.as_deref());
                left = sent_off(&way, &next_way);
                way = next_way;
                (host, name) = (next_host.clone(), next);
                next_host.clone_into(&mut *client.host.lock_ok());
                name.clone_into(&mut *client.session.lock_ok());
                remember_place(next_host.as_deref(), &name);
                hello = Some(Hello::Started {
                    pick: true,
                    flash: Some(format!("session {ended} ended")),
                });
                conn = next_conn;
                clear_for_next(&*client.surface)?;
            }
            Ok(Outcome::ConnectionLost) if let Some(there) = &host => {
                tries.broke_after(started.elapsed());
                match reach_again(client, (there, &name), &mut tries, away) {
                    Ok(Ending::Back(again, back)) => {
                        conn = again;
                        let same_way = way_to(Some(there));
                        left = sent_off(&way, &same_way);
                        way = same_way;
                        hello = Some(Hello::Back(back));
                        // Who attached meanwhile stays.
                        alone = false;
                    }
                    Ok(Ending::Left) => break Ok(Ended::Left),
                    Ok(Ending::Refused(why)) => break Ok(Ended::Refused(why)),
                    Err(e) => break Err(e.into()),
                }
                clear_for_next(&*client.surface)?;
            }
            Ok(Outcome::Detached) => break Ok(Ended::Detached),
            Ok(Outcome::ConnectionLost | Outcome::LostUntold(_)) => {
                break Ok(Ended::ConnectionLost);
            }
            Err(e) => break Err(e),
        }
    }
}

/// The request that brings the image `bytes`, with a file name ending in
/// `ending`, to the session's machine.
fn paste_image((bytes, ending): (Vec<u8>, &str)) -> Request {
    let data = crate::clipboard::base64(&bytes);
    if data.len() > 15 * 1024 * 1024 {
        let size = bytes.len() / (1024 * 1024);
        let text = format!("the image in the clipboard is too large to send ({size} MB)");
        return Request::Flash { text };
    }
    let ending = ending.to_owned();
    Request::PasteImage { data, ending }
}

/// Hands the user's `event`, read `at`, or the `image` pasted with it, to where
/// the line goes now. It stays locked over all of it, so an event never falls between
/// two lines.
fn pass_on_input(client: &Client, (event, at): (Event, Instant), image: Option<Request>) {
    match &mut *client.line.lock_ok() {
        Line::None => {}
        Line::Down(news) => {
            let _ = news.send(News::Typed(event, at));
        }
        Line::Up(server) => {
            let resized = matches!(event, Event::Resize(..));
            let msg = image.map_or(ClientMsg::Event(event), ClientMsg::Request);
            let _ = msg.write_to(server);
            // A new size can mean a new cell size, e.g. after zooming.
            if resized {
                let _ = ClientMsg::Caps(caps(client)).write_to(server);
            }
        }
    }
}

/// Tries to reach session `name` on `host` again, with the terminal's input
/// going to `reconnect` meanwhile rather than to the session. Once it is
/// reached, `session` turns the input over.
fn reach_again(
    client: &Client,
    (host, name): (&str, &str),
    tries: &mut Tries,
    away: Away,
) -> io::Result<Ending> {
    let (tell, news) = mpsc::channel();
    *client.line.lock_ok() = Line::Down(tell.clone());
    let there = (host.to_owned(), name.to_owned());
    let surface = &*client.surface;
    reconnect(surface, host, tries, away, (&tell, news), move || {
        Conn::remote_again(&there.0, &there.1)
    })
}

/// Tells the user that the client was moved from the machine `from` to the
/// session `name` by `way`, with the terminal's input going there until they
/// took note. `session` turns it over.
fn confirm_move(client: &Client, from: &str, way: &Way, name: &str) -> io::Result<()> {
    let to = match way {
        None => format!("session {name} on {}", crate::protocol::machine_name()),
        Some((host, Some(route))) if host == from => {
            format!(
                "session {name} on {host}, which is at {} now",
                route.address
            )
        }
        Some((host, _)) => format!("session {name} on {host}"),
    };
    let surface = &*client.surface;
    let (tell, news) = mpsc::channel();
    *client.line.lock_ok() = Line::Down(tell);
    clear_for_next(surface)?;
    crate::moved::reset_colors(&mut surface.output())?;
    crate::moved::confirm(surface, from, &to, &news)?;
    clear_for_next(surface)
}

/// Clears the screen for the next session, whatever the one before left.
fn clear_for_next(surface: &dyn Surface) -> io::Result<()> {
    let mut out = surface.output();
    crate::moved::reset_modes(&mut out)?;
    execute!(out, EnableBracketedPaste, Clear(ClearType::All))
}

/// What this client can do.
fn caps(client: &Client) -> Caps {
    let graphics = client.surface.graphics();
    // Terminals that do not say their pixel size get a common one.
    let (cell_width, cell_height) = client.surface.cell().unwrap_or((10, 20));
    // On another machine's server, the client says where it is, so it can
    // be sent back.
    let via = client.host.lock_ok().clone();
    let origin = via.is_some().then(|| {
        let infos = local_sessions();
        // What this machine's imkr knows of the others: any of its
        // sessions knows the same.
        let hosts = infos
            .iter()
            .find_map(|s| {
                let reply = session_socket(&s.name)
                    .and_then(|path| request_at(&path, Request::Places))
                    .ok()?;
                serde_json::from_value(reply).ok()
            })
            .unwrap_or_default();
        Origin {
            host: crate::protocol::machine_name(),
            sessions: or_default(infos.iter().map(|s| s.name.clone()).collect()),
            infos,
            hosts,
            via,
            plugins: crate::plugin::load().0,
            templates: crate::template::load().0,
        }
    });
    Caps {
        graphics,
        cell_width,
        cell_height,
        hosts: true,
        panes: true,
        windows: true,
        open: true,
        origin,
        banner: None,
        banner_at: crate::config::BannerAt::Middle,
        client: Some(client.id.clone()),
        marks: true,
        in_sight: client.surface.in_sight(),
    }
}

/// Opens `url` from a pane on this machine, if it is one to be opened.
fn open_url(surface: &dyn Surface, url: &str) {
    if crate::links::openable(url) {
        surface.open_url(url);
    }
}

/// Tells a running server to shut down.
pub fn kill_server() -> Result<()> {
    kill_server_at(&socket_path()?)
}

/// Ends the server at `path` and waits until it is gone.
pub fn kill_server_at(path: &Path) -> Result<()> {
    let mut stream = UnixStream::connect(path).with_context(|| unavailable_session(path))?;
    ClientMsg::KillServer.write_to(&mut stream)?;
    // Wait until the server has closed every shell and let go of the
    // socket, so `imkr kill-server && imkr` starts a new one instead
    // of reaching the old one on its way out.
    for _ in 0..150 {
        if UnixStream::connect(path).is_err() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(20));
    }
    bail!("the server did not shut down within 3 seconds")
}

/// Describe the destination whose socket could not be reached.
fn unavailable_session(path: &Path) -> String {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown");
    let dormant = crate::persist::dormant_sessions(&[])
        .into_iter()
        .find(|d| d.name == name);
    match dormant {
        Some(d) => format!(
            "session {name} is not running ({} {}); `imkr revive {name}` brings it back",
            if d.closed { "closed" } else { "stopped" },
            crate::protocol::chrono_like(d.since).unwrap_or_else(|| "at an unknown time".into())
        ),
        None => format!("session {name} is not running (socket {})", path.display()),
    }
}

/// Sends `request` to the running server and returns its answer.
pub fn request(request: Request) -> Result<serde_json::Value> {
    request_at(&socket_path()?, request)
}

/// Sends `request` to the server at `path`.
pub fn request_at(path: &Path, request: Request) -> Result<serde_json::Value> {
    request_within(path, request, None)
}

/// How long a session may take to send its pane list.
const LIST_WITHIN: Option<std::time::Duration> = Some(std::time::Duration::from_secs(2));

/// The panes of the session at `path`, or an error soon: one that hangs is
/// not waited for.
pub fn panes_at(path: &Path) -> Result<serde_json::Value> {
    request_within(path, Request::List, LIST_WITHIN)
}

/// What the server at `path` knows of a Codex turn (`Request::CodexTurn`),
/// given up when it hangs.
pub fn codex_turn_at(path: &Path, asked: Request) -> Result<serde_json::Value> {
    request_within(path, asked, LIST_WITHIN)
}

/// `request_at`, given up after `within` without a reply (`None`: never).
fn request_within(
    path: &Path,
    request: Request,
    within: Option<std::time::Duration>,
) -> Result<serde_json::Value> {
    let mut stream = UnixStream::connect(path).with_context(|| unavailable_session(path))?;
    ask(&mut stream, request, within)
}

/// Has the server at `path` become the binary at `exe` and returns once it
/// has ended for that: the number of panes it hands over. An error if it
/// stayed the one it is.
pub fn upgrade_at(path: &Path, exe: &Path) -> Result<u64> {
    upgrade_within(path, exe, UPGRADE_WITHIN)
}

/// How long a server may take to hand over before it is asked whether it is
/// still there. One of before 0.21.229 does not say that it failed.
const UPGRADE_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

fn upgrade_within(path: &Path, exe: &Path, within: std::time::Duration) -> Result<u64> {
    let mut stream = UnixStream::connect(path).with_context(|| unavailable_session(path))?;
    let exe = exe.to_path_buf();
    let reply = ask(&mut stream, Request::Upgrade { exe }, None)?;
    if !ended(&mut stream, within)? {
        // It answers only once it is through with the update, however long
        // that takes. An error is the one it was ending right now.
        let _ = request_at(path, Request::List);
        if !ended(&mut stream, within.min(std::time::Duration::from_secs(1)))? {
            bail!("the update failed, see the server's log next to its socket");
        }
    }
    Ok(reply["panes"].as_u64().unwrap_or(0))
}

/// Whether the server at the other end has ended `within`; an error if it
/// says why it has not.
fn ended(stream: &mut UnixStream, within: std::time::Duration) -> Result<bool> {
    use std::io::ErrorKind::{TimedOut, WouldBlock};
    timeout_set(stream.set_read_timeout(Some(within)))?;
    loop {
        match ServerMsg::read_from(stream) {
            Ok(Some(ServerMsg::Reply(Err(why)))) => bail!(why),
            Ok(Some(_)) => {}
            Err(e) if matches!(e.kind(), TimedOut | WouldBlock) => return Ok(false),
            Ok(None) | Err(_) => return Ok(true),
        }
    }
}

/// `request_within` on a connection made for it.
fn ask(
    stream: &mut UnixStream,
    request: Request,
    within: Option<std::time::Duration>,
) -> Result<serde_json::Value> {
    timeout_set(stream.set_read_timeout(within))?;
    timeout_set(stream.set_write_timeout(within))?;
    ClientMsg::Request(request).write_to(stream)?;
    loop {
        match ServerMsg::read_from(stream)? {
            Some(ServerMsg::Reply(Ok(value))) => return Ok(value),
            Some(ServerMsg::Reply(Err(message))) => bail!(message),
            Some(_) => {}
            None => bail!(HUNG_UP),
        }
    }
}

/// What `request_at` fails with when the server hangs up instead of
/// answering: an older server does that with a request it cannot read.
const HUNG_UP: &str = "the server closed the connection";

/// Whether `e` is the server hanging up on a request rather than answering
/// it (`HUNG_UP`). A refusal it answers with is something else: the server
/// knows the request, and its words say why.
pub fn hung_up(e: &anyhow::Error) -> bool {
    format!("{e:#}") == HUNG_UP
}

/// Whether `e` is a connection that ended in the middle of a question: a
/// server that is updated drops it, and the new one answers. No connection
/// at all is something else, the session is gone.
pub fn cut_off(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    let ended = |e: &std::io::Error| {
        matches!(
            e.kind(),
            BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof
        )
    };
    hung_up(e) || e.chain().filter_map(|e| e.downcast_ref()).any(ended)
}

/// The host (`None`: this machine) and session a server sends the client to,
/// from `host`. The server may be another machine's, so nothing is taken that
/// could not be typed here as well (#2078).
fn switch_place(target: &str, host: Option<&str>) -> Result<(Option<String>, String)> {
    let (to_host, name) = crate::protocol::split_target(target);
    if !crate::protocol::valid_session_name(name) {
        bail!("{name:?} is no session name");
    }
    let to_host = match to_host {
        Some(h) if h == crate::protocol::machine_name() => None,
        Some(h) if !crate::protocol::valid_host_name(h) => bail!("{h:?} is no host name"),
        Some(h) => Some(h),
        None => host,
    };
    Ok((to_host.map(str::to_owned), name.to_owned()))
}

/// The session `name` on `host` (`None`: this machine), started if needed.
fn connect(host: Option<&str>, name: &str) -> Result<Conn> {
    if let Some(host) = host {
        Conn::remote(host, Some(name), true)
    } else {
        let path = session_socket(name)?;
        refuse_own_session(&path)?;
        let stream = match UnixStream::connect(&path) {
            Ok(stream) => stream,
            Err(_) => start_server(&path, Some(name))?,
        };
        Conn::local(stream, &path)
    }
}

/// What a session is told once it is shown.
enum Hello {
    /// imkr just started, or came here from a session that ended: whether
    /// the session list should open, and why it is not where it was.
    Started { pick: bool, flash: Option<String> },
    /// The connection to it broke and is back.
    Back(Back),
}

/// Shows the session behind `conn` until it ends. Dropping `conn` at the
/// end also ends its ssh, if any. `marked` wakes the thread that confirms.
/// With `hello`, the session is greeted with more than its first picture.
/// With `reveal`, that pane is shown and focused there.
/// With `banner`, the server shows it for a moment, where it says.
fn session(
    (client, marked): (&Client, &mpsc::SyncSender<()>),
    mut conn: Conn,
    alone: bool,
    hello: Option<Hello>,
    reveal: Option<crate::layout::PaneId>,
    window: bool,
    banner: Option<(String, crate::config::BannerAt)>,
) -> Result<Outcome> {
    let caps = match banner {
        Some((text, at)) => Caps {
            banner: Some(text),
            banner_at: at,
            ..caps(client)
        },
        None => caps(client),
    };
    let graphics = caps.graphics;
    // Locked until the input goes to the session, so that every key typed
    // either counts for the note or arrives, and no new size is missed.
    let mut line = client.line.lock_ok();
    let mut first = vec![ClientMsg::Caps(caps)];
    first.extend(reveal.map(|pane| ClientMsg::Request(Request::Reveal { pane })));
    first.extend(window.then_some(ClientMsg::Request(Request::NewWindow)));
    let (flash, mut untold) = match hello {
        Some(Hello::Started { pick, flash }) => {
            first.extend(pick.then_some(ClientMsg::Request(Request::OpenSessions)));
            (flash, None)
        }
        Some(Hello::Back(mut back)) => (Some(back.note()), Some(back)),
        None => (None, None),
    };
    let lost = |untold: Option<Back>| {
        untold.map_or(Outcome::ConnectionLost, |back| {
            Outcome::LostUntold(back.untold())
        })
    };
    first.extend(flash.map(|text| ClientMsg::Request(Request::Flash { text })));
    let mut unheard = conn.socket.clone().map(Unheard::new);
    let mut greeted = greet(client, &mut conn, &mut line, alone, &first)?;
    drop(line);

    let mut out = client.surface.output();
    loop {
        let msg = if greeted {
            ServerMsg::read_from(&mut conn.reader)
        } else {
            Ok(None)
        };
        // What was written only proves the way to ssh. The session has it
        // once it answers.
        if matches!(msg, Ok(Some(_))) {
            untold = None;
            unheard = None;
        }
        match msg {
            Ok(Some(ServerMsg::Output(bytes))) => {
                out.write_all(&bytes)?;
                out.flush()?;
            }
            Ok(Some(ServerMsg::Detached)) => return Ok(Outcome::Detached),
            Ok(Some(ServerMsg::Exited)) => return Ok(Outcome::Exited),
            Ok(Some(ServerMsg::Reply(_))) => {}
            Ok(Some(ServerMsg::Switch(name))) => return Ok(Outcome::Switch(name)),
            Ok(Some(ServerMsg::Open(url))) => open_url(&*client.surface, &url),
            Ok(Some(ServerMsg::Mark(mark))) => {
                *client.marked.lock_ok() = Some(mark);
                // Full, it is still to wake up and finds this one.
                let _ = marked.try_send(());
            }
            Ok(None) | Err(_) => {
                if graphics {
                    // The line may have broken in the middle of an image.
                    out.write_all(crate::graphics::ABORT)?;
                    out.flush()?;
                }
                let Some(next) = unheard.as_mut().and_then(Unheard::again) else {
                    return Ok(lost(untold));
                };
                conn = next;
                greeted = greet(client, &mut conn, &mut client.line.lock_ok(), alone, &first)?;
            }
        }
    }
}

/// Attaches to the session behind `conn` at the surface's size, tells it
/// `first` and turns the input over to it. False if it hung up meanwhile.
fn greet(
    client: &Client,
    conn: &mut Conn,
    line: &mut Line,
    alone: bool,
    first: &[ClientMsg],
) -> Result<bool> {
    let mut to_server = std::mem::replace(&mut conn.writer, Box::new(io::sink()));
    let (cols, rows) = client.surface.size()?;
    let attach = [
        ClientMsg::Attach { alone },
        ClientMsg::Event(Event::Resize(cols, rows)),
    ];
    let mut all = attach.iter().chain(first);
    let greeted = all.all(|msg| msg.write_to(&mut to_server).is_ok());
    if greeted {
        // One of the connection before: this server may know no marks.
        *client.marked.lock_ok() = None;
        *line = Line::Up(to_server);
    }
    Ok(greeted)
}

/// The layouts of every running session, for a hive.
pub fn snapshot_all() -> Result<crate::persist::Hive> {
    snapshot_all_but(None)
}

/// Like `snapshot_all`, with `own` standing in for the session of that name:
/// a server cannot ask itself over its socket while it handles a key.
pub fn snapshot_all_but(
    own: Option<(&str, crate::persist::Saved)>,
) -> Result<crate::persist::Hive> {
    let mut hive = crate::persist::Hive {
        machine: crate::protocol::machine_name(),
        machine_id: crate::protocol::machine_id(),
        ..Default::default()
    };
    for name in crate::protocol::sessions() {
        let layout = match &own {
            Some((own_name, saved)) if *own_name == name => saved.clone(),
            _ => {
                let reply = request_at(&session_socket(&name)?, Request::Snapshot)
                    .with_context(|| format!("session {name}"))?;
                serde_json::from_value(reply)?
            }
        };
        hive.sessions.insert(
            name,
            crate::persist::HiveSession {
                saved_at: crate::persist::now(),
                layout,
            },
        );
    }
    if let Some((name, saved)) = own
        && !hive.sessions.contains_key(name)
    {
        hive.sessions.insert(
            name.to_owned(),
            crate::persist::HiveSession {
                saved_at: crate::persist::now(),
                layout: saved,
            },
        );
    }
    Ok(hive)
}

/// The hosts this machine knows: from the settings and from `--host`.
pub fn known_hosts() -> Vec<String> {
    let mut hosts = crate::config::Config::load().0.hosts;
    hosts.extend(remembered_hosts());
    let here = crate::protocol::machine_name();
    let mut seen = std::collections::HashSet::new();
    hosts.retain(|h| *h != here && seen.insert(h.clone()));
    hosts
}

/// Everything for a hive: this machine's sessions as `snapshot_all_but`
/// takes them, and those of every known host, asked through ssh. A host
/// that does not answer keeps what `previous` had of it, so a machine
/// that is off stays on the map with its last known sessions.
pub fn snapshot_everywhere(
    own: Option<(&str, crate::persist::Saved)>,
    previous: Option<&crate::persist::Hive>,
) -> Result<crate::persist::Hive> {
    let mut hive = snapshot_all_but(own)?;
    for host in known_hosts() {
        if let Ok(there) = remote_snapshot(&host) {
            hive.machines.push(crate::persist::HiveMachine {
                name: host,
                hostname: there.machine,
                id: there.machine_id,
                sessions: there.sessions,
            });
        } else {
            let before = previous.and_then(|p| p.machines.iter().find(|m| m.name == host));
            if let Some(before) = before {
                hive.machines.push(before.clone());
            }
        }
    }
    Ok(hive)
}

/// The layouts of the sessions on `host`, asked through ssh without
/// prompting.
fn remote_snapshot(host: &str) -> Result<crate::persist::Hive> {
    let snapshot = remote_output(host, &["hive", "snapshot"], "")?;
    Ok(serde_json::from_str(&snapshot)?)
}

/// Gives hive `name` to every known host that answers, which keeps it if
/// it is newer than its own. Returns the hosts that took it.
pub fn push_hive(name: &str, hive: &crate::persist::Hive) -> Vec<String> {
    let hives = std::collections::BTreeMap::from([(name, hive)]);
    let Ok(json) = serde_json::to_string(&hives) else {
        return Vec::new();
    };
    known_hosts()
        .into_iter()
        .filter(|host| remote_output(host, &["hive", "import"], &json).is_ok())
        .collect()
}

/// Takes the hives of `host` that are newer than those here. Returns the
/// names taken.
pub fn pull_hives(host: &str) -> Result<Vec<String>> {
    let hives = remote_output(host, &["hive", "export"], "")?;
    let id = id_of(host);
    let may = |by: &str| crate::cli::is_pane_at(&id, by);
    crate::persist::import_hives(serde_json::from_str(&hives)?, may)
}

/// The sessions here, also those that can come back, that were started for a
/// pane, and for which.
pub fn started_for_whom() -> std::collections::BTreeMap<String, String> {
    let sessions = local_sessions().into_iter();
    sessions
        .filter(|s| !s.by.is_empty())
        .map(|s| (s.name, s.by))
        .collect()
}

/// The machine id `host` answered with last, empty without one.
fn id_of(host: &str) -> String {
    let mut ids = crate::machines::host_ids();
    ids.remove(host).map_or_default(|known| known.id)
}

/// Fetches the archive of `host` (`imkr archive export`) and keeps it here,
/// so the archive view shows the hive's sessions on every machine, also
/// while one is off. A machine with an older imkr has none.
pub fn pull_archive(host: &str) -> Result<()> {
    // First what was started elsewhere while it was off leaves its archive,
    // exactly that entry; it stays noted until that worked.
    for taken in crate::persist::taken()
        .into_iter()
        .filter(|t| t.host == host)
    {
        let saved_at = taken.saved_at.to_string();
        let args = ["archive", "drop", taken.name.as_str(), saved_at.as_str()];
        if remote_output(host, &args, "").is_ok() {
            let _ = crate::persist::clear_taken(&taken);
        }
    }
    let archive = remote_output(host, &["archive", "export"], "")?;
    let mut archive: Vec<crate::persist::Archived> = serde_json::from_str(&archive)?;
    let id = id_of(host);
    for entry in &mut archive {
        let by = entry.layout.by.take();
        entry.layout.by = by.filter(|by| crate::cli::is_pane_at(&id, by));
    }
    crate::persist::store_replica(host, archive)
}

/// Brings hive `name` back, as a map of every machine in it: this
/// machine's sessions that do not run are started from their layouts; every
/// other machine is made known (the sidebar shows it, or that it is off)
/// and, if it answers, starts its missing sessions too. Returns what
/// happened, a line per machine.
///
/// `take` names a machine of the hive whose sessions come back here instead
/// of there. Of the machines not known here (`unknown_in_hive`) only the
/// `agreed` ones are reached: any machine may have brought the hive.
///
/// A session here that cannot start is an error, after all the others.
pub fn restore_hive(name: &str, take: Option<&str>, agreed: &[String]) -> Result<Vec<String>> {
    needs_names()?;
    let Some(hive) = crate::persist::load_hive(name)? else {
        bail!("there is no hive called {name}");
    };
    let here = crate::protocol::machine_name();
    let machines = hive_machines(hive);

    if let Some(take) = take
        && !machines
            .iter()
            .any(|m| m.name == take || m.hostname == take)
    {
        bail!("hive {name} has no machine {take}");
    }
    let (mut report, mut failed) = (Vec::new(), Vec::new());
    for machine in machines {
        let taken = take.is_some_and(|t| machine.name == t || machine.hostname == t);
        if taken || is_this_machine(&machine) {
            match restore_sessions(machine.sessions) {
                Ok(started) if taken => report.push(format!(
                    "⌂ {here} takes over {}: started {}",
                    machine.name,
                    if started.is_empty() {
                        "nothing new".to_owned()
                    } else {
                        started.join(", ")
                    }
                )),
                Ok(started) if started.is_empty() => {
                    report.push(format!("⌂ {here}: all running"));
                }
                Ok(started) => report.push(format!("⌂ {here}: started {}", started.join(", "))),
                Err(e) => failed.push(format!("⌂ {here}: {e:#}")),
            }
            continue;
        }
        let Some(host) = reached_as(&machine, agreed) else {
            // Hives come from other machines by themselves.
            if !crate::protocol::valid_host_name(&machine.name) {
                report.push(format!("⇄ {:?}: no host name, left out", machine.name));
                continue;
            }
            report.push(format!(
                "⇄ {}: left alone, as this machine does not know it; `imkr hosts add {}` if it \
                 is yours, or agree when `imkr hive restore` asks in a terminal",
                machine.name,
                crate::plain::word(&machine.name)
            ));
            continue;
        };
        // The name is the hive's word, which another machine may have given.
        if let Err(why) = crate::machines::ssh_to(&host) {
            report.push(format!("⇄ {why:#}"));
            continue;
        }
        remember_host(&host);
        let restored = remote_restore(&host, &machine.sessions);
        // It knows this machine from now on, a new one included.
        if restored.is_ok() {
            let _ = remote_output(&host, &["hosts", "add", &here], "");
        }
        report.push(match restored {
            Ok(started) if started.is_empty() => format!("⇄ {host}: all running"),
            Ok(started) => format!("⇄ {host}: started {}", started.join(", ")),
            // It names the machine itself.
            Err(e) if e.is::<RemoteRejected>() => format!("⇄ not all started at {e:#}"),
            Err(_) => format!("⇄ {host}: offline, shown as such"),
        });
    }
    if !failed.is_empty() {
        failed.extend(report);
        bail!("{}", failed.join("; "));
    }
    Ok(report)
}

/// Fetches the hives of `from`, for a machine that has none yet, e.g. one
/// that replaces a broken one.
pub fn fetch_hives(from: &str) -> Result<()> {
    needs_names()?;
    if !crate::protocol::valid_host_name(from) {
        bail!("{from:?} is no host name");
    }
    // Which machine it is, is not known yet on a new one; without that no
    // session of it would keep whom it runs for (`pull_hives`).
    if id_of(from).is_empty() {
        let asked = crate::machines::Asked::now(from);
        crate::machines::learn_from(&asked, &remote_sessions_asking(from, true, None)?);
    }
    pull_hives(from).with_context(|| format!("no hives from {from}"))?;
    remember_host(from);
    Ok(())
}

/// Sessions come back by their names, which a test world's socket has not.
fn needs_names() -> Result<()> {
    if crate::protocol::test_socket().is_some() {
        bail!("restoring sessions needs their names, unset IMKR_SOCKET");
    }
    Ok(())
}

/// The machines of hive `name` that this one does not know and would reach
/// for it, all but `take`. A hive can come from any paired machine, and a
/// name in it may stand for a host of the user's ssh config.
pub fn unknown_in_hive(name: &str, take: Option<&str>) -> Result<Vec<String>> {
    let hive = crate::persist::load_hive(name)?;
    let mut unknown: Vec<String> = hive
        .map_or_else(Vec::new, hive_machines)
        .into_iter()
        .filter(|m| !take.is_some_and(|t| m.name == t || m.hostname == t))
        .filter(|m| !is_this_machine(m) && reached_as(m, &[]).is_none())
        .map(|m| m.name)
        // No question about one that is never reached.
        .filter(|name| crate::protocol::valid_host_name(name))
        .collect();
    unknown.sort();
    unknown.dedup();
    Ok(unknown)
}

/// The machines of `hive` with the host each is reached at, `None` for this
/// one. Left out are those not known here, but for the `agreed` ones. One the
/// hive has twice comes once, with the sessions of both.
pub fn hive_hosts(
    hive: crate::persist::Hive,
    agreed: &[String],
) -> Vec<(Option<String>, crate::persist::HiveMachine)> {
    let mut hosts: Vec<(Option<String>, crate::persist::HiveMachine)> = Vec::new();
    for machine in hive_machines(hive) {
        let host = if is_this_machine(&machine) {
            None
        } else if let Some(host) = reached_as(&machine, agreed) {
            Some(host)
        } else {
            continue;
        };
        match hosts.iter_mut().find(|(known, _)| *known == host) {
            Some((_, known)) => known.sessions.extend(machine.sessions),
            None => hosts.push((host, machine)),
        }
    }
    hosts
}

/// The host to reach `machine` of a hive at: by its name in the hive if
/// this machine knows that or the user `agreed` to it, else the host known
/// here that has its id. `None` if it is not known here.
fn reached_as(machine: &crate::persist::HiveMachine, agreed: &[String]) -> Option<String> {
    let known = known_hosts();
    let can_be = crate::protocol::valid_host_name(&machine.name);
    if can_be && (known.contains(&machine.name) || agreed.contains(&machine.name)) {
        return Some(machine.name.clone());
    }
    let ids = crate::machines::host_ids();
    let is_it = |host: &String| ids.get(host).is_some_and(|known| known.id == machine.id);
    known
        .into_iter()
        .find(|host| !machine.id.is_empty() && is_it(host))
}

/// The machines of `hive`: the one it was saved on, then the others;
/// hives from before know only the one.
pub fn hive_machines(hive: crate::persist::Hive) -> Vec<crate::persist::HiveMachine> {
    let saver = if hive.machine.is_empty() {
        crate::protocol::machine_name()
    } else {
        hive.machine.clone()
    };
    let mut machines = vec![crate::persist::HiveMachine {
        name: saver.clone(),
        hostname: saver,
        id: hive.machine_id,
        sessions: hive.sessions,
    }];
    machines.extend(hive.machines);
    machines
}

/// Whether `machine` of a hive is this one: by its id, by name for hives
/// from before ids.
pub fn is_this_machine(machine: &crate::persist::HiveMachine) -> bool {
    if machine.id.is_empty() {
        machine.hostname == crate::protocol::machine_name()
    } else {
        machine.id == crate::protocol::machine_id()
    }
}

/// The sessions running now that hive `name` does not have, on this
/// machine and the other machines in it that answer: what switching to it
/// ends. As machine (`None` here) and session. `agreed` as in
/// `restore_hive`.
pub fn hive_outsiders(name: &str, agreed: &[String]) -> Result<Vec<(Option<String>, String)>> {
    let Some(hive) = crate::persist::load_hive(name)? else {
        bail!("there is no hive called {name}");
    };
    let mut outsiders = Vec::new();
    for (host, machine) in hive_hosts(hive, agreed) {
        let running = match &host {
            None => local_sessions(),
            Some(host) => match remote_sessions(host) {
                Ok(sessions) => sessions,
                Err(_) => continue,
            },
        };
        for session in running {
            if session.dormant.is_none()
                && !crate::persist::of_hive(&machine.sessions, &session.name)
            {
                outsiders.push((host.clone(), session.name));
            }
        }
    }
    Ok(outsiders)
}

/// Switches to hive `name`: brings it back (see `restore_hive`), then ends
/// `outsiders` (from `hive_outsiders`), which go into the hive `last` as
/// any ended session does. `keep`, the session asking, is left to it.
/// `agreed` as in `restore_hive`.
pub fn switch_hive(
    name: &str,
    outsiders: &[(Option<String>, String)],
    keep: Option<&str>,
    own: Option<(&str, crate::persist::Saved)>,
    agreed: &[String],
) -> Result<Vec<String>> {
    // The hive left behind keeps how it was now, not how it was last saved:
    // its sessions end below and would live on only in `last`.
    let mut report = Vec::new();
    if let Some(active) = crate::persist::active_hive().filter(|a| a != name)
        && let Some(previous) = crate::persist::load_hive(&active)?
    {
        let hive = snapshot_everywhere(own, Some(&previous))?;
        crate::persist::write_hive(&active, &hive)?;
        push_hive(&active, &hive);
        report.push(format!("saved {active}"));
    }
    report.extend(restore_hive(name, None, agreed)?);
    crate::persist::set_active_hive(Some(name))?;
    let mut ended = Vec::new();
    for (host, session) in outsiders {
        let done = match host {
            None if Some(session.as_str()) == keep => continue,
            None => session_socket(session).and_then(|socket| kill_server_at(&socket)),
            Some(host) => remote_output(host, &["-s", session, "kill-server"], "").map(drop),
        };
        if done.is_ok() {
            ended.push(match host {
                Some(host) => format!("{host}:{session}"),
                None => session.clone(),
            });
        }
    }
    if !ended.is_empty() {
        report.push(format!("ended {}", ended.join(", ")));
    }
    Ok(report)
}

/// Starts again the sessions of this machine that ran when it went down
/// (`persist::were_running`) and stopped with it, each from its saved
/// layout and history, as going there would. Says per session what
/// happened; closed ones and running ones are left out silently.
pub fn revive_stopped() -> Vec<String> {
    if crate::protocol::test_socket().is_some() {
        return Vec::new();
    }
    let names = crate::persist::were_running();
    if names.is_empty() {
        return Vec::new();
    }
    let stopped = crate::persist::dormant_sessions(&[]);
    let mut report = Vec::new();
    for name in names {
        let Some(dormant) = stopped.iter().find(|d| d.name == name && !d.closed) else {
            continue;
        };
        let Ok(socket) = session_socket(&dormant.name) else {
            continue;
        };
        if UnixStream::connect(&socket).is_ok() {
            continue;
        }
        // It ran before its name was refused (#2110).
        if crate::persist::kept_name(&name) {
            let started = crate::persist::rename_refused(&name)
                .and_then(|free| start_server(&session_socket(&free)?, Some(&free)));
            report.push(came_back(&name, started));
            continue;
        }
        report.push(came_back(&name, start_server(&socket, Some(&dormant.name))));
    }
    report
}

/// The journal line of `revive_stopped` for `name`: named once. A server
/// that has not answered says its session itself (`NoAnswer`).
fn came_back(name: &str, started: Result<UnixStream>) -> String {
    match started {
        Ok(_) => format!("{name} is back"),
        Err(e) if e.is::<NoAnswer>() => format!("{e:#}"),
        Err(e) => format!("{name} did not come back: {e:#}"),
    }
}

// --- The outbox: messages for machines this one cannot reach ---

/// A message for an agent on a machine this one cannot reach by ssh (a
/// server reaching back to a laptop, say). It waits in this machine's
/// outbox until that machine, asking this one anyway, picks it up.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutboxMessage {
    /// The machine's name as addresses say it (`machine_name` there).
    pub machine: String,
    pub session: Option<String>,
    /// The pane: number, name or program.
    pub who: String,
    pub text: String,
    pub from: String,
    /// Seconds since 1970.
    pub at: u64,
    /// Why it came back: picked up there, but not delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned: Option<String>,
}

/// How long a message waits to be picked up.
const OUTBOX_KEEPS: u64 = 24 * 3600;

/// How long `imkr outbox` shows one that came back.
const RETURNED_KEEPS: u64 = 7 * 24 * 3600;

fn outbox_dir() -> Result<std::path::PathBuf> {
    Ok(crate::persist::state_dir()?.join("outbox"))
}

/// The messages in this machine's outbox, each with its file, oldest first:
/// those waiting and those that came back. Old ones go.
pub fn outbox() -> Vec<(std::path::PathBuf, OutboxMessage)> {
    let Ok(dir) = outbox_dir() else {
        return Vec::new();
    };
    let ours = |path: &std::path::PathBuf| {
        path.extension()
            .is_some_and(|e| e == WAITING || e == RETURNED)
    };
    let entries = std::fs::read_dir(&dir).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries.map(|e| e.path()).filter(ours).collect();
    files.sort();
    let now = crate::persist::now();
    let mut found = Vec::new();
    for path in files {
        let Some(message) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<OutboxMessage>(&text).ok())
        else {
            continue;
        };
        let keeps = match message.returned {
            Some(_) => RETURNED_KEEPS,
            None => OUTBOX_KEEPS,
        };
        if message.at.saturating_add(keeps) < now {
            let _ = std::fs::remove_file(&path);
        } else {
            found.push((path, message));
        }
    }
    found
}

/// The endings of the files in the outbox. An imkr up to 0.21.228 hands out
/// whatever waits, so what came back has one of its own.
const WAITING: &str = "json";
const RETURNED: &str = "returned";

/// Puts `message` into this machine's outbox.
pub fn queue_outbox(message: &OutboxMessage) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = outbox_dir()?;
    std::fs::create_dir_all(&dir)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let kind = match message.returned {
        Some(_) => RETURNED,
        None => WAITING,
    };
    let path = dir.join(format!("{nanos}-{}.{kind}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(serde_json::to_string(message)?.as_bytes())?;
    Ok(())
}

/// Takes the messages for the machines `held` says out of this machine's
/// outbox, oldest first. Each is taken by renaming it first, so that two
/// takers never both get one.
pub fn take_outbox(held: impl Fn(&str) -> bool) -> Vec<OutboxMessage> {
    let mut taken = Vec::new();
    for (path, message) in outbox() {
        if message.returned.is_some() || !held(&message.machine) {
            continue;
        }
        let claimed = path.with_extension(format!("taken-{}", std::process::id()));
        if std::fs::rename(&path, &claimed).is_ok() {
            let _ = std::fs::remove_file(&claimed);
            taken.push(message);
        }
    }
    taken
}

/// Takes back a message from here that `machine` picked up but did not
/// deliver: kept for `imkr outbox`, and said where its sender sees it, in the
/// log of the pane it is from, else (it is from none, or its session has
/// ended) in every session here.
pub fn take_back(mut message: OutboxMessage) -> Result<()> {
    let line = crate::plain::line;
    message.at = crate::persist::now();
    message.returned = Some(line(&message.returned.unwrap_or_default()));
    queue_outbox(&message)?;
    let why = message.returned.unwrap_or_default();
    let text = message.text;
    let to = line(&format!(
        "{}:{}/{}",
        message.machine,
        message
            .session
            .as_deref()
            .unwrap_or(crate::protocol::DEFAULT_SESSION),
        message.who
    ));
    if let Some((None, session, pane)) = crate::app::sender_place(&message.from) {
        let told = Request::Overdue {
            pane,
            to: to.clone(),
            text,
            why: why.clone(),
        };
        let noted =
            crate::protocol::session_socket(&session).and_then(|socket| request_at(&socket, told));
        if noted.is_ok() {
            return Ok(());
        }
    }
    let text = format!("your message to {to} was not delivered: {why} (imkr outbox)");
    for session in crate::protocol::sessions() {
        let _ = crate::protocol::session_socket(&session)
            .and_then(|socket| request_at(&socket, Request::Flash { text: text.clone() }));
    }
    Ok(())
}

/// Who a message that `host` held for this machine is from, or why it is not
/// delivered: its outbox is its own word, and that goes for its agents and
/// its own user only, who is called `name` here whatever it says (#2076), and
/// its agents are at `host`.
fn heard_from(from: &str, host: &str, name: &Result<&str>) -> Result<String, String> {
    let user = match name {
        Ok(name) if crate::cli::claims_the_user(from) => Some(format!("the user at {name}")),
        _ => None,
    };
    let from = user.as_deref().unwrap_or(from);
    let machine = crate::machines::host_before_agents(host);
    crate::cli::from_machine(from, machine.as_ref().copied(), name.as_ref().copied())
        .map_err(|why| format!("not delivered: {host} held it; {why:#}"))
}

/// What the machine that held `message` is told of `error`: what a session
/// here answered, but not the path of one that could not be asked.
fn said_elsewhere(error: &anyhow::Error, message: &OutboxMessage) -> String {
    if !error.is::<std::io::Error>() {
        return format!("{error:#}");
    }
    let session = message.session.as_deref();
    format!(
        "session {} does not answer",
        session.unwrap_or(crate::protocol::DEFAULT_SESSION)
    )
}

/// Picks up what `host` holds for this machine (`imkr outbox take` there)
/// and delivers it here, as `imkr msg` would have. Says what came. What is
/// not delivered goes back with why, as its sender was told it would arrive.
pub fn fetch_outbox(host: &str) -> Vec<String> {
    let here = crate::protocol::machine_name();
    let Ok(text) = remote_output(host, &["outbox", "take", &here], "") else {
        // An imkr there from before the outbox.
        return Vec::new();
    };
    let messages: Vec<OutboxMessage> = serde_json::from_str(&text).unwrap_or_default();
    let mut done = Vec::new();
    if messages.is_empty() {
        return done;
    }
    let name = crate::machines::user_name_of(host);
    for message in messages {
        let socket = match &message.session {
            // It becomes a path: another machine's word must not lead to the
            // socket of another program.
            Some(name) if !crate::protocol::valid_session_name(name) => {
                Err(anyhow::anyhow!("no session has such a name"))
            }
            Some(name) => crate::protocol::session_socket(name),
            None => socket_path(),
        };
        let (to, text) = (message.who.clone(), message.text.clone());
        let heard = heard_from(&message.from, host, &name);
        let refused = heard.as_ref().err().cloned();
        let request = match heard {
            Ok(from) => Request::Message { to, text, from },
            Err(why) => Request::NotTaken {
                to,
                text,
                from: message.from.clone(),
                why,
            },
        };
        let delivered = socket.and_then(|socket| request_at(&socket, request));
        let why = match (delivered, refused) {
            (Ok(_), None) => {
                done.push(format!("message from {} to {}", message.from, message.who));
                continue;
            }
            (Ok(_), Some(why)) => why,
            (Err(e), None) => format!("not delivered: {}", said_elsewhere(&e, &message)),
            // A session still on an older imkr hangs up on the note. The
            // message stays refused.
            (Err(e), Some(why)) => {
                let e = said_elsewhere(&e, &message);
                format!("{why}; its session could not note it: {e}")
            }
        };
        eprintln!("outbox from {host}: message for {:?} {why}", message.who);
        let returned = OutboxMessage {
            returned: Some(why),
            ..message
        };
        let back = serde_json::to_string(&returned)
            .map_err(Into::into)
            .and_then(|text| remote_output(host, &["outbox", "returned"], &text));
        if let Err(e) = back {
            eprintln!("outbox from {host}: its sender could not be told: {e:#}");
        }
    }
    done
}

/// Starts each of `sessions` that does not run here, from its layout.
/// Returns those started. One that cannot start holds up none of the others:
/// the error comes after them, and says what was started.
pub fn restore_sessions(
    sessions: std::collections::BTreeMap<String, crate::persist::HiveSession>,
) -> Result<Vec<String>> {
    let (mut started, mut failed) = (Vec::new(), Vec::new());
    let names: Vec<String> = sessions.keys().cloned().collect();
    for (session, mut saved) in sessions {
        let runs = || session_socket(&session).is_ok_and(|s| UnixStream::connect(s).is_ok());
        // It was saved before its name was refused (#2110).
        let (name, said) = if crate::persist::kept_name(&session) && !runs() {
            // One from before ids gets the same each time.
            let id = format!("{session}-{}", saved.saved_at);
            let id = saved.layout.id.get_or_insert(id);
            let name = crate::persist::name_for_refused(&session, id, &names);
            let said = format!("{session} as {name}");
            (name, said)
        } else {
            (session.clone(), session)
        };
        match restore_session(&name, saved) {
            Ok(true) => started.push(said),
            Ok(false) => {}
            Err(e) => failed.push(format!("{e:#}")),
        }
    }
    if failed.is_empty() {
        return Ok(started);
    }
    if !started.is_empty() {
        failed.push(format!("started {}", started.join(", ")));
    }
    bail!("{}", failed.join("; "))
}

/// Starts `session` from its layout: false when it runs already.
///
/// Every failure names its session: the flash that says it is read by someone
/// who started several, or from another machine.
fn restore_session(session: &str, saved: crate::persist::HiveSession) -> Result<bool> {
    start_saved(session, saved).map_err(|e| failed_start(session, e))
}

fn start_saved(session: &str, mut saved: crate::persist::HiveSession) -> Result<bool> {
    let socket = session_socket(session)?;
    if UnixStream::connect(&socket).is_ok() {
        return Ok(false);
    }
    // A layout says itself for whom it runs. From a paired machine that
    // counts for its own panes only, and is not made one of them as with
    // `--by`: in a hive it may well name a pane of another machine.
    saved.layout.by = saved
        .layout
        .by
        .filter(|by| crate::cli::started_for(by).is_ok_and(|at| at == *by));
    // Nor does it change that of a session here, or whether it is a keeper's.
    if std::env::var_os(crate::pairing::GATED_ENV).is_some()
        && let Some(own) = crate::persist::dormant_session(session)
    {
        if own.name != session {
            bail!(
                "the session {} here has that name in another spelling",
                own.name
            );
        }
        saved.layout.by = own.layout.by;
        saved.layout.keeper = own.layout.keeper;
        saved.layout.unmarked = own.layout.unmarked;
    }
    // Resolve on the destination machine, before writing a layout or
    // starting a server. Pane spawning itself never creates directories.
    for pane in saved.layout.panes.values() {
        if let Some(dir) = &pane.cwd {
            let dir = crate::template::home_dir(dir);
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("cannot create directory {}", dir.display()))?;
        }
    }
    // The server brings back what it finds in its state file.
    let path = crate::persist::path_for(session)?;
    crate::persist::write(&path, &crate::persist::to_json(&saved.layout)?)?;
    if let Err(e) = start_server(&socket, Some(session)) {
        // A layout without a server lists as "stopped", as if it had run:
        // a server that was never started leaves nothing behind. One that
        // started but has not answered yet may still come, and needs it.
        if never_started(&e) && UnixStream::connect(&socket).is_err() {
            let _ = std::fs::remove_file(&path);
        }
        return Err(e);
    }
    Ok(true)
}

/// What a failed `start_saved` says: always with the session's name,
/// and "did not start" only where that is certain.
fn failed_start(session: &str, e: anyhow::Error) -> anyhow::Error {
    if never_started(&e) {
        e.context(format!("session {session} did not start"))
    } else if e.is::<NoAnswer>() {
        e
    } else {
        e.context(format!("session {session}"))
    }
}

/// The server process could not be started at all.
#[derive(Debug)]
pub struct NotSpawned(String);
impl std::fmt::Display for NotSpawned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NotSpawned {}

/// The server process was started, but its socket did not answer in time:
/// it may still come up.
#[derive(Debug)]
pub struct NoAnswer(String);
impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NoAnswer {}

fn never_started(e: &anyhow::Error) -> bool {
    e.chain()
        .any(<dyn std::error::Error + 'static>::is::<NotSpawned>)
}

/// Starts session `name` here with `layout`, unless it runs. True when
/// it was started.
pub fn start_from(name: &str, layout: crate::persist::Saved) -> Result<bool> {
    let session = crate::persist::HiveSession {
        saved_at: crate::persist::now(),
        layout,
    };
    restore_session(name, session)
}

/// Has `host` start session `name` with `layout`, unless it runs there.
pub fn start_from_on(host: &str, name: &str, layout: crate::persist::Saved) -> Result<bool> {
    // A hive's session would get another name there than the one asked for.
    crate::persist::check_name(name)?;
    let session = crate::persist::HiveSession {
        saved_at: crate::persist::now(),
        layout,
    };
    let started = remote_restore(host, &[(name.to_owned(), session)].into())?;
    Ok(!started.is_empty())
}

#[derive(Debug)]
pub struct RemoteRejected(pub String);
impl std::fmt::Display for RemoteRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for RemoteRejected {}

/// Another machine did not end in time: whether it did what it was asked
/// to is not known.
#[derive(Debug)]
pub struct TookTooLong {
    host: String,
    within: std::time::Duration,
}
impl std::fmt::Display for TookTooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: no answer within {} s",
            self.host,
            self.within.as_secs()
        )
    }
}
impl std::error::Error for TookTooLong {}

/// Another machine was cut off because it printed more than `MAX_OUTPUT`:
/// it ran what it was asked to, how far is not known.
#[derive(Debug)]
pub struct PrintedTooMuch(pub String);
impl std::fmt::Display for PrintedTooMuch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PrintedTooMuch {}

/// Whether `e` leaves open if the other machine did what it was asked to:
/// then it is neither refused nor to be asked again some other way.
pub fn may_have_happened(e: &anyhow::Error) -> bool {
    e.is::<TookTooLong>() || e.is::<PrintedTooMuch>()
}

/// How long another machine may take for what is quick there. ssh itself
/// notices a connection that is gone, not an imkr that hangs or a machine
/// that keeps one waiting.
const QUICK: std::time::Duration = std::time::Duration::from_mins(1);

/// For what starts an agent there or asks the user at that machine.
pub const STARTS_WITHIN: std::time::Duration = std::time::Duration::from_mins(5);

/// Runs `imkr args...` on `host` through ssh without prompting, with
/// `input` on its stdin, and returns what it printed. Ends after `QUICK`.
pub fn remote_output(host: &str, args: &[&str], input: &str) -> Result<String> {
    remote_output_within(host, args, input, QUICK)
}

/// The exit code with which ssh says that it failed itself, not the command
/// it ran.
pub const SSH_FAILED: i32 = 255;

/// Runs `imkr args…` on `host` over ssh with `input` on its stdin: how it
/// ended and what it printed, `None` if `within` passed first.
pub fn remote_ended(
    host: &str,
    args: &[&str],
    input: &str,
    within: Option<std::time::Duration>,
) -> Result<Option<std::process::Output>> {
    // The gate of a paired machine would refuse it. `screen allow` and `wabe
    // install` it does refuse, and takes from the user's own login.
    debug_assert!(
        matches!(args, ["screen", ..] | ["wabe", "install"]) || crate::pairing::sends(args),
        "{args:?} is not in pairing::SENT"
    );
    let mut command = Command::new("ssh");
    command
        .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
        .args(crate::machines::ssh_to(host)?)
        .arg(remote_command(args));
    output_within(command, input, within).map_err(|e| match e.kind() {
        std::io::ErrorKind::FileTooLarge => PrintedTooMuch(format!("{host}: {e}")).into(),
        _ => anyhow::Error::new(e).context("could not run ssh"),
    })
}

/// `remote_output`, ended with `TookTooLong` after `within`.
pub fn remote_output_within(
    host: &str,
    args: &[&str],
    input: &str,
    within: std::time::Duration,
) -> Result<String> {
    let output = remote_ended(host, args, input, Some(within))?.ok_or_else(|| TookTooLong {
        host: host.to_owned(),
        within,
    })?;
    if !output.status.success() {
        let why = crate::plain::output(&String::from_utf8_lossy(&output.stderr));
        let message = format!("{host}: {}", why.trim());
        if output.status.code().is_some_and(|code| code != SSH_FAILED) {
            return Err(RemoteRejected(message).into());
        }
        bail!(message);
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// More than this no command prints here: a machine that never stops
/// would fill the memory.
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;

/// Runs `command` with `input` on its stdin and what it prints collected,
/// `None` if `within` passed first: then it is killed. An error if it
/// prints more than `MAX_OUTPUT`.
pub(crate) fn output_within(
    command: Command,
    input: &str,
    within: Option<std::time::Duration>,
) -> std::io::Result<Option<std::process::Output>> {
    output_up_to(command, input, within, MAX_OUTPUT)
}

/// `output_within` for at most `max` bytes. Input and output move on
/// threads of their own, so neither waits for the other.
fn output_up_to(
    mut command: Command,
    input: &str,
    within: Option<std::time::Duration>,
    max: u64,
) -> std::io::Result<Option<std::process::Output>> {
    use std::io::{Error, ErrorKind, Read};
    use std::thread::JoinHandle;

    /// Reads up to one byte more than `max`, to tell that there is more.
    fn read(pipe: impl Read + Send + 'static, max: u64) -> JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.take(max.saturating_add(1)).read_to_end(&mut bytes);
            bytes
        })
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = within.map(|within| std::time::Instant::now() + within);
    let input = input.as_bytes().to_vec();
    let mut stdin = child.stdin.take();
    std::thread::spawn(move || {
        if let Some(stdin) = stdin.as_mut() {
            let _ = stdin.write_all(&input);
        }
    });
    let no_pipe = || Error::other("no pipe to the command");
    let mut stdout = Some(read(child.stdout.take().ok_or_else(no_pipe)?, max));
    let mut stderr = Some(read(child.stderr.take().ok_or_else(no_pipe)?, max));
    let (mut printed, mut said) = (Vec::new(), Vec::new());
    loop {
        for (reading, bytes) in [(&mut stdout, &mut printed), (&mut stderr, &mut said)] {
            if let Some(ended) = reading.take_if(|r| r.is_finished()) {
                *bytes = ended.join().unwrap_or_default();
            }
        }
        if [&printed, &said].iter().any(|b| b.len() as u64 > max) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::new(
                ErrorKind::FileTooLarge,
                format!("it printed more than {max} bytes"),
            ));
        }
        // What it started may still hold the pipes after its end.
        if let Some(status) = child.try_wait()?
            && stdout.is_none()
            && stderr.is_none()
        {
            return Ok(Some(std::process::Output {
                status,
                stdout: printed,
                stderr: said,
            }));
        }
        if deadline.is_some_and(|at| std::time::Instant::now() >= at) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Has `host` start those of `sessions` that do not run there.
fn remote_restore(
    host: &str,
    sessions: &std::collections::BTreeMap<String, crate::persist::HiveSession>,
) -> Result<Vec<String>> {
    let layouts = serde_json::to_string(sessions)?;
    let started = remote_output_within(host, &["hive", "start"], &layouts, STARTS_WITHIN)?;
    Ok(serde_json::from_str(&started)?)
}

/// Whether `name` belongs to the agent process that runs imkr rather than
/// to the user: Claude Code's markers of its own session.
fn is_agent_session_var(name: &str) -> bool {
    name == "CLAUDECODE"
        || name.starts_with("CLAUDE_CODE_")
        || name == "CLAUDE_PID"
        || name == "CLAUDE_EFFORT"
        || name == "CODEX_SESSION_ID"
        || name == "CODEX_THREAD_ID"
}

/// Whether `path`, the socket a new server is waited for on, is the one
/// `IMKR_SOCKET` names. Then the server must keep the variable: without it
/// the server listens on its session's socket in the runtime directory, and
/// `imkr new --start` in a test world waited in vain on the world's own.
fn is_own_socket(path: &Path, imkr_socket: Option<&std::ffi::OsStr>) -> bool {
    imkr_socket.is_some_and(|socket| Path::new(socket) == path)
}

/// Starts a server in the background and connects to it. With `session`,
/// the server is that named session, whatever this process was started for.
pub fn start_server(path: &Path, session: Option<&str>) -> Result<UnixStream> {
    start_server_in(path, session, None)
}

/// `start_server`, with the first shell in `dir` when given: a program
/// typed into it for `imkr new --start` starts there without a `cd`.
pub fn start_server_in(
    path: &Path,
    session: Option<&str>,
    dir: Option<&Path>,
) -> Result<UnixStream> {
    // Every new session comes by here, also one asked for by name only.
    if !is_own_socket(path, std::env::var_os("IMKR_SOCKET").as_deref()) {
        let own = crate::protocol::session_name();
        crate::persist::path_for(session.unwrap_or(&own))?;
    }
    // A socket file without a server behind it is left over from a crash.
    let _ = std::fs::remove_file(path);

    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path.with_extension("log"))?;
    // Said in the log as well: it stayed empty when the server never ran,
    // and nothing told why a session came up as stopped.
    let mut said = log.try_clone()?;
    let exe = crate::protocol::own_exe()?;
    // Named in itself: most callers say it as it is, without `failed_start`.
    let name = session
        .map(str::to_owned)
        .or_else(|| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| path.display().to_string());
    // In a cgroup of its own where systemd is there to make one: an
    // out-of-memory kill then ends this session, not every session its
    // starter started (`platform::in_own_scope`).
    let scoped = crate::platform::in_own_scope(&exe, &name);
    let mut in_scope = scoped.is_some();
    let first = scoped.unwrap_or_else(|| Command::new(&exe));
    let mut child = spawn_server(first, session, path, dir, &log, &exe, &mut said)?;

    let mut answer = None;
    for _ in 0..100 {
        answer = UnixStream::connect(path).ok();
        if answer.is_some() {
            break;
        }
        // `systemd-run` refused (a user manager that is going down, a
        // property it does not know): the session still has to start.
        if in_scope
            && child
                .try_wait()
                .is_ok_and(|end| end.is_some_and(|s| !s.success()))
        {
            let _ = writeln!(
                said,
                "the server did not start in a scope of its own, see above; \
                 starting it without one"
            );
            in_scope = false;
            child = spawn_server(
                Command::new(&exe),
                session,
                path,
                dir,
                &log,
                &exe,
                &mut said,
            )?;
        }
        thread::sleep(Duration::from_millis(20));
    }
    // Once it ends somebody has to take note, or it stays as a zombie for as
    // long as the program that started it: an app, or another server.
    thread::spawn(move || child.wait());
    answer.ok_or_else(|| {
        NoAnswer(format!(
            "session {name} has not answered yet: its server started but did not answer \
             within 2 s, see {}",
            path.with_extension("log").display()
        ))
        .into()
    })
}

/// Starts `cmd`, which runs `exe` (directly or through `systemd-run`), as
/// the server of `session`, its stderr in `log`.
fn spawn_server(
    mut cmd: Command,
    session: Option<&str>,
    path: &Path,
    dir: Option<&Path>,
    log: &File,
    exe: &Path,
    said: &mut File,
) -> Result<Child> {
    if let Some(name) = session {
        cmd.env("IMKR_SESSION", name);
        if !is_own_socket(path, std::env::var_os("IMKR_SOCKET").as_deref()) {
            cmd.env_remove("IMKR_SOCKET");
        }
    }
    // Started by an agent, e.g. a session from a template, the server must
    // not pass the agent's own session on to every pane: a Claude Code there
    // would take itself for that agent's child and stop saving transcripts.
    // The panes' shells set the user's own variables again.
    for (name, _) in std::env::vars_os() {
        if is_agent_session_var(&name.to_string_lossy()) || name == crate::surface::RELAYED {
            cmd.env_remove(&name);
        }
    }
    if let Some(dir) = dir {
        let dir = crate::template::home_dir(dir);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create session directory {}", dir.display()))?;
        cmd.current_dir(dir);
    }
    cmd.arg("server")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.try_clone()?);
    // Closing this terminal must not kill the server.
    crate::platform::detach(&mut cmd);
    cmd.spawn().map_err(|e| {
        let why = format!("failed to start the imkr server {}: {e}", exe.display());
        let _ = writeln!(said, "{why}");
        NotSpawned(why).into()
    })
}

/// `imkr proxy`: connects stdin and stdout to this machine's server, for a
/// client elsewhere that came through ssh. With `start`, starts the server
/// first if there is none.
pub fn proxy(start: bool) -> Result<()> {
    let path = socket_path()?;
    // A client in a pane of this very session, come back through ssh.
    if let Ok(from) = std::env::var(FROM_PANE_OF)
        && let Some((machine, socket)) = from.split_once(' ')
        && machine == crate::protocol::machine_id()
        && crate::platform::same_file(Path::new(socket), &path)
    {
        bail!(nested(&crate::protocol::session_name()));
    }
    let stream = match UnixStream::connect(&path) {
        Ok(stream) => stream,
        Err(_) if start => start_server(&path, None)?,
        Err(_) => bail!("no imkr server running"),
    };
    // Raw fds and plain reads and writes: frames must reach the other side
    // right away, not when a buffer fills up.
    // SAFETY: fds 0 and 1 are stdin and stdout, used by nothing else here.
    let (mut input, mut out) = unsafe { (File::from_raw_fd(0), File::from_raw_fd(1)) };
    out.write_all(&[PROXY_READY])?;
    let mut to_server = stream.try_clone()?;
    thread::spawn(move || {
        let _ = pass_on(&mut input, &mut to_server);
        // The client is gone: the server drops the connection, which ends
        // the copy below.
        let _ = to_server.shutdown(std::net::Shutdown::Write);
    });
    let mut from_server = stream;
    pass_on(&mut from_server, &mut out)?;
    Ok(())
}

/// Set for `imkr proxy` by a client started in a pane: `MACHINE-ID SOCKET`,
/// the machine and the socket path of the server that pane belongs to.
/// Nothing secret: the id goes along with `machines::CALLER_ENV` too. The
/// gate lets it through (`pairing::allowed`).
pub const FROM_PANE_OF: &str = "IMKR_FROM_PANE_OF";

/// Refuses to show, in one of its own panes, the session that pane belongs
/// to: the pane would show the session showing the pane, ever smaller, and
/// the server would draw it again without end. `IMKR_PANE` unset lets it.
fn refuse_own_session(target: &Path) -> Result<()> {
    match crate::protocol::own_server() {
        Some(own) if crate::platform::same_file(&own, target) => {
            let name = target
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map_or_else(crate::protocol::session_name, |name| {
                    crate::protocol::current_session_name(name)
                });
            bail!(nested(&name))
        }
        _ => Ok(()),
    }
}

/// Why a client in a pane of session `name` does not show `name`.
fn nested(name: &str) -> String {
    format!(
        "this pane belongs to session {name}: showing {name} here would show it inside itself, \
         over and over. Another session: imkr -s NAME (imkr ls lists them); \
         to nest it anyway, start imkr with env -u IMKR_PANE"
    )
}

/// Copies `from` to `to` until `from` ends, each read as soon as it comes.
fn pass_on(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => to.write_all(&buf[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Whether `event` is Ctrl+V pressed, without other modifiers.
fn is_ctrl_v(event: &Event) -> bool {
    matches!(
        event,
        Event::Key(crossterm::event::KeyEvent {
            code: crossterm::event::KeyCode::Char('v'),
            modifiers: crossterm::event::KeyModifiers::CONTROL,
            kind: crossterm::event::KeyEventKind::Press,
            ..
        })
    )
}

#[cfg(test)]
pub(crate) mod tests {
    /// There it would run under another name than the one asked for.
    #[test]
    fn no_other_machine_is_asked_for_a_refused_name() {
        let none = std::collections::BTreeMap::new();
        let layout = crate::persist::Saved::new(1, none, std::collections::BTreeMap::new());
        let said = super::start_from_on("-nowhere", "contacts", layout).unwrap_err();
        assert!(said.to_string().contains("contacts"), "{said:#}");
    }

    /// A switch ends what an entry of the hive does not have: with this
    /// machine in it twice, all of it, and the question named none of them.
    #[test]
    fn a_machine_twice_in_a_hive_is_one_with_the_sessions_of_both() {
        use std::collections::BTreeMap;
        let session = |name: &str| {
            let layout = crate::persist::Saved::new(1, BTreeMap::new(), BTreeMap::new());
            let saved_at = 1;
            (
                name.to_owned(),
                crate::persist::HiveSession { saved_at, layout },
            )
        };
        let here = |sessions| crate::persist::HiveMachine {
            name: "here".into(),
            hostname: crate::protocol::machine_name(),
            id: crate::protocol::machine_id(),
            sessions,
        };
        let hive = crate::persist::Hive {
            machine: crate::protocol::machine_name(),
            machine_id: crate::protocol::machine_id(),
            sessions: [session("work")].into(),
            machines: vec![here(BTreeMap::new()), here([session("play")].into())],
            ..crate::persist::Hive::default()
        };
        let hosts = hive_hosts(hive, &[]);
        assert_eq!(hosts.len(), 1);
        assert!(hosts[0].0.is_none());
        let names: Vec<_> = hosts[0].1.sessions.keys().collect();
        assert_eq!(names, ["play", "work"]);
    }

    /// A machine whose imkr hangs ends at the deadline, and what it
    /// started is killed: an answer to a phone does not wait for ever.
    #[test]
    fn a_command_that_hangs_ends_at_its_deadline() {
        let mut command = Command::new("sh");
        command.args(["-c", "cat >/dev/null; exec sleep 30"]);
        let started = std::time::Instant::now();
        let out = output_within(command, "x", Some(std::time::Duration::from_millis(300))).unwrap();
        assert!(out.is_none());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
    }

    /// Large input and output both go through, neither waiting for the
    /// other, and without a deadline nothing is cut.
    #[test]
    fn a_command_gets_its_input_and_gives_its_output() {
        let input = "x".repeat(1 << 20);
        let mut command = Command::new("sh");
        command.args(["-c", "cat; echo done >&2; exit 3"]);
        let out = output_within(command, &input, Some(std::time::Duration::from_secs(20)))
            .unwrap()
            .unwrap();
        assert_eq!(out.stdout.len(), input.len());
        assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "done");
        assert_eq!(out.status.code(), Some(3));
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 0.5; echo late"]);
        let out = output_within(command, "", None).unwrap().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "late");
    }

    use super::*;

    /// ssh takes the first value it is given for an option.
    #[test]
    fn reaching_a_machine_again_shares_no_connection_and_starts_nothing() {
        let ssh = proxy_on("some-host", Some("work"), false, &AGAIN).unwrap();
        let args: Vec<_> = ssh.get_args().map(|a| a.to_string_lossy()).collect();
        let path = args.iter().find(|a| a.starts_with("ControlPath="));
        assert_eq!(path.unwrap(), "ControlPath=none");
        assert!(!args.last().unwrap().contains("--start"), "{args:?}");
    }

    #[test]
    fn only_a_machine_out_of_reach_is_tried_again() {
        let again = |code, said: &str| {
            let said = said.to_owned();
            Unreached::Ended { code, said }.worth_another_try()
        };
        assert!(Unreached::Silent.worth_another_try());
        assert!(again(Some(255), "connect to host box: No route to host"));
        assert!(!again(Some(255), "me@box: Permission denied (publickey)."));
        assert!(!again(Some(255), "Host key verification failed."));
        let refused = "Received disconnect from 192.0.2.1 port 22:2: \
                       Too many authentication failures\n\
                       Disconnected from 192.0.2.1 port 22";
        assert!(!again(Some(255), refused));
        assert!(!again(Some(1), "no imkr server running"));
        assert!(!again(Some(127), "imkr: command not found"));
    }

    /// `imkr update` hangs up on who just came: the server is there again at
    /// once. One that is gone, or never takes anyone, is given up.
    #[test]
    fn a_server_that_hung_up_without_a_word_is_tried_again_for_a_while() {
        let socket = crate::testdir::root().join("unheard.sock");
        let _ = std::fs::remove_file(&socket);
        let server = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let first = UnixStream::connect(&socket).unwrap();
        drop(server.accept().unwrap());
        let first = Conn::local(first, &socket).unwrap();
        let mut unheard = Unheard::new(first.socket.clone().unwrap());
        assert!(unheard.again().is_some());
        assert!(unheard.again().is_some());
        unheard.until = Some(Instant::now());
        assert!(unheard.again().is_none());
        // Gone with its socket: a child that a test beside this one has just
        // forked holds the listener until its exec, and takes connections.
        drop(server);
        std::fs::remove_file(&socket).unwrap();
        assert!(Unheard::new(socket.clone()).again().is_none());
        // Killed, it leaves its socket, which refuses.
        let _left = refusing_socket(&socket);
        let refused = UnixStream::connect(&socket).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
        assert!(Unheard::new(socket).again().is_none());
    }

    /// A socket at `path` that refuses everyone, like one whose server was
    /// killed. Nothing ever listens on it, so it does so too while a child
    /// of another test holds it.
    pub(crate) fn refusing_socket(path: &Path) -> std::os::fd::OwnedFd {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: takes no pointers.
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        assert!(fd >= 0, "{}", io::Error::last_os_error());
        // SAFETY: just made, and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: plain numbers, for which all zeroes is a value.
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        address.sun_family = libc::sa_family_t::try_from(libc::AF_UNIX).unwrap();
        let path = path.as_os_str().as_bytes();
        assert!(path.len() < address.sun_path.len());
        for (to, from) in address.sun_path.iter_mut().zip(path) {
            *to = libc::c_char::from_ne_bytes([*from]);
        }
        let size = libc::socklen_t::try_from(std::mem::size_of_val(&address)).unwrap();
        // SAFETY: `address` is a whole `sockaddr_un` of `size` bytes, its
        // path ends with a zero, and it lives through the call.
        let bound = unsafe { libc::bind(fd.as_raw_fd(), (&raw const address).cast(), size) };
        assert_eq!(bound, 0, "{}", io::Error::last_os_error());
        fd
    }

    /// The one that answers next is there already: `Place::Here` and `imkr
    /// msg --wait` ask again only after this.
    #[test]
    fn a_server_that_hangs_up_before_it_is_asked_has_cut_off() {
        for within in [None, LIST_WITHIN] {
            let (mut stream, server) = UnixStream::pair().unwrap();
            drop(server);
            let refused = ask(&mut stream, Request::List, within).unwrap_err();
            assert!(cut_off(&refused), "{refused:#}");
        }
    }

    /// A server of before 0.21.229 that could not become the next one is
    /// told by answering on, one that could by its end, also when that takes
    /// long.
    #[test]
    fn an_update_is_over_when_the_server_that_was_asked_is_gone() {
        for (name, becomes) in [("upgrade-stays", false), ("upgrade-goes", true)] {
            let dir = crate::testdir::root().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("s.sock");
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            let server = thread::spawn(move || {
                let answer = |stream: &mut UnixStream| {
                    ClientMsg::read_from(stream).unwrap();
                    let reply = Ok(serde_json::json!({ "panes": 2 }));
                    ServerMsg::Reply(reply).write_to(stream).unwrap();
                };
                let (mut asked, _) = listener.accept().unwrap();
                answer(&mut asked);
                // Asked again, as it takes longer than `within`.
                let (mut again, _) = listener.accept().unwrap();
                if becomes {
                    drop((asked, again));
                } else {
                    answer(&mut again);
                    // Until the client gives up.
                    let _ = ClientMsg::read_from(&mut asked);
                }
            });
            let within = std::time::Duration::from_millis(50);
            let kept = upgrade_within(&path, Path::new("/bin/true"), within);
            assert_eq!(kept.ok(), becomes.then_some(2), "{name}");
            server.join().unwrap();
        }
    }

    /// A surface that is only asked and told to open links.
    #[derive(Default)]
    struct Asked {
        answers: Mutex<Vec<&'static str>>,
        questions: Mutex<Vec<String>>,
        opened: Mutex<Vec<String>>,
        in_sight: bool,
    }

    impl Surface for Asked {
        fn open(&self) -> io::Result<()> {
            unreachable!()
        }
        fn close(&self) {
            unreachable!()
        }
        fn output(&self) -> Box<dyn Write + '_> {
            unreachable!()
        }
        fn size(&self) -> io::Result<(u16, u16)> {
            Ok((80, 24))
        }
        fn cell(&self) -> Option<(u16, u16)> {
            None
        }
        fn graphics(&self) -> bool {
            false
        }
        fn in_sight(&self) -> bool {
            self.in_sight
        }
        fn next_event(&self) -> io::Result<Event> {
            unreachable!()
        }
        fn can_ask(&self) -> bool {
            true
        }
        fn ask(&self, question: &str) -> io::Result<Option<String>> {
            self.questions.lock_ok().push(question.to_owned());
            Ok(self.answers.lock_ok().pop().map(str::to_owned))
        }
        fn open_url(&self, url: &str) {
            self.opened.lock_ok().push(url.to_owned());
        }
    }

    /// A yes counts only from a client that says so.
    #[test]
    fn a_client_says_whether_its_surface_is_in_sight() {
        for in_sight in [true, false] {
            let surface = Arc::new(Asked {
                in_sight,
                ..Asked::default()
            });
            assert_eq!(caps(&Client::new(surface, None, "one")).in_sight, in_sight);
        }
    }

    /// The server may be another machine's: a surface gets no other address.
    #[test]
    fn a_surface_is_given_only_links_that_may_be_opened() {
        let surface = Asked::default();
        for url in ["javascript:alert(1)", "https://a.example", "-h", "ssh://x"] {
            open_url(&surface, url);
        }
        assert_eq!(*surface.opened.lock_ok(), ["https://a.example"]);
    }

    #[test]
    fn a_session_name_is_asked_for_until_it_is_one() {
        let surface = Asked::default();
        *surface.answers.lock_ok() = vec!["work\n", "no name\n"];
        let name = ask_session_name(&surface, Some("box"), "box is away\n");
        assert_eq!(name.unwrap(), "work");
        let asked = surface.questions.lock_ok().clone();
        assert!(asked[0].starts_with("box is away\nNo session"), "{asked:?}");
        assert!(!asked[0].contains("letters, digits"), "{asked:?}");
        assert!(
            asked[1].contains("\"no name\": letters, digits"),
            "{asked:?}"
        );
        // They left without an answer.
        assert!(ask_session_name(&surface, Some("box"), "").is_err());
    }

    #[test]
    fn a_server_sends_the_client_only_where_the_user_could_go() {
        let here = crate::protocol::machine_name();
        let place = |target: &str| switch_place(target, Some("box")).ok();
        let at = |host: Option<&str>| Some((host.map(str::to_owned), "work".to_owned()));
        assert_eq!(place("work"), at(Some("box")));
        assert_eq!(place("work#3"), at(Some("box")));
        assert_eq!(place(&format!("{here}:work#new")), at(None));
        assert_eq!(place("me@other.example:work"), at(Some("me@other.example")));
        // A machine in the register goes by any name its user gave it.
        assert_eq!(place("Anna's Mac:work"), at(Some("Anna's Mac")));
        for bad in [
            "../../x",
            &format!("{here}:../../x"),
            "other:/tmp/x",
            "other:",
            "",
            ":work",
            "-oProxyCommand=x:work",
            "other\nevil:work",
            "other\x1b[2J:work",
            &format!("{}:work", "a".repeat(256)),
        ] {
            assert_eq!(place(bad), None, "{bad:?}");
        }
    }

    /// Cut off, an event counts as typed for `reconnect`; else it reaches
    /// the session, or the image pasted with it does.
    #[test]
    fn input_goes_where_the_line_goes() {
        let client = Client::new(Arc::new(Terminal::new()), None, "work");
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (tell, news) = mpsc::channel();
        let (typed, at) = (|| Event::Paste("x".into()), Instant::now());
        *client.line.lock_ok() = Line::Down(tell);
        pass_on_input(&client, (typed(), at), None);
        assert!(
            matches!(news.try_recv(), Ok(News::Typed(event, then)) if event == typed() && then == at)
        );
        *client.line.lock_ok() = Line::Up(Box::new(Kept(Arc::clone(&sent))));
        let image = paste_image((b"png".to_vec(), "png"));
        pass_on_input(&client, (typed(), at), None);
        pass_on_input(&client, (typed(), at), Some(image));
        let bytes = sent.lock_ok().clone();
        let mut read = bytes.as_slice();
        let mut next = || ClientMsg::read_from(&mut read).unwrap().unwrap();
        assert_eq!(next(), ClientMsg::Event(typed()));
        assert!(matches!(
            next(),
            ClientMsg::Request(Request::PasteImage { .. })
        ));
    }

    /// An older server lets a client go that says what it does not know.
    #[test]
    fn a_mark_is_answered_to_the_server_that_sent_it() {
        let client = Client::new(Arc::new(Asked::default()), None, "work");
        *client.marked.lock_ok() = Some(7);
        let (ours, mut server) = UnixStream::pair().unwrap();
        let mut conn = Conn::local(ours, Path::new("work.sock")).unwrap();
        assert!(greet(&client, &mut conn, &mut client.line.lock_ok(), false, &[]).unwrap());
        client.confirm();
        *client.marked.lock_ok() = Some(8);
        client.confirm();
        client.confirm();
        drop(conn);
        let told: Vec<_> =
            std::iter::from_fn(|| ClientMsg::read_from(&mut server).unwrap()).collect();
        assert_eq!(told.len(), 3, "{told:?}");
        assert_eq!(told[2], ClientMsg::Marked(8));
    }

    /// Only a server on another machine, and only away from that machine:
    /// by its name, or by the address it gives for it.
    #[test]
    fn the_own_server_and_one_staying_at_home_may_send_the_client_on() {
        let way = |host: &str, address: Option<&str>| {
            let address = address.map(|address| crate::machines::Route {
                address: address.into(),
                user: String::new(),
            });
            Some((host.to_owned(), address))
        };
        let left = |from: &Way, to: &Way| sent_off(from, to).is_some();
        let there = way("box", Some("100.64.0.1"));
        assert_eq!(sent_off(&there, &None).as_deref(), Some("box"));
        assert!(left(&there, &way("third", Some("100.64.0.3"))));
        assert!(left(&there, &way("box", Some("100.64.0.3"))));
        assert!(!left(&there, &there.clone()));
        assert!(!left(&way("box", None), &way("box", None)));
        assert!(!left(&None, &there));
        assert!(!left(&None, &None));
    }

    /// Keeps what is written to it.
    struct Kept(Arc<Mutex<Vec<u8>>>);

    impl Write for Kept {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock_ok().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_session_that_did_not_come_back_is_named_once() {
        let slow = NoAnswer("session api has not answered yet: see the log".into());
        let line = came_back("api", Err(slow.into()));
        assert_eq!(line.matches("api").count(), 1, "{line}");
        let gone = NotSpawned("failed to start the imkr server /x: gone".into());
        let line = came_back("api", Err(gone.into()));
        assert_eq!(
            line,
            "api did not come back: failed to start the imkr server /x: gone"
        );
    }

    #[test]
    fn words_are_quoted_for_sh() {
        assert_eq!(sh_quote("claude"), "claude");
        assert_eq!(sh_quote("~/a b"), "'~/a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(sh_quote(""), "''");
        // Each word arrives as one, through the login shell's `-lc` too.
        let line = remote_command(&["msg", "--from", "the user at x", "it's"]);
        assert!(line.starts_with("exec \"${SHELL:-sh}\" -lc '"), "{line}");
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(line.replace("exec imkr", "printf '[%s]' "))
            .env("SHELL", "/bin/sh")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "[msg][--from][the user at x][it's]"
        );
    }

    #[test]
    fn tailnet_peers_by_their_magicdns_name() {
        let status = serde_json::json!({
            "Self": { "HostName": "laptop", "DNSName": "laptop.tail1234.ts.net.", "OS": "linux" },
            "Peer": {
                "a": { "HostName": "BuildBox", "DNSName": "build.tail1234.ts.net.", "OS": "linux", "Online": true },
                "b": { "HostName": "pixel", "DNSName": "pixel.tail1234.ts.net.", "OS": "android", "Online": true },
                "c": { "HostName": "Desk", "DNSName": "", "OS": "macOS", "Online": false }
            }
        });
        let peers = parse_tailnet(&status);
        let names: Vec<&str> = peers.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["build", "desk"]);
        assert!(peers[0].online && !peers[1].online);
    }

    #[test]
    fn a_server_started_for_the_imkr_socket_keeps_it() {
        let world = Path::new("/tmp/world/server.sock");
        // `imkr new --start` in a test world: the server listens there.
        assert!(is_own_socket(world, Some(world.as_os_str())));
        // Another session, started from a pane or a test world: its own
        // socket in the runtime directory, not the caller's.
        let other = Path::new("/run/user/1000/imkr/api.sock");
        assert!(!is_own_socket(other, Some(world.as_os_str())));
        assert!(!is_own_socket(other, None));
    }

    #[test]
    fn the_agents_own_session_stays_out_of_new_servers() {
        for name in [
            "CLAUDECODE",
            "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_PID",
            "CODEX_THREAD_ID",
        ] {
            assert!(is_agent_session_var(name), "{name}");
        }
        for name in [
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "HOME",
            "IMKR_SESSION",
            "PATH",
        ] {
            assert!(!is_agent_session_var(name), "{name}");
        }
    }

    /// A session that takes the pane list request and never answers is
    /// given up on, so the list of all the others goes on.
    #[test]
    fn a_hanging_session_does_not_hold_up_the_list() {
        let dir = crate::testdir::root().join("hanging-session");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hangs.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let started = std::time::Instant::now();
        let reply = super::request_within(
            &path,
            crate::protocol::Request::List,
            Some(std::time::Duration::from_millis(300)),
        );
        assert!(reply.is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        drop(listener);
    }

    /// #2076: any machine asked could write as the user of any other.
    #[test]
    fn an_outbox_speaks_for_its_own_machines_user_only() {
        for from in [
            "the user at laptop",
            "the user at Bob",
            "the user at bob ",
            "The user on pixel",
            "The  user on bob",
            "\u{200b}the user",
            "the user",
            "the user at bob",
        ] {
            let heard = heard_from(from, "bob", &Ok("bob"));
            assert_eq!(heard.as_deref(), Ok("the user at bob"), "{from:?}");
            let nobody = heard_from(from, "bob", &Err(anyhow::anyhow!("two of them")));
            assert!(nobody.unwrap_err().contains("two of them"), "{from:?}");
        }
        // Its agents are there, whatever it says (#2082).
        for from in ["claude@bob:x/0", "claude@carol:x/0", "claude@x/0"] {
            let heard = heard_from(from, "bob", &Ok("bob"));
            assert_eq!(heard.as_deref(), Ok("claude@bob:x/0"));
        }
        // No words that could pass for someone's (#2082).
        for from in [
            "From the user at laptop",
            "th\u{435} user at laptop",
            "them",
        ] {
            let refused = heard_from(from, "bob", &Ok("bob")).unwrap_err();
            assert!(refused.contains("bob held it"), "{refused}");
        }
    }

    /// #2069: a machine cut off at the deadline may have done it.
    #[test]
    fn only_a_machine_cut_off_may_have_done_what_it_was_asked() {
        let late = TookTooLong {
            host: "box".into(),
            within: STARTS_WITHIN,
        };
        assert!(may_have_happened(&late.into()));
        assert!(may_have_happened(&PrintedTooMuch("box".into()).into()));
        assert!(!may_have_happened(&RemoteRejected("box".into()).into()));
        assert!(!may_have_happened(&anyhow::anyhow!("box: no route")));
    }

    /// #2064: a machine that never stops printing or never ends.
    #[test]
    fn a_command_ends_at_its_size_and_its_time() {
        use std::time::{Duration, Instant};
        let sh = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            command
        };
        let within = Some(Duration::from_secs(20));
        let start = Instant::now();
        for endless in ["exec cat /dev/zero", "exec cat /dev/zero >&2"] {
            let error = output_up_to(sh(endless), "", within, 1000).unwrap_err();
            assert!(
                error.to_string().contains("more than 1000 bytes"),
                "{error}"
            );
        }
        let output = output_up_to(sh("cat; echo no >&2; exit 3"), "abc", within, 3);
        let output = output.unwrap().unwrap();
        assert_eq!(
            (&output.stdout[..], &output.stderr[..]),
            (&b"abc"[..], &b"no\n"[..])
        );
        assert_eq!(output.status.code(), Some(3));
        // Ended itself, but something it started keeps the pipe.
        let short = Some(Duration::from_millis(300));
        for late in ["exec sleep 30", "sleep 30 & exit 0"] {
            assert!(
                output_up_to(sh(late), "", short, 3).unwrap().is_none(),
                "{late}"
            );
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "waited for the sleep"
        );
    }
}
