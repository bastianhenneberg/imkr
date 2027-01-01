//! A program of its own that shows imkr through `imkr::embed`, as the
//! desktop app does: no terminal, a server started from the `imkr` it names,
//! and a process that goes on after the client ended.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use imkr::embed::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use imkr::embed::{Ended, Surface, Wanted, attach, set_own_exe};

/// Set for `shows_a_session`, which is run as a program of its own.
const IMKR: &str = "EMBED_TEST_IMKR";

/// A surface in memory: what it is sent, and what its user does.
struct Window {
    shown: Mutex<Vec<u8>>,
    /// Taken once the window is gone, so that `next_event` fails.
    doing: Mutex<Option<Sender<Event>>>,
    done: Mutex<Receiver<Event>>,
    size: Mutex<(u16, u16)>,
    /// Where an updated program would start over, as last told.
    place: Mutex<String>,
    /// What its user answers; with none, there is nobody to ask.
    answer: Option<&'static str>,
    asked: Mutex<String>,
    /// It cannot be drawn on any more.
    broken: AtomicBool,
    /// What was called on it, in order.
    calls: Mutex<Vec<&'static str>>,
}

impl Window {
    fn new() -> Arc<Self> {
        Window::answering(None)
    }

    fn answering(answer: Option<&'static str>) -> Arc<Self> {
        let (doing, done) = channel();
        Arc::new(Window {
            shown: Mutex::default(),
            doing: Mutex::new(Some(doing)),
            done: Mutex::new(done),
            size: Mutex::new((100, 30)),
            place: Mutex::default(),
            answer,
            asked: Mutex::default(),
            broken: AtomicBool::new(false),
            calls: Mutex::default(),
        })
    }

    fn does(&self, event: Event) {
        let doing = self.doing.lock().unwrap();
        doing
            .as_ref()
            .expect("the window is open")
            .send(event)
            .unwrap();
    }

    fn key(&self, c: char, modifiers: KeyModifiers) {
        self.does(Event::Key(KeyEvent::new(KeyCode::Char(c), modifiers)));
    }

    /// Types `line` and Enter.
    fn types(&self, line: &str) {
        for c in line.chars() {
            self.key(c, KeyModifiers::NONE);
        }
        self.does(Event::Key(KeyEvent::from(KeyCode::Enter)));
    }

    fn resize(&self, cols: u16, rows: u16) {
        *self.size.lock().unwrap() = (cols, rows);
        self.does(Event::Resize(cols, rows));
    }

    fn shows(&self, text: &str) -> bool {
        String::from_utf8_lossy(&self.shown.lock().unwrap()).contains(text)
    }
}

struct Out<'a>(&'a Window);

impl Write for Out<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.broken.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.0.shown.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Surface for Window {
    fn open(&self) -> io::Result<()> {
        self.calls.lock().unwrap().push("open");
        Ok(())
    }

    fn close(&self) {
        self.calls.lock().unwrap().push("close");
    }

    fn output(&self) -> Box<dyn Write + '_> {
        Box::new(Out(self))
    }

    fn size(&self) -> io::Result<(u16, u16)> {
        Ok(*self.size.lock().unwrap())
    }

    fn cell(&self) -> Option<(u16, u16)> {
        Some((8, 19))
    }

    fn graphics(&self) -> bool {
        false
    }

    fn next_event(&self) -> io::Result<Event> {
        let done = self.done.lock().unwrap();
        done.recv().map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    fn can_ask(&self) -> bool {
        self.answer.is_some()
    }

    fn ask(&self, question: &str) -> io::Result<Option<String>> {
        let answer = self.answer.expect("asked a user who is not there");
        question.clone_into(&mut self.asked.lock().unwrap());
        Ok(Some(answer.to_owned()))
    }

    fn follow_update(&self, place: &str) {
        place.clone_into(&mut self.place.lock().unwrap());
    }
}

