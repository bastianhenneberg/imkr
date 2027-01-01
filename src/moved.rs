//! What the client does where another machine's server has moved it to a
//! session elsewhere: says so and waits for the user before that session is
//! shown. That server knows which agents wait for an answer here. It could
//! ask for an Enter, send the client to one of them, and have the next
//! Enter answer it (#2094).

use std::io::{self, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};

use crate::reconnect::{News, clear, draw, one_line};
use crate::surface::Surface;

/// How long nothing may be typed after Esc before input goes to the next
/// session. Longer than a terminal waits before it repeats a key held down
/// (600 ms is common, 660 the default of X11): a held Esc must not interrupt
/// the agent there.
const PAUSE: Duration = Duration::from_secs(1);

/// Shows `from` (a machine) and `to` (a session) on `surface` until the user
/// presses Esc, which goes nowhere else, and then types nothing for `PAUSE`.
/// `news` brings the surface's events.
pub fn confirm(
    surface: &dyn Surface,
    from: &str,
    to: &str,
    news: &Receiver<News>,
) -> io::Result<()> {
    wait(news, PAUSE, |confirmed| {
        clear(surface)?;
        draw(surface, &notice(from, to, confirmed))
    })
}

/// The waiting of `confirm`. `show` is given whether Esc was pressed.
fn wait(
    news: &Receiver<News>,
    pause: Duration,
    mut show: impl FnMut(bool) -> io::Result<()>,
) -> io::Result<()> {
    show(false)?;
    let shown = Instant::now();
    // When Esc was pressed last, with nothing else typed since.
    let mut confirmed: Option<Instant> = None;
    loop {
        let event = match confirmed {
            None => news.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => news.recv_timeout(pause.saturating_sub(at.elapsed())),
        };
        match event {
            Ok(News::Typed(Event::Resize(..), _)) => show(confirmed.is_some())?,
            // Typed before the user could see it, it answers something else,
            // however late it arrives.
            Ok(News::Typed(event, at)) if is_esc(&event) && at > shown => {
                if confirmed.replace(Instant::now()).is_none() {
                    show(true)?;
                }
            }
            // Alt and a key, or what the terminal answers to a question of
            // the machine before, can arrive in two parts, and the first one
            // alone is an Esc. What follows it tells.
            Ok(News::Typed(event, _)) if is_input(&event) => {
                if confirmed.take().is_some() {
                    show(false)?;
                }
            }
            Ok(_) => {}
            // Disconnected: nothing will be typed any more.
            Err(_) => return Ok(()),
        }
    }
}

/// Esc pressed, by itself.
fn is_esc(event: &Event) -> bool {
    matches!(
        event,
        Event::Key(KeyEvent {
            code: KeyCode::Esc,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            ..
        })
    )
}

/// Whether `event` can answer a question, unlike a new size, where the mouse
/// is or a key let go.
fn is_input(event: &Event) -> bool {
    match event {
        Event::Key(key) => key.kind != KeyEventKind::Release,
        Event::Paste(_) => true,
        Event::Mouse(mouse) => mouse.kind != MouseEventKind::Moved,
        Event::Resize(..) | Event::FocusGained | Event::FocusLost => false,
    }
}

fn notice(from: &str, to: &str, confirmed: bool) -> [String; 3] {
    let todo = if confirmed {
        "now let go of the keys for a second"
    } else {
        "Esc: go on there"
    };
    [
        format!("you are no longer on {}", one_line(from)),
        format!("next: {}", one_line(to)),
        todo.to_owned(),
    ]
}

/// Ends what the session before may have left behind in the terminal and
/// that would hide the next one: an open sequence, a picture still being put
/// together, a part of the screen to scroll in.
pub fn reset_modes(out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"\x18\x1b\\\x1b[?2026l\x1b[0m\x1b(B\x0f\x1b[4l\x1b[?7h\x1b[?6l\x1b[?69l\x1b[r")
}

