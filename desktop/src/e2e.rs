//! The window on a real imkr server, in a world of its own: no session,
//! file or desktop of the user is within its reach.
//!
//! Needs `imkr` built before: `cargo build` in the folder above, also into
//! `CARGO_TARGET_DIR`, or its path in `IMKR_DESKTOP_TEST_IMKR`.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::unbounded;
use gpui_kit::{
    ClipboardItem, Keystroke, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, WindowHandle, point, px, size,
};
use imkr::embed::{Surface, Wanted};

use crate::pictures::Shown;
use crate::screen::Screen;
use crate::settings::Settings;
use crate::view::View;
use crate::{FIRST_ROOM, client};

/// The `imkr` a test in a world of its own runs.
const IMKR: &str = "IMKR_DESKTOP_TEST_IMKR";

fn built_imkr() -> PathBuf {
    let built = |target: PathBuf| target.join("debug/imkr");
    let imkr = std::env::var_os(IMKR).map(PathBuf::from).or_else(|| {
        let target = std::env::var_os("CARGO_TARGET_DIR")?;
        Some(built(target.into())).filter(|imkr| imkr.is_file())
    });
    let imkr =
        imkr.unwrap_or_else(|| built(Path::new(env!("CARGO_MANIFEST_DIR")).join("../target")));
    assert!(imkr.is_file(), "build imkr first: no {}", imkr.display());
    imkr.canonicalize().unwrap()
}