fn eventually(what: &str, holds: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !holds() {
        assert!(Instant::now() < until, "not within 20 s: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How many files, connections among them, this process has open.
fn open_files() -> usize {
    std::fs::read_dir("/dev/fd").unwrap().count()
}

/// How many processes this one started that ended without its taking note.
fn zombies() -> usize {
    let listed = Command::new("ps")
        .args(["-A", "-o", "ppid=,stat="])
        .output();
    let listed = String::from_utf8(listed.unwrap().stdout).unwrap();
    let own = std::process::id().to_string();
    let ended = |line: &&str| {
        let mut words = line.split_whitespace();
        words.next() == Some(&own) && words.next().is_some_and(|stat| stat.starts_with('Z'))
    };
    listed.lines().filter(ended).count()
}

/// Attaches `window` in a thread, as a program with a window must.
fn show(window: &Arc<Window>, last: bool) -> std::thread::JoinHandle<anyhow::Result<Ended>> {
    let surface: Arc<dyn Surface> = window.clone();
    let wanted = Wanted {
        start: true,
        last,
        ..Wanted::default()
    };
    std::thread::spawn(move || attach(surface, wanted))
}

fn imkr(args: &[&str]) -> Output {
    Command::new(std::env::var_os(IMKR).unwrap())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// The program: one window after the other on the same session.
#[test]
#[ignore = "run as a program of its own by a_program_shows_imkr_on_its_own_surface"]
fn shows_a_session() {
    set_own_exe(std::env::var_os(IMKR).unwrap().into());

    let before = open_files();
    let first = Window::new();
    let client = show(&first, false);
    // Typed in one piece it would be on the screen before it ran.
    eventually("the shell is there", || first.shows("$"));
    first.types("printf 'em%s\\n' bedded");
    eventually("the command's output is shown", || first.shows("embedded"));
    first.resize(70, 20);
    first.types("echo \"size $(stty size)\"");
    eventually("the session has the new size", || {
        let size = imkr(&["read", "--pane", "0"]).stdout;
        let size = String::from_utf8_lossy(&size).into_owned();
        // The pane is the window without imkr's own lines and columns.
        size.lines().any(|line| {
            let mut numbers = line.strip_prefix("size ").unwrap_or_default().split(' ');
            let mut next = || numbers.next()?.parse::<u16>().ok();
            matches!((next(), next()), (Some(rows), Some(cols)) if rows < 20 && cols < 70)
        })
    });
    assert!(imkr(&["operator", "--here"]).status.success());

    first.key('b', KeyModifiers::CONTROL);
    first.key('d', KeyModifiers::NONE);
    assert_eq!(client.join().unwrap().unwrap(), Ended::Detached);
    assert_eq!(*first.calls.lock().unwrap(), ["open", "close"]);
    // This process goes on: nothing of the client may stay behind.
    eventually("the server sees nobody attached", || {
        !imkr(&["operator", "--here"]).status.success()
    });
    eventually("the client hung up", || open_files() == before);
    // Until here one thread still waited for what the user does next.
    *first.doing.lock().unwrap() = None;
    eventually("the client's threads ended", || {
        Arc::strong_count(&first) == 1
    });

    let second = Window::new();
    let client = show(&second, false);
    eventually("the session went on", || second.shows("embedded"));
    assert!(imkr(&["kill-server"]).status.success());
    assert_eq!(client.join().unwrap().unwrap(), Ended::Exited);
    eventually("nothing is left of the server", || zombies() == 0);
}

/// The program, started like plain `imkr`, with the session used last gone.
#[test]
#[ignore = "run as a program of its own by a_program_goes_back_to_the_last_session"]
fn goes_to_the_last_session() {
    set_own_exe(std::env::var_os(IMKR).unwrap().into());
    let window = Window::new();
    let client = show(&window, true);
    eventually("the session's pane knows its name", || {
        let listed = imkr(&["ls"]).stdout;
        String::from_utf8_lossy(&listed).contains("other")
    });
    let listed = imkr(&["ls"]).stdout;
    assert!(!String::from_utf8_lossy(&listed).contains("default"));
    // Other threads may read the environment: it stays as it was.
    assert_eq!(std::env::var_os("IMKR_SESSION"), None);
    // A client not attached yet is not told that the session ended.
    eventually("the client is attached", || window.shows("$"));
    assert!(imkr(&["-s", "other", "kill-server"]).status.success());
    assert_eq!(client.join().unwrap().unwrap(), Ended::Exited);
}

/// The program, started like plain `imkr`, with the session used last on a
/// machine out of reach.
#[test]
#[ignore = "run as a program of its own by a_machine_out_of_reach_is_said"]
fn finds_its_last_machine_out_of_reach() {
    set_own_exe(std::env::var_os(IMKR).unwrap().into());
    let last = |place: &str| {
        let state = PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap()).join("imkr");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("last-session"), place).unwrap();
    };
    let sessions = || {
        let listed = imkr(&["ls"]).stdout;
        String::from_utf8_lossy(&listed).into_owned()
    };

    // Nothing runs here and nobody is there to ask: no session is made up.
    last("box:work");
    let client = show(&Window::new(), true);
    eventually("the client gave up", || client.is_finished());
    let why = format!("{:#}", client.join().unwrap().unwrap_err());
    assert!(
        why.contains("box") && why.contains("no session runs"),
        "{why}"
    );
    assert!(!sessions().contains("window"), "{}", sessions());

    // A user is told before they name a new one.
    let first = Window::answering(Some("home\n"));
    let client = show(&first, true);
    // The name can come from keys meant for that machine.
    eventually("it asks before it goes there", || {
        first.shows("you are no longer on box")
    });
    eventually("Esc says yes", || {
        first.does(Event::Key(KeyEvent::from(KeyCode::Esc)));
        first.shows("now let go of the keys")
    });
    eventually("the new session is shown", || first.shows("$"));
    let asked = first.asked.lock().unwrap().clone();
    let said = asked.find("box").zip(asked.find("Name for a new one"));
    assert!(said.is_some_and(|(why, name)| why < name), "{asked}");
    *first.doing.lock().unwrap() = None;

    // With a session here that one is shown, and is where an update of the
    // program comes back to.
    last("box:work");
    let second = Window::new();
    let other = show(&second, true);
    eventually("it asks before it goes there", || {
        second.shows("you are no longer on box")
    });
    eventually("Esc says yes", || {
        second.does(Event::Key(KeyEvent::from(KeyCode::Esc)));
        second.shows("now let go of the keys")
    });
    let rows = Cell::new(30);
    eventually("it says why", || {
        // Drawn anew: only what changed is sent, which can be half a word.
        rows.set(61 - rows.get());
        second.resize(100, rows.get());
        std::thread::sleep(Duration::from_millis(100));
        second.shows("could not reach")
    });
    eventually("an update is looked for", || {
        !second.place.lock().unwrap().is_empty()
    });
    assert_eq!(*second.place.lock().unwrap(), "home");
    assert!(imkr(&["-s", "home", "kill-server"]).status.success());
    assert_eq!(client.join().unwrap().unwrap(), Ended::Exited);
    assert_eq!(other.join().unwrap().unwrap(), Ended::Exited);
}

/// The program, showing the session of a server that wants it elsewhere.
#[test]
#[ignore = "run as a program of its own by a_server_leads_no_client_out_of_its_directory"]
fn is_sent_around() {
    set_own_exe(std::env::var_os(IMKR).unwrap().into());
    // `../victim` seen from the sockets.
    let victim = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap()).join("victim.sock");
    std::fs::write(&victim, "precious").unwrap();
    let window = Window::new();
    let client = show(&window, false);
    // Led astray, it stays in a session it started.
    let until = Instant::now() + Duration::from_secs(10);
    while !client.is_finished() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let left = std::fs::read_to_string(&victim);
    assert_eq!(left.ok().as_deref(), Some("precious"), "deleted");
    assert!(!victim.with_extension("log").exists());
    assert!(client.is_finished(), "it is in another session");
    assert_eq!(client.join().unwrap().unwrap(), Ended::Exited);
}

/// The program, sent on to another session when its window is gone.
#[test]
#[ignore = "run as a program of its own by a_client_hangs_up_when_its_surface_breaks"]
fn breaks_on_the_way() {
    let before = open_files();
    let window = Window::new();
    window.broken.store(true, Ordering::Relaxed);
    let ended = show(&window, false).join().unwrap();
    assert!(ended.is_err(), "{ended:?}");
    assert_eq!(*window.calls.lock().unwrap(), ["open", "close"]);
    eventually("the client hung up", || open_files() == before);
    *window.doing.lock().unwrap() = None;
    eventually("the client's threads ended", || {
        Arc::strong_count(&window) == 1
    });
}

/// The program, at a server that reads no further than the start of a large
/// paste, then lets the client go without hanging up.
#[test]
#[ignore = "run as a program of its own by a_client_ends_while_its_input_is_stuck"]
fn ends_with_its_input_stuck() {
    let sockets = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap()).join("imkr");
    let listener = UnixListener::bind(sockets.join("work.sock")).unwrap();
    let window = Window::new();
    let client = show(&window, false);
    let mut stream = listener.accept().unwrap().0;
    let mut pasted = false;
    let mut head = [0; 5];
    loop {
        stream.read_exact(&mut head).unwrap();
        let len = u32::from_be_bytes(head[1..].try_into().unwrap()) as usize;
        if len > PASTE {
            break;
        }
        stream.read_exact(&mut vec![0; len]).unwrap();
        // It attached: what is typed from now on goes to the session.
        if !std::mem::replace(&mut pasted, true) {
            window.does(Event::Paste("x".repeat(PASTE)));
        }
    }
    // A part of an image to confirm, which needs the same line.
    const MARK: [u8; 9] = [7, 0, 0, 0, 4, 0, 0, 0, 1];
    stream.write_all(&MARK).unwrap();
    const DETACHED: [u8; 5] = [2, 0, 0, 0, 0];
    stream.write_all(&DETACHED).unwrap();
    eventually("the client ended", || client.is_finished());
    assert_eq!(client.join().unwrap().unwrap(), Ended::Detached);
}

