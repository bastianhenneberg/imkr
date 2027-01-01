//! A question or answer whole, in a dialog over the keeper's window:
//! `imkr question show F3` (or `imkr answer show A2`) running in a popup
//! that the board's Enter opens. The text scrolls; Esc closes. An open
//! question has an answer field under it: Enter sends what is typed, word
//! for word, the same as `imkr question answer F3 "…"`; Alt+Enter or
//! Ctrl+J starts a new line, Ctrl+R takes the recommendation. Without a
//! terminal, `show` prints the entry whole.

use std::fmt::Write as _;
use std::io::{IsTerminal, Write};

use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::board::Item;
use crate::question::{self, Question, State, wrap};
use crate::reply::{self, Reply};

/// What a dialog shows, read afresh while it is open.
#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    /// A question of the board, with the questions it refers to.
    Question {
        question: Question,
        refs: Vec<(u32, Option<String>)>,
    },
    /// One of the keeper's answers.
    Answer(Reply),
}

impl Subject {
    /// The question to answer, while it is open.
    fn open(&self) -> Option<&Question> {
        match self {
            Subject::Question { question, .. } if question.state == State::Open => Some(question),
            _ => None,
        }
    }
}

/// Reads `item` of `session` from its file.
pub fn load(session: &str, item: Item) -> Result<Subject> {
    match item {
        Item::Question(id) => {
            let board = question::read(&question::path(session)?)?;
            let question = board
                .questions
                .iter()
                .find(|q| q.id == id)
                .cloned()
                .with_context(|| format!("there is no F{id}"))?;
            let refs = question
                .refs
                .iter()
                .map(|r| {
                    let text = board.questions.iter().find(|q| q.id == *r);
                    (*r, text.map(|q| q.text.clone()))
                })
                .collect();
            Ok(Subject::Question { question, refs })
        }
        Item::Answer(id) => reply::read(&reply::path(session)?)?
            .replies
            .into_iter()
            .find(|r| r.id == id)
            .map(Subject::Answer)
            .with_context(|| format!("there is no A{id}")),
    }
}

/// `text` broken to `width`, its own line breaks kept, each line
/// starting with `indent`.
fn paragraphs(text: &str, width: usize, indent: &str) -> Vec<String> {
    text.trim()
        .lines()
        .flat_map(|line| {
            if line.trim().is_empty() {
                vec![String::new()]
            } else {
                wrap(line, width, indent)
            }
        })
        .collect()
}

/// The lines that show `subject` whole, `width` wide; the first is its
/// heading.
pub fn lines(subject: &Subject, width: usize) -> Vec<String> {
    let width = width.max(20);
    let mut out = Vec::new();
    let part = |out: &mut Vec<String>, title: String, text: &str| {
        out.push(String::new());
        out.push(title);
        out.extend(paragraphs(text, width, "  "));
    };
    match subject {
        Subject::Question { question: q, refs } => {
            let mut head = format!("F{}", q.id);
            head.push_str(match q.state {
                State::Open => " · open",
                State::Answered => " · answered",
                State::Superseded => " · dropped",
            });
            if let Some(from) = &q.from {
                let _ = write!(head, " · from {from}");
            }
            if let Some(at) = crate::protocol::chrono_like(q.at) {
                let _ = write!(head, " · asked {at}");
            }
            out.extend(wrap(&head, width, ""));
            out.push(String::new());
            out.extend(paragraphs(&q.text, width, ""));
            if let Some(recommend) = &q.recommend {
                part(&mut out, "Recommended:".to_owned(), recommend);
            }
            if !refs.is_empty() {
                out.push(String::new());
                out.push("About:".to_owned());
                for (id, text) in refs {
                    let line = match text {
                        Some(text) => format!("F{id} {text}"),
                        None => format!("F{id} (not on the board)"),
                    };
                    out.push(format!("  {}", question::one_line(&line, width - 2)));
                }
            }
            if let Some(answer) = &q.answer {
                let when = q.closed_at.and_then(crate::protocol::chrono_like);
                let note = match (when, &q.answered_by) {
                    (Some(at), Some(by)) => format!(" ({at}, from {by})"),
                    (Some(at), None) => format!(" ({at})"),
                    (None, Some(by)) => format!(" (from {by})"),
                    (None, None) => String::new(),
                };
                part(&mut out, format!("Your answer{note}:"), answer);
            }
            match (q.state, q.by) {
                (State::Superseded, Some(by)) => {
                    out.push(String::new());
                    out.push(format!("Taken over by F{by}."));
                }
                (State::Superseded, None) => {
                    out.push(String::new());
                    out.push("Taken off the board without an answer.".to_owned());
                }
                _ => {}
            }
        }
        Subject::Answer(reply) => {
            let mut head = format!("A{}", reply.id);
            if let Some(at) = crate::protocol::chrono_like(reply.at) {
                let _ = write!(head, " · {at}");
            }
            if reply.dropped_at.is_some() {
                head.push_str(" · taken back");
            }
            out.extend(wrap(&head, width, ""));
            if let Some(q) = &reply.question {
                part(&mut out, "Your question:".to_owned(), q);
            }
            part(&mut out, "The keeper's answer:".to_owned(), &reply.text);
        }
    }
    out
}