/// Runs the ignored test `name` of this file as a program in a world of its
/// own, and ends the server it left.
fn in_a_world(name: &str) {
    let root = crate::testdir(name);
    let dir = |name: &str| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let bin = dir("bin");
    let script = |name: &str, text: &str| {
        let file = bin.join(name);
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        file
    };
    let notify = script("notify-send", "#!/bin/sh\n");
    let shell = script(
        "sh-plain",
        "#!/bin/sh\nPS1='$ ' exec bash --norc --noprofile -i\n",
    );
    for opener in ["xdg-open", "open"] {
        script(opener, "#!/bin/sh\necho \"$1\" > \"$HOME/opened\"\n");
    }
    let _ = symlink(built_imkr(), bin.join("imkr"));
    let config = dir("config/imkr").join("config.toml");
    std::fs::write(&config, "notifications = \"off\"\ntheme = \"imkr\"\n").unwrap();
    let run = dir("run");
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();

    let world = |program: &Path| {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", dir("home"))
            .env("XDG_CONFIG_HOME", dir("config"))
            .env("XDG_STATE_HOME", dir("state"))
            .env("XDG_RUNTIME_DIR", &run)
            .env("TMPDIR", dir("tmp"))
            .env("SHELL", &shell)
            .env("LANG", "C.UTF-8")
            .env("IMKR_SOCKET", root.join("s"))
            .env("IMKR_HOSTNAME", "desktop-test")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent/bus")
            .stdin(Stdio::null());
        command
    };
    let found = world(Path::new("/bin/sh"))
        .args(["-c", "command -v notify-send"])
        .output()
        .unwrap();
    let found = String::from_utf8(found.stdout).unwrap();
    assert_eq!(Path::new(found.trim()), notify, "the desktop is in reach");

    let ran = world(&std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("e2e::{name}"),
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    // Its own socket, never the user's: see `world`.
    let _ = world(&bin.join("imkr")).arg("kill-server").output();
    assert!(
        ran.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(said.contains("1 passed"), "it did not run: {said}");
}

#[test]
fn a_window_shows_a_session() {
    in_a_world("shows_a_session");
}

#[test]
fn a_window_says_why_its_session_is_gone() {
    in_a_world("loses_its_server");
}

/// The window, and what its user does.
struct User {
    cx: VisualTestContext,
    window: WindowHandle<View>,
    screen: Arc<Screen>,
}

impl User {
    fn opens_a_window(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let (tell, told) = unbounded();
        let screen = Arc::new(Screen::new(FIRST_ROOM, tell));
        let start = client(Wanted {
            start: true,
            ..Wanted::default()
        });
        let shown = Arc::clone(&screen);
        let window = cx.open_window(size(px(1000.), px(600.)), move |window, cx| {
            let settings = Settings::default();
            View::new((shown, told), &settings, start, None, window, cx)
        });
        let cx = VisualTestContext::from_window(window.into(), cx);
        Self { cx, window, screen }
    }

    fn text(&self) -> String {
        self.screen.look(|grid, _| grid.contents())
    }

    fn is_open(&mut self) -> bool {
        self.window.update(&mut self.cx, |_, _, _| ()).is_ok()
    }

    /// Until then the client works on its own threads.
    fn sees(&mut self, what: &str, holds: impl Fn(&mut Self) -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            self.cx.run_until_parked();
            if holds(self) {
                return;
            }
            assert!(
                Instant::now() < until,
                "not within 20 s: {what}\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn reads(&mut self, text: &str) {
        self.sees(text, |user| user.text().contains(text));
    }

    fn press(&mut self, key: &str, text: Option<&str>, modifiers: Modifiers) {
        let keystroke = Keystroke {
            modifiers,
            key: key.into(),
            key_char: text.map(Into::into),
        };
        self.cx
            .update(|window, cx| window.dispatch_keystroke(keystroke, cx));
        self.cx.run_until_parked();
    }

    /// Types `line` and Enter.
    fn types(&mut self, line: &str) {
        for c in line.chars() {
            let text = c.to_string();
            self.press(&text.to_lowercase(), Some(&text), Modifiers::default());
        }
        self.press("enter", None, Modifiers::default());
    }

    /// An empty screen and a shell that waits for input.
    fn clears(&mut self) {
        self.types("clear");
        self.sees("an empty screen with a prompt", |user| {
            let text = user.text();
            text.matches('$').count() == 1 && !text.contains("clear")
        });
    }

    /// `Ctrl+B` and a key.
    fn commands(&mut self, key: &str) {
        self.press("b", None, Modifiers::control());
        self.press(key, Some(key), Modifiers::default());
    }

    /// The middle of the cell where `text` starts on the screen.
    fn finds(&mut self, text: &str) -> Point<Pixels> {
        let (row, col) = self
            .screen
            .look(|grid, _| {
                let (_, cols) = grid.size();
                grid.rows(0, cols).enumerate().find_map(|(row, line)| {
                    let at = line.find(text)?;
                    Some((row, line[..at].chars().count()))
                })
            })
            .unwrap_or_else(|| panic!("{text:?} is not in\n{}", self.text()));
        let cells = self
            .window
            .update(&mut self.cx, |view, _, _| view.cells())
            .unwrap();
        #[expect(clippy::cast_precision_loss, reason = "a screen has few cells")]
        let middle = |n: usize| n as f32 + 0.5;
        cells.origin
            + point(
                cells.cell.width * middle(col),
                cells.cell.height * middle(row),
            )
    }

    fn drags(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        let none = Modifiers::default();
        self.cx.simulate_mouse_down(from, MouseButton::Left, none);
        self.cx.simulate_mouse_move(to, MouseButton::Left, none);
        self.cx.simulate_mouse_up(to, MouseButton::Left, none);
    }

    fn clipboard(&self) -> Option<String> {
        self.cx.read_from_clipboard()?.text()
    }
}

fn imkr(args: &[&str]) -> Output {
    Command::new("imkr")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// How many panes the server has.
fn panes() -> usize {
    let listed = String::from_utf8(imkr(&["list"]).stdout).unwrap();
    // Below the heading.
    listed.lines().count().saturating_sub(1)
}

#[gpui_kit::test]
#[ignore = "run in a world of its own by a_window_shows_a_session"]
fn shows_a_session(cx: &mut TestAppContext) {
    let mut user = User::opens_a_window(cx);
    user.reads("$");

    // Typed, drawn, and not read from the line it was typed in.
    user.types("echo em$((6*7))bedded ÄÖ@[");
    user.reads("em42bedded ÄÖ@[");

    // The window's size is the session's.
    let wide = user.screen.look(|grid, _| grid.size().1);
    user.cx.simulate_resize(size(px(700.), px(400.)));
    user.sees("fewer columns", |user| {
        user.screen.look(|grid, _| grid.size().1) < wide
    });
    user.types("echo size:$(tput cols):");
    let narrow = user.screen.look(|grid, _| grid.size().1);
    user.sees("the shell has less room too", |user| {
        let text = user.text();
        let said = text.rsplit("size:").next().unwrap_or_default();
        let cols = said.split(':').next().and_then(|n| n.parse::<u16>().ok());
        cols.is_some_and(|cols| cols > 10 && cols < narrow)
    });

    // A paste says where it ends, and nothing in it can say so before. A
    // program that asks for that shows it; macOS's bash does not ask.
    user.clears();
    user.types("printf '\\033[?2004h'; cat -v");
    user.sees("cat", |user| user.text().contains("cat -v"));
    let paste = "echo one\necho two\x1b[201~\recho three";
    let item = ClipboardItem::new_string(paste.to_owned());
    user.cx.write_to_clipboard(item);
    let held = Modifiers {
        control: true,
        shift: true,
        ..Modifiers::default()
    };
    user.press("v", None, held);
    user.reads("echo three^[[201~");
    let text = user.text();
    assert!(text.contains("^[[200~echo one"), "{text}");
    assert!(text.contains("echo two[201~"), "{text}");
    assert_eq!(text.matches("^[[201~").count(), 1, "{text}");
    user.press("c", None, Modifiers::control());

    // Marked with the mouse, text is on the clipboard. On a screen of other
    // scaling, where the cells are not where they were.
    user.cx.simulate_scale_factor_change(1.5);
    user.clears();
    user.types("echo mark-me-now");
    user.sees("the line it prints", |user| {
        user.text().matches("mark-me-now").count() > 1
    });
    // Programs that draw pictures ask for the pixels of the screen.
    let cells = user
        .window
        .update(&mut user.cx, |view, _, _| view.cells())
        .unwrap();
    let width = f32::from(user.screen.cell().unwrap().0);
    assert!((width - cells.cell.width / px(1.) * 1.5).abs() < 0.5);
    let from = user.finds("mark-me-now");
    let cell = user.finds("ark-me-now").x - from.x;
    user.drags(from, from + point(cell * 6., px(0.)));
    user.sees("the copy", |user| {
        user.clipboard().as_deref() == Some("mark-me")
    });

    // A picture a program sends, and none that it names.
    user.clears();
    let picture = "f=24,s=1,v=1,c=4,r=2,q=2;AQID";
    user.types(&format!("printf '\\033_Ga=T,i=5,t=f,{picture}\\033\\\\'"));
    user.types(&format!("printf '\\033_Ga=T,i=6,{picture}\\033\\\\'"));
    user.sees("the picture", |user| !user.screen.pictures().is_empty());
    let pictures = user.screen.pictures();
    assert!(
        matches!(&pictures[..], [(place, Shown::Picture(_))] if (place.cols, place.rows) == (4, 2)),
        "{pictures:?}"
    );
    user.types("clear");
    user.sees("no picture", |user| user.screen.pictures().is_empty());

    // A link clicked with Ctrl opens, as in a terminal, and by itself none.
    user.types("echo https://example.com/in-the-session");
    user.sees("the link", |user| {
        user.text().matches("in-the-session").count() > 1
    });
    let link = user.finds("https://");
    let opened = PathBuf::from(std::env::var_os("HOME").unwrap()).join("opened");
    user.cx.simulate_click(link, Modifiers::default());
    // Typed after it and drawn: the click was answered before.
    user.types("echo after$((1+1))clicked");
    user.reads("after2clicked");
    assert!(!opened.exists(), "opened by a click without Ctrl");
    user.cx.simulate_click(link, Modifiers::control());
    user.sees("the link opened", |_| {
        std::fs::read_to_string(&opened)
            .is_ok_and(|url| url == "https://example.com/in-the-session\n")
    });

    // imkr's own keys.
    assert_eq!(panes(), 1);
    user.commands("%");
    user.sees("a second pane", |_| panes() == 2);

    // Detached, the window is gone and the session is not.
    user.commands("d");
    user.sees("no window", |user| !user.is_open());
    assert_eq!(panes(), 2);

    let mut again = User::opens_a_window(cx);
    again.reads("after2clicked");
    assert!(imkr(&["kill-server"]).status.success());
    again.sees("no window", |user| !user.is_open());
}

#[gpui_kit::test]
#[ignore = "run in a world of its own by a_window_says_why_its_session_is_gone"]
fn loses_its_server(cx: &mut TestAppContext) {
    let mut user = User::opens_a_window(cx);
    user.reads("$");
    user.types("kill -9 $PPID");
    user.sees("the reason", |user| {
        let window = user.window;
        let said = window.update(&mut user.cx, |view, _, _| view.over());
        said.unwrap().is_some()
    });
    assert!(user.is_open());
    // Typing into nothing does no harm.
    user.types("echo");
    assert!(user.is_open());
}