/// Takes back the colors another machine may have given the terminal, with
/// which the next session could not be read. Only after that: some set
/// theirs with the same sequences.
pub fn reset_colors(out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"\x1b]104\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\\x1b]112\x1b\\")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Sender, channel};
    use std::thread::{JoinHandle, sleep, spawn};

    use crossterm::event::{MouseButton, MouseEvent};

    const SHORT: Duration = Duration::from_millis(200);

    /// `wait` in a thread, with what `show` was given.
    fn waiting() -> (Sender<News>, JoinHandle<Vec<bool>>) {
        let (tell, news) = channel();
        let waiting = spawn(move || {
            let mut shown = Vec::new();
            wait(&news, SHORT, |confirmed| {
                shown.push(confirmed);
                Ok(())
            })
            .unwrap();
            shown
        });
        (tell, waiting)
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(code.into())
    }

    fn mouse(kind: MouseEventKind) -> Event {
        let (column, row, modifiers) = (1, 1, KeyModifiers::NONE);
        Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers,
        })
    }

    fn type_in(tell: &Sender<News>, event: Event) {
        tell.send(News::Typed(event, Instant::now())).unwrap();
    }

    /// Until it is shown.
    fn shown() {
        sleep(SHORT / 2);
    }

    #[test]
    fn nothing_but_esc_goes_on_however_long_it_takes() {
        let with =
            |code, modifiers, kind| Event::Key(KeyEvent::new_with_kind(code, modifiers, kind));
        let (tell, waiting) = waiting();
        shown();
        for event in [
            key(KeyCode::Enter),
            key(KeyCode::Char('y')),
            Event::Paste("\x1b".into()),
            mouse(MouseEventKind::Down(MouseButton::Left)),
            mouse(MouseEventKind::ScrollDown),
            Event::FocusGained,
            with(KeyCode::Esc, KeyModifiers::ALT, KeyEventKind::Press),
            with(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Release),
            Event::Resize(80, 24),
        ] {
            type_in(&tell, event);
            sleep(SHORT / 20);
        }
        sleep(SHORT * 2);
        assert!(!waiting.is_finished());
        drop(tell);
        // Drawn again for the new size only.
        assert_eq!(waiting.join().unwrap(), [false, false]);
    }

    #[test]
    fn esc_goes_on_after_a_pause_and_a_held_one_only_once_let_go() {
        let (tell, waiting) = waiting();
        shown();
        let mut last = Instant::now();
        for _ in 0..6 {
            last = Instant::now();
            type_in(&tell, key(KeyCode::Esc));
            sleep(SHORT / 4);
        }
        // Not input for anything.
        type_in(&tell, mouse(MouseEventKind::Moved));
        assert_eq!(waiting.join().unwrap(), [false, true]);
        assert!(last.elapsed() >= SHORT);
    }

    /// What Alt and a key, or an answer of the terminal, look like when they
    /// arrive in two parts.
    #[test]
    fn an_esc_that_something_follows_does_not_count() {
        for next in [key(KeyCode::Char(']')), Event::Paste("x".into())] {
            let (tell, waiting) = waiting();
            shown();
            type_in(&tell, key(KeyCode::Esc));
            sleep(SHORT / 4);
            type_in(&tell, next);
            sleep(SHORT * 2);
            assert!(!waiting.is_finished());
            drop(tell);
            assert_eq!(waiting.join().unwrap(), [false, true, false]);
        }
    }

    #[test]
    fn an_esc_typed_before_the_notice_is_shown_does_not_count() {
        let (tell, news) = channel();
        let waiting = spawn(move || {
            let (shown, seen) = channel();
            wait(&news, SHORT, |confirmed| {
                // As long as drawing takes on a slow terminal.
                sleep(SHORT);
                shown.send(confirmed).unwrap();
                Ok(())
            })
            .unwrap();
            drop(shown);
            seen.iter().collect::<Vec<_>>()
        });
        type_in(&tell, key(KeyCode::Esc));
        type_in(&tell, Event::Resize(80, 24));
        sleep(SHORT * 5);
        assert!(!waiting.is_finished());
        drop(tell);
        assert_eq!(waiting.join().unwrap(), [false, false]);
    }

    /// As behind a clipboard that took its time.
    #[test]
    fn an_esc_typed_before_the_notice_does_not_count_however_late_it_comes() {
        let typed = Instant::now();
        let (tell, waiting) = waiting();
        shown();
        tell.send(News::Typed(key(KeyCode::Esc), typed)).unwrap();
        sleep(SHORT * 2);
        assert!(!waiting.is_finished());
        drop(tell);
        assert_eq!(waiting.join().unwrap(), [false]);
    }

    #[test]
    fn the_pause_is_longer_than_a_held_key_takes_to_repeat() {
        assert!(PAUSE > Duration::from_millis(660));
    }

    #[test]
    fn the_notice_shows_no_control_characters() {
        let lines = notice("box\x1b[2J", "session work\x07 on alpha", false);
        assert_eq!(lines[0], "you are no longer on box[2J");
        assert_eq!(lines[1], "next: session work on alpha");
    }
}