/// The answer being typed, with a cursor in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Field {
    text: Vec<char>,
    /// Where the next character goes, counted in characters.
    cursor: usize,
}

impl Field {
    pub fn text(&self) -> String {
        self.text.iter().collect()
    }

    fn is_blank(&self) -> bool {
        self.text.iter().all(|c| c.is_whitespace())
    }

    /// Puts `s` in at the cursor; a pasted `\r\n` or `\r` is a new line.
    pub fn insert(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        for c in s.chars().filter(|c| *c == '\n' || !c.is_control()) {
            self.text.insert(self.cursor, c);
            self.cursor += 1;
        }
    }

    fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.text.remove(self.cursor);
        }
    }

    fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
    }

    fn home(&mut self) {
        while self.cursor > 0 && self.text[self.cursor - 1] != '\n' {
            self.cursor -= 1;
        }
    }

    fn end(&mut self) {
        while self.cursor < self.text.len() && self.text[self.cursor] != '\n' {
            self.cursor += 1;
        }
    }

    /// The field broken into rows of `width` characters, and the row and
    /// column of the cursor.
    pub fn rows(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let width = width.max(1);
        let mut rows = vec![String::new()];
        let mut col = 0;
        let mut cursor = (0, 0);
        for (i, c) in self.text.iter().enumerate() {
            if col == width && *c != '\n' {
                rows.push(String::new());
                col = 0;
            }
            if i == self.cursor {
                cursor = (rows.len() - 1, col);
            }
            if *c == '\n' {
                rows.push(String::new());
                col = 0;
            } else {
                rows.last_mut().expect("one row at least").push(*c);
                col += 1;
            }
        }
        if self.cursor >= self.text.len() {
            if col == width {
                rows.push(String::new());
                col = 0;
            }
            cursor = (rows.len() - 1, col);
        }
        (rows, cursor)
    }
}

/// What a key in the dialog asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Stay,
    Close,
    /// Answer the open question with this text.
    Send(String),
}

/// A dialog: where its text is scrolled to and, for an open question,
/// the answer being typed.
#[derive(Clone, Debug, Default)]
pub struct Dialog {
    top: usize,
    pub field: Field,
    /// Esc was pressed once with an answer typed: a second one throws it
    /// away.
    armed: bool,
    /// A line in place of the key help: what went wrong, or what the next
    /// Esc does.
    pub note: Option<String>,
}

impl Dialog {
    /// Whether the dialog has an answer field: the question is open, or
    /// an answer is typed already (the question was answered elsewhere
    /// meanwhile; the text is not thrown away unasked).
    pub fn editing(&self, subject: &Subject) -> bool {
        subject.open().is_some() || !self.field.text.is_empty()
    }

