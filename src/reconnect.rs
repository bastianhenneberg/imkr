//! What the client does while the machine it shows is out of reach: says so
//! on the screen and tries again until the machine answers or the user
//! leaves. Nothing typed meanwhile is kept, and nothing is asked twice.

use std::io::{self, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, MoveTo};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, Print, SetAttribute};
use crossterm::{execute, queue, terminal};

use crate::client::{Conn, Unreached};
use crate::surface::Surface;

/// Seconds between one try and the next; the last one from then on.
const PAUSES: [u64; 6] = [0, 1, 2, 4, 8, 15];

/// How long a connection must have held for the pauses to start over: one
/// that breaks at once each time is not tried without a pause.
const HELD: Duration = Duration::from_secs(10);

/// What wakes the client while it is cut off.
pub enum News {
    /// The terminal's input, and when it was read there.
    Typed(Event, Instant),
    /// How a try went.
    Tried(Result<Conn, Unreached>),
}

/// How being cut off ended.
pub enum Ending {
    /// Connected again.
    Back(Conn, Back),
    /// The user left.
    Left,
    /// Trying again would not help: the machine's or ssh's answer.
    Refused(String),
}

/// Being cut off, until a session took over again: more than one connection
/// may break before that.
#[derive(Clone, Copy)]
pub struct Away {
    since: Instant,
    /// Something was typed for the session, which did not get it.
    typed: bool,
}

impl Away {
    pub fn from_now() -> Self {
        Self {
            since: Instant::now(),
            typed: false,
        }
    }
}

/// What there is to tell the user once connected again.
pub struct Back {
    host: String,
    away: Away,
    /// The terminal's input still comes here until the session gets it.
    news: Receiver<News>,
}

impl Back {
    /// The flash for the session, to be asked for once the terminal's input
    /// can no longer come here.
    pub fn note(&mut self) -> String {
        let lost = |news| match news {
            News::Typed(event, _) => matches!(wish(&event), Wish::Lost | Wish::Leave),
            News::Tried(_) => false,
        };
        self.away.typed |= self.news.try_iter().any(lost);
        let not_sent = if self.away.typed {
            ", what you typed meanwhile was not sent"
        } else {
            ""
        };
        let away = self.away.since.elapsed().as_secs();
        format!("back on {} after {away} s{not_sent}", self.host)
    }

    /// The session never got the note: still away, with what it had to say.
    pub fn untold(self) -> Away {
        self.away
    }
}

/// How often the connection was tried since it last held.
#[derive(Default)]
pub struct Tries(usize);

impl Tries {
    /// A connection broke after `held`.
    pub fn broke_after(&mut self, held: Duration) {
        if held >= HELD {
            self.0 = 0;
        }
    }

    /// The pause before the next try, which this counts.
    fn next_pause(&mut self) -> Duration {
        let pause = PAUSES[self.0.min(PAUSES.len() - 1)];
        self.0 += 1;
        Duration::from_secs(pause)
    }
}

/// What a terminal event means while cut off.
#[derive(Debug, PartialEq, Eq)]
enum Wish {
    Leave,
    TryNow,
    /// The terminal has another size: the notice is drawn again.
    Redraw,
    /// Typed for the session, which does not get it.
    Lost,
    Nothing,
}

fn wish(event: &Event) -> Wish {
    match event {
        Event::Resize(..) => Wish::Redraw,
        Event::Paste(_) => Wish::Lost,
        Event::Key(KeyEvent {
            kind: KeyEventKind::Release,
            ..
        }) => Wish::Nothing,
        Event::Key(key) => match key.code {
            KeyCode::Enter => Wish::TryNow,
            KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => Wish::Leave,
            _ => Wish::Lost,
        },
        _ => Wish::Nothing,
    }
}

/// Says on `surface` that `host` is out of reach and tries to reach it with
/// `connect` until it answers, the user leaves
/// or the answer is no. `away` goes on from before if the session was not
/// told since. `news` brings the terminal's events, and through
/// `tell` the results of the tries.
pub fn reconnect(
    surface: &dyn Surface,
    host: &str,
    tries: &mut Tries,
    mut away: Away,
    (tell, news): (&Sender<News>, Receiver<News>),
    connect: impl Fn() -> Result<Conn, Unreached> + Clone + Send + 'static,
) -> io::Result<Ending> {
    let mut why = String::new();
    // When the next try is due, `None` while one runs.
    let mut due = Some(Instant::now() + tries.next_pause());
    loop {
        if due.is_some_and(|at| at <= Instant::now()) {
            let (tell, connect) = (tell.clone(), connect.clone());
            thread::spawn(move || {
                let _ = tell.send(News::Tried(connect()));
            });
            due = None;
        }
        draw(surface, &notice(host, &why, due))?;
        match news.recv_timeout(until_redraw(due)) {
            Ok(News::Typed(event, _)) => match wish(&event) {
                Wish::Leave => return Ok(Ending::Left),
                Wish::TryNow => due = due.map(|_| Instant::now()),
                Wish::Redraw => clear(surface)?,
                Wish::Lost => away.typed = true,
                Wish::Nothing => {}
            },
            Ok(News::Tried(Ok(conn))) => {
                let back = Back {
                    host: host.to_owned(),
                    away,
                    news,
                };
                return Ok(Ending::Back(conn, back));
            }
            Ok(News::Tried(Err(e))) if e.worth_another_try() => {
                let said = one_line(&e.to_string());
                if said != why {
                    // The notice may get narrower.
                    clear(surface)?;
                    why = said;
                }
                due = Some(Instant::now() + tries.next_pause());
            }
            Ok(News::Tried(Err(e))) => return Ok(Ending::Refused(one_line(&e.to_string()))),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(Ending::Left),
        }
    }
}

