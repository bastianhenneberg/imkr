//! imkr in a window of its own: the session as the terminal shows it. The
//! client is imkr's (`imkr::embed`), this is what it draws on.

mod boxes;
mod clipboard;
mod compose;
#[cfg(test)]
mod e2e;
mod find;
mod fontconfig;
mod fonts;
mod keys;
mod mouse;
mod palette;
mod pictures;
mod runs;
mod screen;
mod settings;
mod times;
mod view;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use futures::channel::mpsc::unbounded;
use gpui_kit::{App, AppContext, TextRenderingMode, TitlebarOptions, WindowOptions, px, size};
use imkr::embed::{Ended, Remote, Wanted};

use screen::{Room, Screen};
use view::{Message, Start, View};

const USAGE: &str = "\
Usage: imkr-desktop [-s NAME] [--host HOST]

Shows an imkr session in a window of its own.

  -s NAME      the session, started if it does not run. Without it the one
               used last
  --host HOST  the session on HOST, through ssh
  --version    print the version
  --help       print this

Settings: desktop.toml beside imkr's config.toml, with `font = \"NAME\"`,
`font_size = 12` and, for a Mac, `option_as_alt = true`.";

/// Before the window has its size.
const FIRST_ROOM: Room = Room {
    cols: 80,
    rows: 24,
    cell: (10, 20),
};

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    session: Option<String>,
    host: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Show(Options),
    Print(String),
}

fn asked(mut args: impl Iterator<Item = String>) -> Result<Asked, String> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-s" => {
                let name = args.next().unwrap_or_default();
                if !imkr::embed::valid_session_name(&name) {
                    return Err("-s takes a session's name: letters, digits, - and _".to_owned());
                }
                options.session = Some(name);
            }
            "--host" => {
                let host = args.next().unwrap_or_default();
                if !imkr::embed::valid_host_name(&host) {
                    return Err("--host takes a machine's name".to_owned());
                }
                options.host = Some(host);
            }
            "--version" | "-V" => {
                let version = env!("CARGO_PKG_VERSION");
                return Ok(Asked::Print(format!("imkr-desktop {version}")));
            }
            "--help" | "-h" => return Ok(Asked::Print(USAGE.to_owned())),
            other => return Err(format!("unknown argument {other:?}\n\n{USAGE}")),
        }
    }
    Ok(Asked::Show(options))
}

/// What changes in the environment, `None` is taken away: the window is not
/// in the imkr pane it may have been started in, and can show the session
/// that pane belongs to.
fn environment(options: &Options, test_world: bool) -> Vec<(&'static str, Option<&str>)> {
    let mut changes = vec![("IMKR", None), ("IMKR_PANE", None), ("IMKR_SESSION", None)];
    if !test_world || options.session.is_some() {
        changes.push(("IMKR_SOCKET", None));
    }
    // As `imkr -s` does: the client takes its session from here.
    if let (Some(name), None) = (&options.session, &options.host) {
        changes.push(("IMKR_SESSION", Some(name.as_str())));
    }
    changes
}

fn wanted(options: Options, test_world: bool) -> Wanted {
    let Options { session, host } = options;
    Wanted {
        last: session.is_none() && host.is_none() && !test_world,
        remote: host.map(|host| Remote { host, session }),
        start: true,
        alone: false,
    }
}

/// Runs the client on `screen` until it ends, and tells the window.
fn run_client(screen: &Arc<Screen>, wanted: Wanted) {
    let surface = Arc::clone(screen);
    let ended = catch_unwind(AssertUnwindSafe(|| imkr::embed::attach(surface, wanted)));
    screen.ended(match ended {
        Ok(Ok(Ended::Detached | Ended::Exited | Ended::Left)) => None,
        Ok(Ok(lost @ (Ended::ConnectionLost | Ended::Refused(_)))) => Some(lost.to_string()),
        Ok(Err(e)) => Some(format!("{e:#}")),
        Err(_) => Some("imkr's client failed; what it said is on stderr".to_owned()),
    });
}

/// The `imkr` for servers here, if one was `found`. For a session elsewhere
/// ssh is enough: should the client start one here after it, that fails by
/// imkr's name, and never starts this program in its place.
fn program(found: Option<PathBuf>, wanted: &Wanted) -> Option<PathBuf> {
    found.or_else(|| wanted.remote.as_ref().and_then(|_| find::usual()))
}

fn client(wanted: Wanted) -> Start {
    let Some(imkr) = program(find::imkr(), &wanted) else {
        return Err(Message {
            title: "imkr is not installed".to_owned(),
            lines: vec![
                "This window shows imkr's sessions, and imkr itself runs them. Install it with \
                 this command in a terminal, then start this again. A click copies it."
                    .to_owned(),
            ],
            command: Some(find::INSTALL),
        });
    };
    imkr::embed::set_own_exe(imkr);
    Ok(Box::new(move |screen| {
        let client = thread::Builder::new().name("client".into());
        let on = Arc::clone(&screen);
        if let Err(e) = client.spawn(move || run_client(&on, wanted)) {
            screen.ended(Some(format!("no thread for the client: {e}")));
        }
    }))
}