    /// Handles `key`; `page` is how many rows a page scrolls.
    pub fn key(&mut self, key: KeyEvent, subject: &Subject, page: usize) -> Act {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let page = page.max(1);
        let armed = std::mem::take(&mut self.armed);
        self.note = None;
        match key.code {
            KeyCode::Esc | KeyCode::Char('c') if key.code == KeyCode::Esc || ctrl => {
                if self.editing(subject) && !self.field.is_blank() && !armed {
                    self.armed = true;
                    self.note = Some("Esc again throws your answer away".to_owned());
                    return Act::Stay;
                }
                return Act::Close;
            }
            KeyCode::Up => self.top = self.top.saturating_sub(1),
            KeyCode::Down => self.top += 1,
            KeyCode::PageUp => self.top = self.top.saturating_sub(page),
            KeyCode::PageDown => self.top += page,
            _ if self.editing(subject) => return self.edit(key, subject),
            KeyCode::Enter | KeyCode::Char('q') => return Act::Close,
            KeyCode::Char('k') => self.top = self.top.saturating_sub(1),
            KeyCode::Char('j') => self.top += 1,
            KeyCode::Char(' ') => self.top += page,
            KeyCode::Home | KeyCode::Char('g') => self.top = 0,
            KeyCode::End | KeyCode::Char('G') => self.top = usize::MAX,
            _ => {}
        }
        Act::Stay
    }

    /// A key that goes to the answer field.
    fn edit(&mut self, key: KeyEvent, subject: &Subject) -> Act {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let newline = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Enter if newline => self.field.insert("\n"),
            KeyCode::Char('j') if ctrl => self.field.insert("\n"),
            KeyCode::Enter if self.field.is_blank() => {
                self.note = Some("an answer needs its text".to_owned());
            }
            KeyCode::Enter => return Act::Send(self.field.text().trim().to_owned()),
            KeyCode::Char('r') if ctrl => match subject.open().and_then(|q| q.recommend.clone()) {
                Some(recommend) => self.field.insert(&recommend),
                None => self.note = Some("no recommendation to take".to_owned()),
            },
            KeyCode::Char(c) if !ctrl => self.field.insert(&c.to_string()),
            KeyCode::Backspace => self.field.backspace(),
            KeyCode::Delete => self.field.delete(),
            KeyCode::Left => self.field.cursor = self.field.cursor.saturating_sub(1),
            KeyCode::Right => {
                self.field.cursor = (self.field.cursor + 1).min(self.field.text.len());
            }
            KeyCode::Home => self.field.home(),
            KeyCode::End => self.field.end(),
            _ => {}
        }
        Act::Stay
    }

    /// The screen of a dialog `width` × `height` showing `text` (from
    /// `lines`), and where the cursor goes when an answer is typed (row
    /// and column, from 0).
    pub fn screen(
        &mut self,
        subject: &Subject,
        text: &[String],
        width: usize,
        height: usize,
    ) -> (String, Option<(usize, usize)>) {
        let width = width.max(20);
        let height = height.max(3);
        let editing = self.editing(subject);
        let help = if editing {
            "Enter send · Alt+Enter new line · Ctrl+R recommendation · Esc close"
        } else {
            "Esc close · ↑↓ scroll"
        };
        let help = self.note.as_deref().unwrap_or(help);
        let mut bottom = vec![format!("\x1b[2m{}\x1b[0m", question::one_line(help, width))];
        let mut cursor = None;
        if editing {
            let (rows, (row, col)) = self.field.rows(width - 2);
            let room = rows.len().clamp(1, (height / 3).max(3));
            let first = (row + 1).saturating_sub(room);
            for (i, line) in rows.iter().enumerate().skip(first).take(room) {
                let mark = if i == 0 { "› " } else { "  " };
                bottom.push(format!("{mark}{line}"));
            }
            cursor = Some((row - first, col + 2));
        }
        let room = height.saturating_sub(bottom.len());
        self.top = self.top.min(text.len().saturating_sub(room));
        let below = text.len().saturating_sub(self.top + room);
        let shown = if below > 0 {
            room.saturating_sub(1)
        } else {
            room
        };
        let mut rows: Vec<String> = text
            .iter()
            .enumerate()
            .skip(self.top)
            .take(shown)
            .map(|(i, line)| {
                if i == 0 {
                    format!("\x1b[1m{line}\x1b[0m")
                } else {
                    line.clone()
                }
            })
            .collect();
        if below > 0 && room > 0 {
            rows.push(format!("\x1b[2m↓ {below} more · ↑↓ PgUp/PgDn\x1b[0m"));
        }
        rows.resize(room, String::new());
        let cursor = cursor.map(|(row, col)| (row + room + 1, col));
        rows.extend(bottom);
        (format!("\x1b[H\x1b[2J{}", rows.join("\r\n")), cursor)
    }
}

