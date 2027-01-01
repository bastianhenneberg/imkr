//! Where a client shows a session and hears its user: the terminal `imkr`
//! was started in, or a window of a program built on imkr (`embed`).

use std::io::{self, BufRead, IsTerminal, Write, stdout};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use crossterm::cursor::Show;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event,
};
use crossterm::execute;
use crossterm::terminal::{
    self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode,
};

/// What a client shows a session on. Its methods are called from more than
/// one thread, `next_event` from one of its own.
pub trait Surface: Send + Sync {
    /// Takes the screen for a session. Before that there may be questions.
    fn open(&self) -> io::Result<()>;

    /// Gives the screen back: the client ends. A `next_event` that waits
    /// then has to fail, or its thread stays as long as the process.
    fn close(&self);

    /// The way to the screen, for what a terminal understands. What was
    /// written is a whole picture or part of one at each `flush`.
    fn output(&self) -> Box<dyn Write + '_>;

    /// Columns and rows.
    fn size(&self) -> io::Result<(u16, u16)>;

    /// How wide and high a cell is in pixels, if that is known.
    fn cell(&self) -> Option<(u16, u16)>;

    /// Whether it shows images sent with the kitty graphics protocol.
    fn graphics(&self) -> bool;

    /// Waits for what the user does next, a new size included. After an
    /// error it is not asked again.
    fn next_event(&self) -> io::Result<Event>;

    /// Whether something the user did earlier still waits here, for
    /// `next_event` to return it at once or together with what they do next.
    /// Asked before each `next_event`, by the thread that calls that.
    fn behind(&self) -> bool {
        false
    }

    /// Whether somebody is there to answer `ask`.
    fn can_ask(&self) -> bool;

    /// Asks the user `question`, before `open`: the line typed, or `None` if
    /// they left without an answer.
    fn ask(&self, question: &str) -> io::Result<Option<String>>;

    /// Whether what was written and flushed is in front of the user, not
    /// still on its way: only there can a command be allowed by what is
    /// shown of it. Left out, it is not.
    fn in_sight(&self) -> bool {
        false
    }

    /// Opens `url`, a link clicked in a pane or sent by a program in one.
    /// It is one of `links::openable`, and still somebody else's words.
    fn open_url(&self, url: &str) {
        open_with_desktop(url);
    }

    /// Called every few seconds with the place shown, `host:session` or
    /// `session`: the chance to start over if the program was updated.
    fn follow_update(&self, _place: &str) {}
}

/// Opens `url` with the desktop's handler, on this machine, unseen.
fn open_with_desktop(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|mut child| thread::spawn(move || child.wait()));
}

/// Set for a client whose terminal is a pty that a program of imkr's reads
/// for a screen somewhere else.
pub const RELAYED: &str = "IMKR_RELAYED";

/// Whether a terminal with the variables `is_set` knows may be read by a
/// program that passes it on: that takes all at once, whatever arrives.
/// An ssh login, a pane of imkr (`IMKR`: who nests one there unsets
/// `IMKR_PANE`), `RELAYED`. Set to what does not matter.
fn passed_on(is_set: impl Fn(&str) -> bool) -> bool {
    ["SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY", "IMKR", RELAYED]
        .into_iter()
        .any(is_set)
}

/// Whether the program named like this one started this process: an
/// `imkr remote` from before `RELAYED` starts the binary that replaced it.
fn started_by_its_like() -> bool {
    use crate::platform::parent_and_name;
    parent_and_name(std::process::id())
        .and_then(|(parent, own)| Some(parent_and_name(parent)?.1 == own))
        .unwrap_or_default()
}

/// The terminal this process runs in.
pub struct Terminal {
    /// This binary's path as it was at the start.
    exe: Option<PathBuf>,
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            exe: std::env::current_exe().ok(),
        }
    }
}

impl Surface for Terminal {
    fn open(&self) -> io::Result<()> {
        enable_raw_mode()?;
        execute!(
            stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture,
            Clear(ClearType::All)
        )
    }

    // The input thread stays blocked in `event::read`, which is fine since
    // the process exits right after.
    fn close(&self) {
        let _ = execute!(
            stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
        let _ = disable_raw_mode();
    }

    fn output(&self) -> Box<dyn Write + '_> {
        Box::new(stdout().lock())
    }

    fn size(&self) -> io::Result<(u16, u16)> {
        terminal::size()
    }

    fn cell(&self) -> Option<(u16, u16)> {
        let size = terminal::window_size().ok()?;
        (size.columns > 0 && size.rows > 0 && size.width > 0 && size.height > 0)
            .then(|| (size.width / size.columns, size.height / size.rows))
    }

    /// Only where the protocol is known to work: kitty, Ghostty and
    /// `WezTerm`, and never inside tmux, which does not pass it on.
    /// `IMKR_GRAPHICS=1` or `0` decides instead.
    fn graphics(&self) -> bool {
        let env = |name: &str| std::env::var(name).unwrap_or_default();
        match env("IMKR_GRAPHICS").as_str() {
            "1" | "on" | "true" => true,
            "0" | "off" | "false" => false,
            _ => {
                std::env::var_os("TMUX").is_none()
                    && (env("TERM").contains("kitty")
                        || env("TERM").contains("ghostty")
                        || ["WezTerm", "ghostty"].contains(&env("TERM_PROGRAM").as_str()))
            }
        }
    }

    fn in_sight(&self) -> bool {
        !passed_on(|name| std::env::var_os(name).is_some()) && !started_by_its_like()
    }

    fn next_event(&self) -> io::Result<Event> {
        event::read()
    }

    /// crossterm reads 1024 bytes at a time. What is beyond them it leaves
    /// in the terminal until something more is typed.
    fn behind(&self) -> bool {
        event::poll(Duration::ZERO).unwrap_or(false) || crate::platform::input_waits()
    }

    fn can_ask(&self) -> bool {
        io::stdin().is_terminal()
    }

    fn ask(&self, question: &str) -> io::Result<Option<String>> {
        eprint!("{question} ");
        let mut line = String::new();
        let read = io::stdin().lock().read_line(&mut line)?;
        Ok((read > 0).then_some(line))
    }

    /// If `imkr` was replaced on disk since this client started, e.g. by
    /// `cargo install` or `imkr upgrade`, becomes the new one, which comes
    /// back to the same place. Clients that kept running with old code sent
    /// less than servers expect, so the sidebar on another machine came out
    /// poorer until the user attached again by hand.
    fn follow_update(&self, place: &str) {
        let Some(exe) = &self.exe else { return };
        if !crate::platform::exe_replaced() || !exe.is_file() {
            return;
        }
        // The new client turns raw mode on again from the terminal as it was.
        let _ = disable_raw_mode();
        let error = Command::new(exe).env(crate::client::REEXEC, place).exec();
        // Still here: the new binary would not start. Go on with this one.
        let _ = enable_raw_mode();
        eprintln!("imkr: could not restart as the updated binary: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A yes counts only where its command stands in front of somebody.
    #[test]
    fn a_terminal_that_passes_on_what_it_shows_is_not_in_sight() {
        assert!(!passed_on(
            |name| ["TERM", "HOME", "DISPLAY"].contains(&name)
        ));
        for name in ["SSH_CLIENT", "SSH_TTY", "IMKR", RELAYED] {
            assert!(passed_on(|set| set == name), "{name}");
        }
    }
}