/// How long the notice stays right: until the seconds it counts change.
fn until_redraw(due: Option<Instant>) -> Duration {
    let second = Duration::from_secs(1);
    due.map_or(second, |at| {
        at.saturating_duration_since(Instant::now()).min(second)
    })
}

/// The last line of what ssh or the other machine said, fit for the screen:
/// it comes from elsewhere, so without control characters.
pub fn one_line(said: &str) -> String {
    let last = said.lines().rfind(|line| !line.trim().is_empty());
    let clean = last.unwrap_or_default().trim().chars();
    clean.filter(|c| !c.is_control()).collect()
}

fn notice(host: &str, why: &str, due: Option<Instant>) -> [String; 4] {
    let lost = match why {
        "" => format!("connection to {host} lost"),
        why => format!("connection to {host} lost: {why}"),
    };
    let next = match due {
        // Rounded up: it counts down to 1, not to 0.
        Some(at) => {
            let left = at.saturating_duration_since(Instant::now());
            format!("trying again in {} s", left.as_millis().div_ceil(1000))
        }
        None => "trying to reach it…".to_owned(),
    };
    [
        lost,
        next,
        "what you type now is not sent".to_owned(),
        "Enter: try now · Ctrl+C: leave".to_owned(),
    ]
}

pub fn clear(surface: &dyn Surface) -> io::Result<()> {
    execute!(surface.output(), terminal::Clear(terminal::ClearType::All))
}

/// Draws `lines` over the middle of the last picture. In reverse video: the
/// client does not know the session's theme.
pub fn draw(surface: &dyn Surface, lines: &[String]) -> io::Result<()> {
    let mut out = surface.output();
    let (cols, rows) = surface.size()?;
    let lines = fitted(lines, cols);
    let height = u16::try_from(lines.len()).unwrap_or(rows);
    let top = rows.saturating_sub(height) / 2;
    queue!(out, Hide, SetAttribute(Attribute::Reverse))?;
    for (y, line) in (top..rows).zip(&lines) {
        let width = u16::try_from(line.chars().count()).unwrap_or(cols);
        queue!(out, MoveTo(cols.saturating_sub(width) / 2, y), Print(line))?;
    }
    queue!(out, SetAttribute(Attribute::Reset))?;
    out.flush()
}

/// `lines` centred in a box as wide as the longest, at most `cols` wide.
fn fitted(lines: &[String], cols: u16) -> Vec<String> {
    let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let width = (longest + 4).min(usize::from(cols));
    lines
        .iter()
        .map(|line| {
            let cut: String = line.chars().take(width).collect();
            format!("{cut:^width$}")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn the_pauses_grow_and_start_over_once_a_connection_held() {
        let mut tries = Tries::default();
        let mut seconds =
            |n: usize| -> Vec<u64> { (0..n).map(|_| tries.next_pause().as_secs()).collect() };
        assert_eq!(seconds(8), [0, 1, 2, 4, 8, 15, 15, 15]);
        // Broke right away: no try without a pause.
        tries.broke_after(Duration::from_secs(1));
        assert_eq!(tries.next_pause().as_secs(), 15);
        tries.broke_after(HELD);
        assert_eq!(tries.next_pause().as_secs(), 0);
    }

    #[test]
    fn ctrl_c_leaves_and_a_plain_c_does_not() {
        let c = KeyCode::Char('c');
        assert_eq!(wish(&key(c, KeyModifiers::CONTROL)), Wish::Leave);
        assert_eq!(wish(&key(c, KeyModifiers::NONE)), Wish::Lost);
    }

    #[test]
    fn enter_tries_at_once() {
        assert_eq!(wish(&key(KeyCode::Enter, KeyModifiers::NONE)), Wish::TryNow);
    }

    #[test]
    fn what_is_typed_or_pasted_counts_as_lost_and_the_mouse_does_not() {
        assert_eq!(wish(&Event::Paste("ls".into())), Wish::Lost);
        assert_eq!(wish(&key(KeyCode::Esc, KeyModifiers::NONE)), Wish::Lost);
        assert_eq!(wish(&Event::FocusGained), Wish::Nothing);
    }

    #[test]
    fn a_key_typed_after_the_machine_was_reached_counts_as_lost_too() {
        let (typing, news) = std::sync::mpsc::channel();
        let mut back = Back {
            host: "box".into(),
            away: Away {
                since: Instant::now().checked_sub(Duration::from_secs(3)).unwrap(),
                typed: false,
            },
            news,
        };
        assert_eq!(back.note(), "back on box after 3 s");
        let typed = News::Typed(key(KeyCode::Char('x'), KeyModifiers::NONE), Instant::now());
        assert!(typing.send(typed).is_ok());
        assert!(
            back.note()
                .ends_with("what you typed meanwhile was not sent")
        );
        // The line broke again before the session was told.
        let away = back.untold();
        assert!(away.typed && away.since.elapsed() >= Duration::from_secs(3));
    }

    #[test]
    fn the_notice_fits_a_narrow_terminal_and_shows_no_control_characters() {
        let why = one_line("debug\nssh: \x1b[31mNo route\x07 to host\n\n");
        assert_eq!(why, "ssh: [31mNo route to host");
        let lines = fitted(&notice("box", &why, None), 20);
        assert!(lines.iter().all(|l| l.chars().count() == 20), "{lines:?}");
    }
}