/// Opens `item` of `session` in a popup over the window the list runs in
/// (the keeper's own, or another session's showing its questions): `imkr
/// question show F3` or `imkr answer show A2`, one popup per entry, so a
/// second Enter on the same entry shows the same dialog again.
pub fn open(session: &str, item: Item) -> Result<()> {
    let socket = crate::protocol::socket_path()?;
    let imkr = crate::protocol::own_exe()
        .map_or_else(|_| "imkr".to_owned(), |exe| exe.display().to_string());
    let what = match item {
        Item::Question(_) => "question",
        Item::Answer(_) => "answer",
    };
    let label = item.label();
    // Another session's F3 is not this one's.
    let name = if session == crate::protocol::session_name() {
        label.clone()
    } else {
        format!("{session} {label}")
    };
    crate::client::request_at(
        &socket,
        crate::protocol::Request::Popup {
            title: Some(format!("{name} · Esc closes")),
            name,
            command: vec![
                imkr,
                "-s".to_owned(),
                session.to_owned(),
                what.to_owned(),
                "show".to_owned(),
                label,
            ],
            cwd: None,
        },
    )?;
    Ok(())
}

/// `imkr question show F3` / `imkr answer show A2`: the dialog on a
/// terminal, else the entry printed whole.
pub fn show(session: &str, item: Item) -> Result<()> {
    let subject = load(session, item)?;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        for line in lines(&subject, 100) {
            println!("{line}");
        }
        return Ok(());
    }
    crossterm::terminal::enable_raw_mode().context("no terminal for the dialog")?;
    // Pasted text comes as one piece, so its line breaks do not send.
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "\x1b[?2004h");
    let result = run(session, item, subject, &mut out);
    let _ = write!(out, "\x1b[?2004l\x1b[?25h");
    let _ = out.flush();
    let _ = crossterm::terminal::disable_raw_mode();
    result
}

/// The dialog's loop: draws, reads keys, sends the answer.
fn run(session: &str, item: Item, mut subject: Subject, out: &mut impl Write) -> Result<()> {
    use crossterm::event::{Event, KeyEventKind};
    let mut dialog = Dialog::default();
    let mut shown: Option<String> = None;
    loop {
        let (width, height) = crossterm::terminal::size().unwrap_or((60, 20));
        let (width, height) = (usize::from(width), usize::from(height));
        let text = lines(&subject, width);
        let (screen, cursor) = dialog.screen(&subject, &text, width, height);
        let frame = match cursor {
            Some((row, col)) => format!("{screen}\x1b[{};{}H\x1b[?25h", row + 1, col + 1),
            None => format!("{screen}\x1b[?25l"),
        };
        if shown.as_ref() != Some(&frame) {
            write!(out, "{frame}")?;
            out.flush()?;
            shown = Some(frame);
        }
        if crossterm::event::poll(std::time::Duration::from_millis(500)).unwrap_or(false) {
            let page = height.saturating_sub(4);
            let act = match crossterm::event::read() {
                Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                    dialog.key(key, &subject, page)
                }
                Ok(Event::Paste(text)) if dialog.editing(&subject) => {
                    dialog.field.insert(&text);
                    Act::Stay
                }
                _ => Act::Stay,
            };
            match act {
                Act::Stay => {}
                Act::Close => return Ok(()),
                Act::Send(answer) => match send(session, item, &answer) {
                    Ok(()) => return Ok(()),
                    Err(e) => dialog.note = Some(format!("{e:#}")),
                },
            }
        }
        // Read afresh: answered elsewhere meanwhile, or a new reference.
        if let Ok(fresh) = load(session, item) {
            subject = fresh;
        }
    }
}

