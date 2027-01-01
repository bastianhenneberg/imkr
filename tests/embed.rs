//! A program of its own that shows imkr through `imkr::embed`, as the
//! desktop app does: no terminal, a server started from the `imkr` it names,
//! and a process that goes on after the client ended.

use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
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
    /// What was called on it, in order.
    calls: Mutex<Vec<&'static str>>,
}

impl Window {
    fn new() -> Arc<Self> {
        let (doing, done) = channel();
        Arc::new(Window {
            shown: Mutex::default(),
            doing: Mutex::new(Some(doing)),
            done: Mutex::new(done),
            size: Mutex::new((100, 30)),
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
        false
    }

    fn ask(&self, _question: &str) -> io::Result<Option<String>> {
        panic!("asked a user who is not there")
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
    assert!(imkr(&["-s", "other", "kill-server"]).status.success());
    assert_eq!(client.join().unwrap().unwrap(), Ended::Exited);
}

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
        let fake = root.join("bin/notify-send");
        std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake, PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        World { root, run }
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