fn open(start: Start, cx: &mut App) {
    let (settings, problems) = match settings::path() {
        Some(path) => {
            let (settings, problems) =
                settings::load(&path, |font| fonts::knows(cx.text_system(), font));
            (settings, Some((path, problems)))
        }
        None => Default::default(),
    };
    let notice = problems
        .filter(|(_, problems)| !problems.is_empty())
        .map(|(path, problems)| Message {
            title: format!("{}, click to close", path.display()),
            lines: problems,
            command: None,
        });
    let options = WindowOptions {
        app_id: Some("imkr-desktop".to_owned()),
        titlebar: Some(TitlebarOptions {
            title: Some("imkr".into()),
            ..TitlebarOptions::default()
        }),
        window_min_size: Some(size(px(320.), px(200.))),
        ..WindowOptions::default()
    };
    // As terminals do it, and the same on every screen: no coloured edges.
    cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
    // One window is the program: without it there is nothing to do.
    cx.on_window_closed(|cx, _| cx.quit()).detach();
    let opened = cx.open_window(options, move |window, cx| {
        let (tell, told) = unbounded();
        let screen = Arc::new(Screen::new(FIRST_ROOM, tell));
        cx.new(|cx| View::new((screen, told), &settings, start, notice, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Err(e) = opened.await {
            eprintln!("imkr-desktop: no window: {e:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
    cx.activate(true);
}

fn main() -> ExitCode {
    let options = match asked(std::env::args().skip(1)) {
        Ok(Asked::Show(options)) => options,
        Ok(Asked::Print(text)) => {
            println!("{text}");
            return ExitCode::SUCCESS;
        }
        Err(why) => {
            eprintln!("imkr-desktop: {why}");
            return ExitCode::from(2);
        }
    };
    let test_world = imkr::embed::test_socket().is_some();
    for (name, value) in environment(&options, test_world) {
        // SAFETY: no other thread runs yet that could read the environment.
        unsafe {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
    let start = client(wanted(options, test_world));
    gpui_kit::application().run(move |cx| open(start, cx));
    ExitCode::SUCCESS
}

/// An empty folder for the test `name`.
#[cfg(test)]
fn testdir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("imkr-desktop-{}", std::process::id()))
        .join(name);
    std::fs::create_dir_all(&dir).expect("a folder for the test");
    dir
}

#[cfg(test)]
mod tests {
    use super::{Asked, Options, asked, environment, program, wanted};

    fn read(args: &[&str]) -> Result<Asked, String> {
        asked(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn options_name_the_session_and_the_machine() {
        assert_eq!(read(&[]), Ok(Asked::Show(Options::default())));
        let both = Options {
            session: Some("work".into()),
            host: Some("server".into()),
        };
        let args = ["--host", "server", "-s", "work"];
        assert_eq!(read(&args), Ok(Asked::Show(both)));
        assert!(matches!(read(&["--version"]), Ok(Asked::Print(_))));
    }

    /// What a process finds after `environment` of a pane's.
    fn left(options: &Options, test_world: bool) -> Vec<(&'static str, String)> {
        let mut pane = vec![
            ("IMKR", "1".to_owned()),
            ("IMKR_PANE", "7".to_owned()),
            ("IMKR_SESSION", "around".to_owned()),
            ("IMKR_SOCKET", "/run/around.sock".to_owned()),
        ];
        for (name, value) in environment(options, test_world) {
            pane.retain(|(there, _)| *there != name);
            pane.extend(value.map(|value| (name, value.to_owned())));
        }
        pane
    }

    /// With what it inherits the client would refuse the pane's own session,
    /// or show that one whatever was asked for.
    #[test]
    fn started_in_a_pane_the_window_is_not_in_it() {
        let options = |session: Option<&str>, host: Option<&str>| Options {
            session: session.map(Into::into),
            host: host.map(Into::into),
        };
        let none = options(None, None);
        assert_eq!(left(&none, false), []);
        let socket = ("IMKR_SOCKET", "/run/around.sock".to_owned());
        assert_eq!(left(&none, true), [socket], "a test's own world stays");
        let work = ("IMKR_SESSION", "work".to_owned());
        assert_eq!(left(&options(Some("work"), None), true), [work]);
        // A session elsewhere is asked for there.
        let there = options(Some("work"), Some("server"));
        assert_eq!(left(&there, false), []);

        assert!(wanted(none, false).last);
        assert!(!wanted(options(Some("work"), None), false).last);
        let there = wanted(there, false);
        assert!(!there.last);
        let remote = there.remote.unwrap();
        assert_eq!(remote.host, "server");
        assert_eq!(remote.session.as_deref(), Some("work"));
    }

    #[test]
    fn only_sessions_here_need_an_imkr_here() {
        let here = wanted(Options::default(), false);
        let there = Options {
            host: Some("server".into()),
            ..Options::default()
        };
        let there = wanted(there, false);
        assert_eq!(program(None, &here), None);
        assert!(program(None, &there).unwrap().ends_with("imkr"));
        let found = Some(std::path::PathBuf::from("/opt/imkr"));
        assert_eq!(program(found.clone(), &there), found);
    }

    /// A name ends up in a path, a machine among ssh's arguments.
    #[test]
    fn names_that_can_be_none_are_turned_down() {
        for args in [
            &["-s"][..],
            &["-s", "../x"],
            &["-s", ""],
            &["--host"],
            &["--host", "-oProxyCommand=x"],
            &["server"],
            &["-s", "a", "attach"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }
}