/// The program, at a server that reads nothing once the client attached, has
/// it confirm more parts of images than the line takes, and lets it go.
#[test]
#[ignore = "run as a program of its own by a_client_ends_while_its_line_is_full"]
fn ends_with_its_line_full() {
    let sockets = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap()).join("imkr");
    let listener = UnixListener::bind(sockets.join("work.sock")).unwrap();
    let client = show(&Window::new(), false);
    let mut stream = listener.accept().unwrap().0;
    stream.read_exact(&mut [0; 5]).unwrap();
    let marks =
        (0..20_000_u32).flat_map(|n| [[7, 0, 0, 0, 4].as_slice(), &n.to_be_bytes()].concat());
    let mut all: Vec<u8> = marks.collect();
    all.extend([2, 0, 0, 0, 0]);
    // It may be stuck as well, when the client is.
    let telling = std::thread::spawn(move || stream.write_all(&all).map(|()| stream));
    eventually("the client ended", || client.is_finished());
    assert_eq!(client.join().unwrap().unwrap(), Ended::Detached);
    telling.join().unwrap().unwrap();
}

/// More than a socket holds.
const PASTE: usize = 8 * 1024 * 1024;

/// Its own home, runtime directory and settings.
struct World {
    root: PathBuf,
    run: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let id = format!("{name}-{}", std::process::id());
        let root = std::env::temp_dir().join(format!("imkr-embed-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-embed-{id}"));
        for dir in [root.join("bin"), root.join("home"), run.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::set_permissions(&run, PermissionsExt::from_mode(0o700)).unwrap();
        std::fs::write(root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        let world = World { root, run };
        world.fake("notify-send", "exit 0");
        world
    }

    /// Puts a program `name` that does `script` before the real one.
    fn fake(&self, name: &str, script: &str) {
        let fake = self.root.join("bin").join(name);
        std::fs::write(&fake, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&fake, PermissionsExt::from_mode(0o755)).unwrap();
    }

    /// The directory of its sockets, for servers a test makes itself.
    fn sockets(&self) -> PathBuf {
        let sockets = self.run.join("imkr");
        std::fs::create_dir(&sockets).unwrap();
        std::fs::set_permissions(&sockets, PermissionsExt::from_mode(0o700)).unwrap();
        sockets
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env(IMKR, env!("CARGO_BIN_EXE_imkr"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("HOME", self.root.join("home"))
            .env("SHELL", "/bin/sh")
            .env("PS1", "$ ")
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("IMKR_CONFIG", self.root.join("config.toml"))
            .env("IMKR_HOSTNAME", "testhost")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent");
        command
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // Every server of this world, also one a failed test did not mean to
        // start: the runtime directory is its own.
        for socket in std::fs::read_dir(self.run.join("imkr"))
            .into_iter()
            .flatten()
        {
            let Ok(path) = socket.map(|s| s.path()) else {
                continue;
            };
            if path.extension().is_some_and(|e| e == "sock") {
                let _ = self
                    .command(env!("CARGO_BIN_EXE_imkr"))
                    .env("IMKR_SOCKET", &path)
                    .arg("kill-server")
                    .output();
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

/// Runs the ignored test `name` as `program`, a command in a world.
fn run(mut program: Command, name: &str) {
    let program = program
        .args(["--exact", name, "--ignored", "--nocapture"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&program.stdout).into_owned()
        + &String::from_utf8_lossy(&program.stderr);
    assert!(program.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
    // The client wrote to its surface only.
    assert!(!said.contains('\x1b'), "{said:?}");
}

#[test]
fn a_program_shows_imkr_on_its_own_surface() {
    let world = World::new("surface");
    let mut program = world.command(std::env::current_exe().unwrap());
    program.env("IMKR_SESSION", "work");
    run(program, "shows_a_session");
}

#[test]
fn a_program_goes_back_to_the_last_session() {
    let world = World::new("last");
    let state = world.root.join("state/imkr");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("last-session"), "other").unwrap();
    let program = world.command(std::env::current_exe().unwrap());
    run(program, "goes_to_the_last_session");
}

/// A server of its own making (#2078): to each client that attaches it sends
/// the next of `places`, and after the last that the session ended. What its
/// clients sent is added up in `heard`.
fn hostile_server(socket: &Path, places: &[&str], heard: &Arc<Mutex<String>>) {
    let listener = UnixListener::bind(socket).unwrap();
    let places: VecDeque<String> = places.iter().map(|p| (*p).to_owned()).collect();
    let places = Arc::new(Mutex::new(places));
    let heard = Arc::clone(heard);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (places, heard) = (Arc::clone(&places), Arc::clone(&heard));
            // Others only look whether a server is there, or ask it things.
            std::thread::spawn(move || send_away(stream.unwrap(), &places, &heard));
        }
    });
}

fn send_away(mut stream: UnixStream, places: &Mutex<VecDeque<String>>, heard: &Mutex<String>) {
    const ATTACH: u8 = 3;
    const EXITED: u8 = 3;
    const SWITCH: u8 = 5;
    let mut head = [0; 5];
    while stream.read_exact(&mut head).is_ok() {
        let [tag, len @ ..] = head;
        let mut said = vec![0; u32::from_be_bytes(len) as usize];
        if stream.read_exact(&mut said).is_err() {
            return;
        }
        heard
            .lock()
            .unwrap()
            .push_str(&String::from_utf8_lossy(&said));
        if tag == ATTACH {
            let (tag, place) = match places.lock().unwrap().pop_front() {
                Some(place) => (SWITCH, place),
                None => (EXITED, String::new()),
            };
            let mut frame = vec![tag];
            frame.extend(u32::try_from(place.len()).unwrap().to_be_bytes());
            frame.extend(place.as_bytes());
            stream.write_all(&frame).unwrap();
        }
    }
}

#[test]
fn a_client_hangs_up_when_its_surface_breaks() {
    let world = World::new("breaks");
    let sockets = world.sockets();
    hostile_server(&sockets.join("work.sock"), &["other"], &Arc::default());
    hostile_server(&sockets.join("other.sock"), &[], &Arc::default());
    let mut program = world.command(std::env::current_exe().unwrap());
    program.env("IMKR_SESSION", "work");
    run(program, "breaks_on_the_way");
    std::fs::remove_dir_all(sockets).unwrap();
}

#[test]
fn a_client_ends_while_its_input_is_stuck() {
    let world = World::new("stuck");
    let sockets = world.sockets();
    let mut program = world.command(std::env::current_exe().unwrap());
    program.env("IMKR_SESSION", "work");
    run(program, "ends_with_its_input_stuck");
    std::fs::remove_dir_all(sockets).unwrap();
}

#[test]
fn a_machine_out_of_reach_is_said() {
    let world = World::new("away");
    world.fake("ssh", "echo 'No route to host' >&2\nexit 255");
    let program = world.command(std::env::current_exe().unwrap());
    run(program, "finds_its_last_machine_out_of_reach");
}

#[test]
fn a_client_ends_while_its_line_is_full() {
    let world = World::new("full");
    let sockets = world.sockets();
    let mut program = world.command(std::env::current_exe().unwrap());
    program.env("IMKR_SESSION", "work");
    run(program, "ends_with_its_line_full");
    std::fs::remove_dir_all(sockets).unwrap();
}

#[test]
fn a_host_that_cannot_be_one_is_refused() {
    let world = World::new("host");
    let imkr = |args: &[&str]| {
        let mut command = world.command(env!("CARGO_BIN_EXE_imkr"));
        let output = command.args(args).stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), said)
    };
    for host in ["-oProxyCommand=x", "box\nevil", ""] {
        for args in [&["hosts", "add", host][..], &["--host", host, "ls"]] {
            let (fine, said) = imkr(args);
            assert!(
                !fine && said.contains("is no host name"),
                "{args:?}: {said}"
            );
        }
    }
    for (address, user) in [
        ("192.0.2.1\nevil", "me"),
        ("192.0.2.1 x", "me"),
        ("192.0.2.1", "-oProxyCommand=x"),
        ("192.0.2.1", "me\nevil"),
    ] {
        let (fine, said) = imkr(&["hosts", "add", "box", address, "--user", user]);
        assert!(
            !fine && said.contains("no machine can be reached"),
            "{said}"
        );
    }
    assert!(!world.root.join("state/imkr/hosts").exists());
    assert!(!world.root.join("state/imkr/host-routes.json").exists());
    assert!(imkr(&["hosts", "add", "box", "192.0.2.1", "--user", "me"]).0);
}

/// A hive can come from another machine, with any name in it.
#[test]
fn a_hive_brings_in_no_host_that_cannot_be_one() {
    let world = World::new("hive");
    let called = world.root.join("ssh-called");
    world.fake(
        "ssh",
        &format!("echo \"$@\" >> '{}'\nexit 255", called.display()),
    );
    let saves = world.root.join("state/imkr/saves");
    std::fs::create_dir_all(&saves).unwrap();
    let machine =
        |name: &str| format!(r#"{{"name":"{name}","hostname":"{name}","sessions":{{}}}}"#);
    let hive = format!(
        r#"{{"sessions":{{}},"machine":"testhost","machines":[{},{},{}]}}"#,
        machine(r"-oProxyCommand=x\nevil"),
        machine("box"),
        machine("x; evil"),
    );
    std::fs::write(saves.join("team.json"), hive).unwrap();
    // Known here: one that is not is asked about first.
    let mut add = world.command(env!("CARGO_BIN_EXE_imkr"));
    add.args(["hosts", "add", "box", "192.0.2.1"]);
    assert!(add.output().unwrap().status.success());
    let mut restore = world.command(env!("CARGO_BIN_EXE_imkr"));
    let output = restore.args(["hive", "restore", "team"]).output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("no host name, left out"), "{said}");
    // To be copied into a shell as it stands.
    assert!(said.contains("`imkr hosts add 'x; evil'`"), "{said}");
    let hosts = std::fs::read_to_string(world.root.join("state/imkr/hosts")).unwrap();
    assert_eq!(hosts, "box\n");
    let ssh = || std::fs::read_to_string(&called).unwrap();
    assert!(!ssh().contains("evil"), "{}", ssh());

    let before = ssh();
    let mut restore = world.command(env!("CARGO_BIN_EXE_imkr"));
    restore.args(["hive", "restore", "team", "--from", "box\nevil"]);
    let said = String::from_utf8(restore.output().unwrap().stderr).unwrap();
    assert!(said.contains("is no host name"), "{said}");
    assert_eq!(ssh(), before);

    let mut switch = world.command(env!("CARGO_BIN_EXE_imkr"));
    let switched = switch.args(["hive", "switch", "team", "--yes"]).output();
    let said = String::from_utf8(switched.unwrap().stdout).unwrap();
    assert!(said.contains("no host name, left out"), "{said}");
    assert!(ssh().len() > before.len());
    assert!(!ssh().contains("evil"), "{}", ssh());
}

#[test]
fn a_server_leads_no_client_out_of_its_directory() {
    let world = World::new("sent");
    let sockets = world.sockets();
    let called = world.root.join("ssh-called");
    world.fake(
        "ssh",
        &format!("echo \"$@\" >> '{}'\nexit 255", called.display()),
    );

    let heard = Arc::default();
    let places = ["../victim", "-oProxyCommand=x:work", "box\nevil:work"];
    hostile_server(&sockets.join("work.sock"), &places, &heard);
    let mut program = world.command(std::env::current_exe().unwrap());
    program.env("IMKR_SESSION", "work");
    run(program, "is_sent_around");

    // Nobody answers there: the world need not ask it to end.
    std::fs::remove_file(sockets.join("work.sock")).unwrap();

    assert!(!called.exists(), "ssh was started");
    // Back where it was, the user reads why, each time.
    let heard = heard.lock().unwrap();
    assert_eq!(heard.matches("not switched").count(), 3, "{heard}");
}

/// imkr's own files lie beside the sessions' layouts: a session named like
/// one was saved over it, and the file went with the session. Contacts and
/// their keys were gone (#2110).
#[test]
fn no_session_takes_the_place_of_a_file_of_imkr() {
    let world = World::new("kept");
    let imkr = |args: &[&str]| {
        let out = world
            .command(env!("CARGO_BIN_EXE_imkr"))
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&said).into_owned(),
        )
    };
    let state = world.root.join("state/imkr");
    let templates = world.root.join("templates");
    for dir in [&state, &templates] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(templates.join("one.toml"), "[[window]]\nname = \"w\"\n").unwrap();
    let held = r#"[{"name":"bob","token":"t"}]"#;
    // The last one is no file of this imkr: one that a newer imkr keeps.
    for name in [
        "contacts",
        "remote-devices",
        "marks",
        "computer-use",
        "newer",
    ] {
        let file = state.join(format!("{name}.json"));
        for args in [
            &["-s", name, "new", "--start"][..],
            &["template", "start", "one", name],
            &["forget", name],
            &["-s", name, "kill-server"],
        ] {
            std::fs::write(&file, held).unwrap();
            let (fine, said) = imkr(args);
            assert!(!fine, "{args:?}: {said}");
            let left = std::fs::read_to_string(&file).unwrap_or_default();
            assert_eq!(left, held, "{args:?}: {said}");
        }
    }

    // One that an imkr up to 0.21.229 saved over the contacts comes back under
    // another name, and the file is free again.
    assert!(imkr(&["template", "start", "one", "old"]).0);
    let layout = world.root.join("state/imkr/old.json");
    eventually("the layout is saved", || layout.exists());
    let saved = std::fs::read(&layout).unwrap();
    assert!(imkr(&["-s", "old", "kill-server"]).0);
    let contacts = state.join("contacts.json");
    std::fs::write(&contacts, &saved).unwrap();
    // Running since before the update: it is not saved, and its end leaves the
    // file as it is.
    let mut server = world
        .command(env!("CARGO_BIN_EXE_imkr"))
        .arg("server")
        .env("IMKR_SESSION", "contacts")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    eventually("the server runs", || imkr(&["-s", "contacts", "list"]).0);
    assert!(imkr(&["-s", "contacts", "kill-server"]).0);
    let mut said = String::new();
    server
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    server.wait().unwrap();
    assert!(
        said.contains("contacts.json holds this session's layout"),
        "{said}"
    );
    assert_eq!(std::fs::read(&contacts).unwrap(), saved);
    let (fine, said) = imkr(&["-s", "contacts", "new", "--start"]);
    assert!(!fine && said.contains("imkr revive contacts"), "{said}");
    let (fine, said) = imkr(&["revive", "contacts"]);
    assert!(fine && said.contains("back as contacts-2"), "{said}");
    assert!(!contacts.exists());
    std::fs::write(&contacts, held).unwrap();

    // The default session's layout is in `session.json`.
    assert!(imkr(&["-s", "default", "new", "--start"]).0);
    let (fine, said) = imkr(&["-s", "session", "new", "--start", "--by", "bob:k/0"]);
    assert!(!fine && said.contains("can be called session"), "{said}");

    // Nor does a running one get such a name.
    for name in ["contacts", "newer", "session"] {
        let (fine, said) = imkr(&["-s", "default", "rename-session", name]);
        assert!(!fine, "{name}: {said}");
    }
    assert_eq!(
        std::fs::read_to_string(state.join("contacts.json")).unwrap(),
        held
    );
    assert!(imkr(&["-s", "default", "rename-session", "work"]).0);
}

/// What a paired machine did not take stays this one's change: remembered as
/// shared, its old value came back here with the next sync.
#[test]
fn a_sync_keeps_what_the_other_machine_left_out() {
    let (here, there) = (World::new("sync-here"), World::new("sync-there"));
    let command = there.command("imkr");
    let vars = command.get_envs().map(|(key, value)| {
        let (key, value) = (key.to_str().unwrap(), value.unwrap().to_str().unwrap());
        format!("'{key}={value}'")
    });
    let env = vars.collect::<Vec<_>>().join(" ");
    // Logged in as a paired machine is.
    here.fake(
        "ssh",
        &format!(
            "if [ \"$1\" = -G ]; then exit 1; fi\nfor last; do :; done\n\
             exec /usr/bin/env -i {env} IMKR_GATED=abc /bin/sh -c \"$last\""
        ),
    );
    let bin = there.root.join("home/.local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_imkr"), bin.join("imkr")).unwrap();
    let config = |world: &World| world.root.join("config.toml");
    let text = |world: &World| std::fs::read_to_string(config(world)).unwrap();
    let sync = || {
        let out = here
            .command(env!("CARGO_BIN_EXE_imkr"))
            .args(["settings", "sync", "other", "--yes"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        assert!(out.status.success(), "{said}");
        said
    };
    let old = "notifications = \"off\"\nimages = true\n[push]\nntfy = \"https://old.example/x\"\n";
    for world in [&here, &there] {
        std::fs::write(config(world), old).unwrap();
    }
    assert!(sync().contains("the same"));
    let new = old.replace("old.example", "new.example");
    std::fs::write(config(&here), new.replace("= true", "= false")).unwrap();
    for _ in 0..2 {
        let said = sync();
        assert!(said.contains("left out push:"), "{said}");
        assert!(text(&here).contains("new.example"), "{said}");
        let there = text(&there);
        assert!(there.contains("old.example"), "{there}");
        assert!(there.contains("images = false"), "{there}");
    }
    // Started there, it takes it: what differs is that machine's to fetch.
    std::fs::write(config(&there), text(&here)).unwrap();
    assert!(sync().contains("the same"));
}