/// Answers question `item` of `session` with `answer`, only while it is
/// open.
fn send(session: &str, item: Item, answer: &str) -> Result<()> {
    let Item::Question(id) = item else {
        anyhow::bail!("only a question is answered");
    };
    let now = crate::persist::now();
    question::answer_and_tell(
        &question::path(session)?,
        id,
        answer,
        now,
        &question::Origin::here()?,
        |note| question::tell_keeper(session, note),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn open_question() -> Subject {
        Subject::Question {
            question: Question {
                id: 3,
                text: format!("{}\n\nZweiter Absatz.", "Lange Frage ".repeat(30)),
                from: Some("bee api-fix".to_owned()),
                recommend: Some("behalten".to_owned()),
                refs: vec![1, 9],
                at: 0,
                ..Question::default()
            },
            refs: vec![(1, Some("Die erste Frage".to_owned())), (9, None)],
        }
    }

    fn typed(dialog: &mut Dialog, subject: &Subject, text: &str) {
        for c in text.chars() {
            assert_eq!(dialog.key(key(KeyCode::Char(c)), subject, 5), Act::Stay);
        }
    }

    #[test]
    fn the_dialog_shows_the_question_whole_with_its_paragraphs() {
        let text = lines(&open_question(), 40);
        assert_eq!(text[0], "F3 · open · from bee api-fix");
        let body = text.join("\n");
        assert_eq!(body.matches("Lange").count(), 30, "{body}");
        assert!(body.contains("\n\nZweiter Absatz."), "{body}");
        assert!(body.contains("Recommended:\n  behalten"), "{body}");
        assert!(body.contains("About:\n  F1 Die erste Frage\n  F9 (not on the board)"));
        assert!(text.iter().all(|l| l.chars().count() <= 40), "{text:?}");
        let reply = Subject::Answer(Reply {
            id: 2,
            question: Some("wie weit?".to_owned()),
            text: "Drei von fünf.\nF4 offen.".to_owned(),
            ..Reply::default()
        });
        let body = lines(&reply, 40).join("\n");
        assert_eq!(
            body,
            "A2\n\nYour question:\n  wie weit?\n\nThe keeper's answer:\n  Drei von fünf.\n  F4 offen."
        );
    }

    #[test]
    fn an_open_question_is_answered_word_for_word_over_several_lines() {
        let subject = open_question();
        let mut dialog = Dialog::default();
        assert!(dialog.editing(&subject));
        typed(&mut dialog, &subject, "Ja, \"so\"");
        dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
            &subject,
            5,
        );
        typed(&mut dialog, &subject, "und j k q");
        dialog.key(
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL),
            &subject,
            5,
        );
        dialog.field.insert("eingefügt\r\nzwei");
        assert_eq!(
            dialog.key(key(KeyCode::Enter), &subject, 5),
            Act::Send("Ja, \"so\"\nund j k q\neingefügt\nzwei".to_owned())
        );
    }

    #[test]
    fn ctrl_r_takes_the_recommendation_and_enter_wants_text() {
        let subject = open_question();
        let mut dialog = Dialog::default();
        assert_eq!(dialog.key(key(KeyCode::Enter), &subject, 5), Act::Stay);
        assert_eq!(dialog.note.as_deref(), Some("an answer needs its text"));
        dialog.key(
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
            &subject,
            5,
        );
        assert_eq!(
            dialog.key(key(KeyCode::Enter), &subject, 5),
            Act::Send("behalten".to_owned())
        );
    }

    #[test]
    fn esc_closes_but_asks_twice_before_throwing_an_answer_away() {
        let subject = open_question();
        let mut dialog = Dialog::default();
        assert_eq!(dialog.key(key(KeyCode::Esc), &subject, 5), Act::Close);
        typed(&mut dialog, &subject, "halb");
        assert_eq!(dialog.key(key(KeyCode::Esc), &subject, 5), Act::Stay);
        assert!(dialog.note.as_deref().unwrap().contains("Esc again"));
        assert_eq!(dialog.key(key(KeyCode::Esc), &subject, 5), Act::Close);
        let mut dialog = Dialog::default();
        typed(&mut dialog, &subject, "halb");
        dialog.key(key(KeyCode::Esc), &subject, 5);
        dialog.key(key(KeyCode::Left), &subject, 5);
        assert_eq!(
            dialog.key(key(KeyCode::Esc), &subject, 5),
            Act::Stay,
            "another key in between disarms it"
        );
    }

    #[test]
    fn an_answered_question_or_a_keeper_answer_only_reads() {
        let Subject::Question { mut question, refs } = open_question() else {
            unreachable!()
        };
        question.state = State::Answered;
        question.answer = Some("schon".to_owned());
        let subject = Subject::Question { question, refs };
        let mut dialog = Dialog::default();
        assert!(!dialog.editing(&subject));
        assert_eq!(dialog.key(key(KeyCode::Char('j')), &subject, 5), Act::Stay);
        assert_eq!(dialog.key(key(KeyCode::Char('q')), &subject, 5), Act::Close);
        assert_eq!(dialog.key(key(KeyCode::Enter), &subject, 5), Act::Close);
        assert!(
            lines(&subject, 40)
                .join("\n")
                .contains("Your answer:\n  schon")
        );
    }

    #[test]
    fn the_field_wraps_and_the_cursor_follows() {
        let mut field = Field::default();
        field.insert("abcdef\ngh");
        assert_eq!(
            field.rows(4),
            (vec!["abcd".into(), "ef".into(), "gh".into()], (2, 2))
        );
        field.insert("ij");
        assert_eq!(field.rows(4).1, (3, 0), "a full row puts the cursor below");
        field.cursor = 0;
        assert_eq!(field.rows(4).1, (0, 0));
        field.cursor = 7;
        field.home();
        assert_eq!(field.cursor, 7);
        field.end();
        assert_eq!(field.cursor, 11);
        field.backspace();
        field.cursor = 0;
        field.delete();
        assert_eq!(field.text(), "bcdef\nghi");
    }

    #[test]
    fn the_screen_scrolls_the_text_and_keeps_the_field_at_the_bottom() {
        let subject = open_question();
        let text = lines(&subject, 30);
        let mut dialog = Dialog::default();
        typed(&mut dialog, &subject, "ja");
        let (screen, cursor) = dialog.screen(&subject, &text, 30, 12);
        let rows: Vec<&str> = screen.split("\r\n").collect();
        assert_eq!(rows.len(), 12, "{rows:?}");
        assert!(rows[9].contains("more"), "{rows:?}");
        assert!(rows[10].contains("Enter send"), "{rows:?}");
        assert_eq!(rows[11], "› ja");
        assert_eq!(cursor, Some((11, 4)));
        dialog.key(key(KeyCode::PageDown), &subject, 100);
        let (screen, _) = dialog.screen(&subject, &text, 30, 12);
        assert!(screen.contains("Zweiter Absatz") || screen.contains("F9 (not"));
        assert!(
            !screen.contains("more ·"),
            "scrolled to the end: {screen:?}"
        );
    }
}
