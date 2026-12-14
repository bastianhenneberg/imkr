//! The keeper's question list, as a dialog over the window (`imkr question
//! dialog`) or as the following panes of its window: the question board
//! and the answers under it. Each entry stands on one row — number, time, where
//! it comes from and its text cut to the width — so a long question does
//! not push the others out of sight. ↑↓ (`j`/`k`) move a selection;
//! Enter or `o` opens the selected entry whole in a dialog over the
//! window (`imkr question show F3` in a popup, see `dialog`), where an
//! open question can be answered.

use std::fmt::Write as _;
use std::io::Write;

use anyhow::Result;

use crate::question::{self, Question, State, one_line, wrap};
use crate::reply::{self, Reply};

/// The two tabs of the answers pane under the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    /// The keeper's answers to the user's questions (`imkr answer`).
    Keeper,
    /// The user's answers to the keeper's questions.
    Yours,
}

impl Tab {
    fn other(self) -> Tab {
        match self {
            Tab::Keeper => Tab::Yours,
            Tab::Yours => Tab::Keeper,
        }
    }
}

/// The row over the answers pane that says which tab shows.
fn tab_row(tab: Tab) -> &'static str {
    match tab {
        Tab::Keeper => "[keeper's] yours · Tab",
        Tab::Yours => " keeper's [yours] · Tab",
    }
}

/// The row over the question list in a dialog: which of its three lists
/// shows, and how to get to the next one and out.
fn dialog_row(view: View) -> &'static str {
    match view {
        View::Questions { .. } => "[questions] yours · keeper's · Tab · Esc closes",
        View::Answers {
            tab: Tab::Yours, ..
        } => " questions [yours] keeper's · Tab · Esc closes",
        View::Answers {
            tab: Tab::Keeper, ..
        } => " questions · yours [keeper's] Tab · Esc closes",
    }
}

/// What a following pane shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The open questions, or all of them.
    Questions { all: bool },
    /// The answers pane at `tab`, the latest `last` until `a` shows them
    /// all; Tab switches.
    Answers { tab: Tab, last: usize },
}

/// What a row stands for, and what Enter opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// Question F*n* of the board.
    Question(u32),
    /// The keeper's answer A*n*.
    Answer(u32),
}

impl Item {
    /// `F3` or `A2`.
    pub fn label(self) -> String {
        match self {
            Item::Question(id) => format!("F{id}"),
            Item::Answer(id) => format!("A{id}"),
        }
    }
}

/// What a following pane shows: heading rows (wrapped, so that a narrow
/// pane still says how many are open), then one row per entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub heads: Vec<String>,
    pub entries: Vec<(String, Item)>,
}

/// `head`, then `rest` cut to what is left of `width`.
fn row(head: &str, rest: &str, width: usize) -> String {
    let room = width.saturating_sub(head.chars().count() + 1);
    if rest.trim().is_empty() || room < 4 {
        return one_line(head, width);
    }
    format!("{head} {}", one_line(rest, room))
}

/// A question of the board on one row: number (✓ answered, ✗ dropped),
/// when it was asked, where it comes from and the question.
pub fn question_row(q: &Question, width: usize) -> String {
    let mut head = format!("F{}", q.id);
    match q.state {
        State::Open => {}
        State::Answered => head.push_str(" ✓"),
        State::Superseded => head.push_str(" ✗"),
    }
    if let Some(at) = crate::protocol::chrono_like(q.at) {
        let _ = write!(head, " {at}");
    }
    let rest = match &q.from {
        Some(from) => format!("{from} · {}", q.text),
        None => q.text.clone(),
    };
    row(&head, &rest, width)
}

/// An answered question on one row: number, when it was answered, the
/// question and the answer.
pub fn your_answer_row(q: &Question, width: usize) -> String {
    let mut head = format!("F{}", q.id);
    if let Some(at) = q.closed_at.and_then(crate::protocol::chrono_like) {
        let _ = write!(head, " {at}");
    }
    let answer = q.answer.as_deref().unwrap_or("");
    row(&head, &format!("{} → {answer}", q.text), width)
}

/// One of the keeper's answers on one row: number, time, the user's
/// question and the answer.
pub fn keeper_row(reply: &Reply, width: usize) -> String {
    let mut head = format!("A{}", reply.id);
    if let Some(at) = crate::protocol::chrono_like(reply.at) {
        let _ = write!(head, " {at}");
    }
    let rest = match &reply.question {
        Some(q) => format!("{q} → {}", reply.text),
        None => format!("→ {}", reply.text),
    };
    row(&head, &rest, width)
}

/// The rows of `view` for session `session` in a pane `width` wide;
/// `every` shows all answers instead of the last few.
pub fn view_rows(session: &str, view: View, width: usize, every: bool) -> Rows {
    let width = width.max(20);
    let failed = |e: anyhow::Error| Rows {
        heads: wrap(&format!("{e:#}"), width, ""),
        entries: Vec::new(),
    };
    match view {
        View::Questions { all } => match question::path(session).and_then(|f| question::read(&f)) {
            Ok(board) => questions_rows(&board, session, width, all),
            Err(e) => failed(e),
        },
        View::Answers { tab, last } => {
            let last = (!every).then_some(last);
            let mut rows = match tab {
                Tab::Keeper => match reply::path(session).and_then(|f| reply::read(&f)) {
                    Ok(replies) => {
                        let shown = replies.shown(false);
                        Rows {
                            heads: wrap(&reply::head(shown.len(), session, last), width, ""),
                            entries: shown
                                .into_iter()
                                .take(last.unwrap_or(usize::MAX))
                                .map(|r| (keeper_row(r, width), Item::Answer(r.id)))
                                .collect(),
                        }
                    }
                    Err(e) => failed(e),
                },
                Tab::Yours => match question::path(session).and_then(|f| question::read(&f)) {
                    Ok(board) => {
                        let answered = board.answered();
                        Rows {
                            heads: wrap(
                                &question::answers_head(answered.len(), session, last),
                                width,
                                "",
                            ),
                            entries: answered
                                .into_iter()
                                .take(last.unwrap_or(usize::MAX))
                                .map(|q| (your_answer_row(q, width), Item::Question(q.id)))
                                .collect(),
                        }
                    }
                    Err(e) => failed(e),
                },
            };
            rows.heads.insert(0, one_line(tab_row(tab), width));
            rows
        }
    }
}

/// The board's rows: the open questions, or all with `all`.
pub fn questions_rows(board: &question::Board, session: &str, width: usize, all: bool) -> Rows {
    let open = board.open().count();
    let head = match (open, all) {
        (0, false) => format!("questions of {session}: none open"),
        (n, false) => format!("questions of {session}: {n} open · ↵ opens"),
        (n, true) => format!("questions of {session}: {n} open, all shown · ↵ opens"),
    };
    Rows {
        heads: wrap(&head, width, ""),
        entries: board
            .questions
            .iter()
            .filter(|q| all || q.state == State::Open)
            .map(|q| (question_row(q, width), Item::Question(q.id)))
            .collect(),
    }
}

/// The first entry to show so that entry `sel` is in sight among `room`
/// rows, starting from `top` as before. When more follow than fit, the
/// last row says so and holds no entry.
fn scrolled(len: usize, sel: usize, top: usize, room: usize) -> usize {
    if room == 0 || len == 0 {
        return 0;
    }
    let mut top = top.min(len.saturating_sub(room)).min(sel);
    loop {
        let shown = if len - top > room {
            room.saturating_sub(1).max(1)
        } else {
            room
        };
        if sel < top + shown {
            return top;
        }
        top += 1;
    }
}

/// What a key in a following pane asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    Open(Item),
    Quit,
}

/// A following pane: what it shows, the selected entry and where it is
/// scrolled to.
#[derive(Clone, Debug)]
pub struct Follow {
    pub view: View,
    /// All answers instead of the last few (`a`).
    pub every: bool,
    /// The selected entry, kept by what it is when rows come and go.
    selected: Option<Item>,
    sel: usize,
    top: usize,
    /// A line about what went wrong opening a dialog.
    pub note: Option<String>,
    /// Shown as a dialog over the window (`imkr question list`), not as a
    /// pane: Esc or `q` closes it, Tab goes from the open questions to
    /// your answers and the keeper's and back.
    pub dialog: bool,
}

impl Follow {
    pub fn new(view: View) -> Follow {
        Follow {
            view,
            every: false,
            selected: None,
            sel: 0,
            top: 0,
            note: None,
            dialog: false,
        }
    }

    /// Places the selection on what it was, else where it was, and
    /// scrolls so that it is in sight in a pane `height` rows high.
    pub fn settle(&mut self, rows: &Rows, height: usize) {
        let len = rows.entries.len();
        if let Some(i) = self
            .selected
            .and_then(|item| rows.entries.iter().position(|(_, it)| *it == item))
        {
            self.sel = i;
        }
        self.sel = self.sel.min(len.saturating_sub(1));
        self.selected = rows.entries.get(self.sel).map(|(_, item)| *item);
        let room = height.saturating_sub(self.heads(rows).len());
        self.top = scrolled(len, self.sel, self.top, room);
    }

    fn heads(&self, rows: &Rows) -> Vec<String> {
        let mut heads = rows.heads.clone();
        if self.dialog {
            // The dialog's own row says the tab, in place of the
            // answers pane's.
            if matches!(self.view, View::Answers { .. }) && !heads.is_empty() {
                heads.remove(0);
            }
            heads.insert(0, dialog_row(self.view).to_owned());
        }
        heads.extend(self.note.clone());
        heads
    }

    fn select(&mut self, sel: usize, rows: &Rows) {
        self.sel = sel.min(rows.entries.len().saturating_sub(1));
        self.selected = rows.entries.get(self.sel).map(|(_, item)| *item);
    }

    /// Handles `key`; `page` is how many entries a page moves.
    pub fn key(&mut self, key: crossterm::event::KeyEvent, rows: &Rows, page: usize) -> Step {
        use crossterm::event::{KeyCode, KeyModifiers};
        self.note = None;
        let page = page.max(1);
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Step::Quit;
            }
            KeyCode::Esc | KeyCode::Char('q') if self.dialog => return Step::Quit,
            KeyCode::Tab | KeyCode::BackTab if self.dialog => {
                let back = key.code == KeyCode::BackTab;
                let last = question::LAST_ANSWERS;
                let order = [
                    View::Questions { all: false },
                    View::Answers {
                        tab: Tab::Yours,
                        last,
                    },
                    View::Answers {
                        tab: Tab::Keeper,
                        last,
                    },
                ];
                let at = match self.view {
                    View::Questions { .. } => 0,
                    View::Answers {
                        tab: Tab::Yours, ..
                    } => 1,
                    View::Answers {
                        tab: Tab::Keeper, ..
                    } => 2,
                };
                self.view = order[if back { (at + 2) % 3 } else { (at + 1) % 3 }];
                self.every = false;
                self.selected = None;
                self.sel = 0;
                self.top = 0;
            }
            KeyCode::Enter | KeyCode::Char('o') => {
                return rows
                    .entries
                    .get(self.sel)
                    .map_or(Step::Stay, |(_, item)| Step::Open(*item));
            }
            KeyCode::Char('a') if matches!(self.view, View::Answers { .. }) => {
                self.every = !self.every;
                self.selected = None;
                self.sel = 0;
                self.top = 0;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                if let View::Answers { tab, .. } = &mut self.view {
                    *tab = tab.other();
                    self.selected = None;
                    self.sel = 0;
                    self.top = 0;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.select(self.sel.saturating_sub(1), rows),
            KeyCode::Down | KeyCode::Char('j') => self.select(self.sel + 1, rows),
            KeyCode::PageUp => self.select(self.sel.saturating_sub(page), rows),
            KeyCode::PageDown | KeyCode::Char(' ') => self.select(self.sel + page, rows),
            KeyCode::Home | KeyCode::Char('g') => self.select(0, rows),
            KeyCode::End | KeyCode::Char('G') => self.select(usize::MAX, rows),
            _ => {}
        }
        Step::Stay
    }

    /// The screen of a pane `width` × `height`: the headings in bold, the
    /// entries that fit from where it is scrolled, the selected one
    /// inverted across the row, each number in bold. When more follow, the
    /// last row says how many instead of cutting them off unseen. No row
    /// is wider than the pane: the terminal would wrap it and push the
    /// heading out at the top.
    pub fn screen(&self, rows: &Rows, width: usize, height: usize) -> String {
        let cut = |text: &str| -> String { text.chars().take(width).collect() };
        let mut lines: Vec<String> = self
            .heads(rows)
            .into_iter()
            .take(height)
            .map(|h| format!("\x1b[1m{}\x1b[0m", cut(&h)))
            .collect();
        let room = height.saturating_sub(lines.len());
        let len = rows.entries.len();
        let below = len.saturating_sub(self.top + room);
        let shown = if below > 0 {
            room.saturating_sub(1)
        } else {
            room
        };
        for (i, (text, _)) in rows.entries.iter().enumerate().skip(self.top).take(shown) {
            let text = &cut(text);
            if i == self.sel {
                let pad = width.saturating_sub(text.chars().count());
                lines.push(format!("\x1b[7m{text}{}\x1b[0m", " ".repeat(pad)));
            } else {
                let (number, rest) = text.split_once(' ').unwrap_or((text, ""));
                let gap = if rest.is_empty() && number == text {
                    ""
                } else {
                    " "
                };
                lines.push(format!("\x1b[1m{number}\x1b[0m{gap}{rest}"));
            }
        }
        if below > 0 && room > 0 {
            let more = len - self.top - shown;
            lines.push(format!(
                "\x1b[2m{}\x1b[0m",
                cut(&format!("↓ {more} more · j/k"))
            ));
        }
        format!("\x1b[H\x1b[2J{}", lines.join("\r\n"))
    }
}

/// Follows the answers pane of `session`, starting at `tab`.
pub fn follow_answers(session: &str, tab: Tab) -> Result<()> {
    follow(
        session,
        View::Answers {
            tab,
            last: question::LAST_ANSWERS,
        },
        false,
    )
}

/// Shows `view` in a pane and draws it again when it changes or the pane
/// gets another size, until the pane is closed. Only what fits is drawn;
/// ↑↓ (j/k, PgUp/PgDn, g/G) move the selection, Enter or `o` opens it in
/// a dialog, `a` in the answers pane switches between the last few and
/// all of them, Tab between the keeper's answers and yours. As a `dialog`
/// Esc closes it and Tab goes through the questions and both answers.
pub fn follow(session: &str, view: View, dialog: bool) -> Result<()> {
    use crossterm::event::{Event, KeyEventKind};
    let mut shown: Option<String> = None;
    let mut out = std::io::stdout().lock();
    // Keys come one by one, without echo; without a terminal there are none.
    let raw = crossterm::terminal::enable_raw_mode().is_ok();
    // No cursor blinking in a board nobody types into.
    let _ = write!(out, "\x1b[?25l");
    let mut pane = Follow::new(view);
    pane.dialog = dialog;
    let result = loop {
        let (width, height) = crossterm::terminal::size().unwrap_or((40, 20));
        let (width, height) = (usize::from(width), usize::from(height).max(1));
        let rows = view_rows(session, pane.view, width, pane.every);
        pane.settle(&rows, height);
        let screen = pane.screen(&rows, width, height);
        if shown.as_ref() != Some(&screen) {
            if write!(out, "{screen}").and_then(|()| out.flush()).is_err() {
                break Ok(());
            }
            shown = Some(screen);
        }
        if !raw {
            std::thread::sleep(std::time::Duration::from_millis(500));
            continue;
        }
        if !crossterm::event::poll(std::time::Duration::from_millis(500)).unwrap_or(false) {
            continue;
        }
        let Ok(Event::Key(key)) = crossterm::event::read() else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        let page = height.saturating_sub(rows.heads.len() + 1);
        match pane.key(key, &rows, page) {
            Step::Quit => break Ok(()),
            Step::Open(item) => {
                if let Err(e) = crate::dialog::open(session, item) {
                    pane.note = Some(one_line(&format!("{e:#}"), width));
                }
            }
            Step::Stay => {}
        }
    };
    if raw {
        let _ = crossterm::terminal::disable_raw_mode();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::question::Board;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn board() -> Board {
        let mut board = Board::default();
        board.add(Question {
            text: "Soll die Biene den alten Zweig loeschen oder behalten, und wenn ja, \
                   wann genau — vor oder nach dem Release am Freitag?"
                .to_owned(),
            from: Some("bee kunden-x".to_owned()),
            recommend: Some("behalten".to_owned()),
            ..Question::default()
        });
        let second = board.add(Question {
            text: "Schon beantwortet".to_owned(),
            ..Question::default()
        });
        board.answer(second, "ja\nund zwar sofort", 1).unwrap();
        board.add(Question {
            text: "Dritte".to_owned(),
            refs: vec![1],
            ..Question::default()
        });
        board
    }

    /// As a dialog Esc closes and Tab goes through the open questions,
    /// your answers and the keeper's; as a pane neither does.
    #[test]
    fn the_dialog_closes_on_esc_and_tabs_through_questions_and_answers() {
        let rows = questions_rows(&board(), "keeper", 60, false);
        let mut pane = Follow::new(View::Questions { all: false });
        assert_eq!(pane.key(key(KeyCode::Esc), &rows, 5), Step::Stay);
        assert_eq!(pane.key(key(KeyCode::Tab), &rows, 5), Step::Stay);
        assert_eq!(
            pane.view,
            View::Questions { all: false },
            "a pane keeps its view"
        );
        pane.dialog = true;
        assert!(pane.heads(&rows)[0].starts_with("[questions] yours"));
        let last = question::LAST_ANSWERS;
        for want in [
            View::Answers {
                tab: Tab::Yours,
                last,
            },
            View::Answers {
                tab: Tab::Keeper,
                last,
            },
            View::Questions { all: false },
        ] {
            assert_eq!(pane.key(key(KeyCode::Tab), &rows, 5), Step::Stay);
            assert_eq!(pane.view, want);
        }
        assert_eq!(pane.key(key(KeyCode::BackTab), &rows, 5), Step::Stay);
        assert_eq!(
            pane.view,
            View::Answers {
                tab: Tab::Keeper,
                last
            }
        );
        // The answers pane's own tab row gives way to the dialog's.
        let answers = Rows {
            heads: vec![tab_row(Tab::Keeper).to_owned(), "answers".to_owned()],
            entries: Vec::new(),
        };
        assert_eq!(
            pane.heads(&answers),
            [dialog_row(pane.view).to_owned(), "answers".to_owned()]
        );
        assert_eq!(pane.key(key(KeyCode::Esc), &rows, 5), Step::Quit);
        assert_eq!(pane.key(key(KeyCode::Char('q')), &rows, 5), Step::Quit);
    }

    #[test]
    fn every_question_stands_on_one_row_however_long() {
        let rows = questions_rows(&board(), "keeper", 40, false);
        assert_eq!(rows.heads, ["questions of keeper: 2 open · ↵ opens"]);
        let items: Vec<Item> = rows.entries.iter().map(|(_, i)| *i).collect();
        assert_eq!(items, [Item::Question(1), Item::Question(3)]);
        let (first, _) = &rows.entries[0];
        assert_eq!(first.chars().count(), 40, "{first:?}");
        assert!(first.starts_with("F1 bee kunden-x · Soll"), "{first:?}");
        assert!(first.ends_with('…'), "{first:?}");
        assert_eq!(rows.entries[1].0, "F3 Dritte");
        let all = questions_rows(&board(), "keeper", 80, true);
        assert!(all.entries.iter().any(|(r, _)| r.starts_with("F2 ✓ ")));
    }

    #[test]
    fn an_answer_row_holds_question_and_answer_on_one_line() {
        let board = board();
        let q = board.questions.iter().find(|q| q.id == 2).unwrap();
        let row = your_answer_row(q, 60);
        assert!(!row.contains('\n'), "{row:?}");
        assert!(
            row.contains("Schon beantwortet → ja und zwar sofort"),
            "{row:?}"
        );
        let reply = Reply {
            id: 4,
            question: Some("wie weit?".to_owned()),
            text: "wort ".repeat(40),
            ..Reply::default()
        };
        let row = keeper_row(&reply, 30);
        assert_eq!(row.chars().count(), 30, "{row:?}");
        assert!(row.starts_with("A4 wie weit? → wort"), "{row:?}");
    }

    #[test]
    fn the_selection_moves_and_enter_opens_the_selected_entry() {
        let rows = questions_rows(&board(), "keeper", 40, true);
        let mut pane = Follow::new(View::Questions { all: true });
        pane.settle(&rows, 10);
        assert_eq!(
            pane.key(key(KeyCode::Enter), &rows, 5),
            Step::Open(Item::Question(1))
        );
        pane.key(key(KeyCode::Down), &rows, 5);
        pane.key(key(KeyCode::Char('j')), &rows, 5);
        pane.key(key(KeyCode::Char('j')), &rows, 5);
        assert_eq!(
            pane.key(key(KeyCode::Char('o')), &rows, 5),
            Step::Open(Item::Question(3)),
            "the selection stops at the last entry"
        );
        pane.key(key(KeyCode::Char('k')), &rows, 5);
        assert_eq!(
            pane.key(key(KeyCode::Enter), &rows, 5),
            Step::Open(Item::Question(2))
        );
        pane.key(key(KeyCode::Char('g')), &rows, 5);
        assert_eq!(
            pane.key(key(KeyCode::Enter), &rows, 5),
            Step::Open(Item::Question(1))
        );
        assert_eq!(
            pane.key(
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                &rows,
                5
            ),
            Step::Quit
        );
        assert_eq!(
            pane.key(key(KeyCode::Enter), &Rows::default(), 5),
            Step::Stay,
            "nothing to open in an empty pane"
        );
    }

    #[test]
    fn the_selection_stays_on_its_entry_when_one_above_goes() {
        let mut board = board();
        board.add(Question {
            text: "Vierte".to_owned(),
            ..Question::default()
        });
        let rows = questions_rows(&board, "k", 40, false);
        let mut pane = Follow::new(View::Questions { all: false });
        pane.settle(&rows, 10);
        pane.key(key(KeyCode::Down), &rows, 5);
        board.answer(1, "weg", 9).unwrap();
        let rows = questions_rows(&board, "k", 40, false);
        pane.settle(&rows, 10);
        assert_eq!(
            pane.key(key(KeyCode::Enter), &rows, 5),
            Step::Open(Item::Question(3))
        );
    }

    #[test]
    fn the_selected_row_is_inverted_and_kept_in_sight() {
        let mut board = Board::default();
        for i in 1..=20 {
            board.add(Question {
                text: format!("Frage {i}"),
                ..Question::default()
            });
        }
        let rows = questions_rows(&board, "k", 40, false);
        assert_eq!(rows.heads.len(), 1, "{rows:?}");
        let mut pane = Follow::new(View::Questions { all: false });
        pane.settle(&rows, 6);
        let screen = pane.screen(&rows, 40, 6);
        assert!(screen.contains("\x1b[7mF1 Frage 1"), "{screen:?}");
        assert!(screen.contains("↓ 16 more"), "{screen:?}");
        for _ in 0..9 {
            pane.key(key(KeyCode::Down), &rows, 4);
        }
        pane.settle(&rows, 6);
        let screen = pane.screen(&rows, 40, 6);
        assert_eq!(screen.matches("\r\n").count(), 5, "six rows: {screen:?}");
        assert!(screen.contains("\x1b[7mF10 Frage 10"), "{screen:?}");
        assert!(
            screen.contains("\x1b[1mF7\x1b[0m Frage 7") && !screen.contains("F6\x1b"),
            "F7 to F10 show: {screen:?}"
        );
        assert!(screen.contains("↓ 10 more"), "{screen:?}");
        pane.key(key(KeyCode::Char('G')), &rows, 4);
        pane.settle(&rows, 6);
        let screen = pane.screen(&rows, 40, 6);
        assert!(screen.contains("\x1b[7mF20 Frage 20"), "{screen:?}");
        assert!(!screen.contains("more"), "{screen:?}");
    }

    /// The rows of a screen as the pane shows them: escapes and the
    /// clearing in front taken out.
    fn visible(screen: &str) -> Vec<String> {
        let mut text = String::new();
        let mut chars = screen.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                // CSI: up to and including the final byte.
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                text.push(c);
            }
        }
        text.split("\r\n").map(str::to_owned).collect()
    }

    /// A pane narrower than the rows: each row is cut at its edge, so the
    /// terminal does not wrap it and push the heading out at the top.
    /// `view_rows` lays the rows out for at least 20 columns; an 80-column
    /// terminal with the 38-column sidebar leaves a third pane 6.
    #[test]
    fn a_narrow_pane_keeps_its_heading_in_sight() {
        let rows = questions_rows(&board(), "keeper", 20, false);
        let mut pane = Follow::new(View::Questions { all: false });
        pane.settle(&rows, 14);
        let shown = visible(&pane.screen(&rows, 6, 14));
        assert!(
            shown.iter().all(|r| r.chars().count() <= 6),
            "a row wider than the pane: {shown:?}"
        );
        assert_eq!(shown, ["questi", "2 open", "F1 bee", "F3 Dri"]);
        let mut pane = Follow::new(View::Questions { all: true });
        pane.settle(&rows, 14);
        let selected = pane.screen(&questions_rows(&board(), "k", 20, true), 6, 14);
        assert!(selected.contains("\x1b[7mF1 bee\x1b[0m"), "{selected:?}");
    }

    #[test]
    fn tab_and_a_keep_their_meaning_in_the_answers_pane() {
        let mut pane = Follow::new(View::Answers {
            tab: Tab::Keeper,
            last: 10,
        });
        let rows = Rows::default();
        pane.key(key(KeyCode::Tab), &rows, 5);
        assert_eq!(
            pane.view,
            View::Answers {
                tab: Tab::Yours,
                last: 10
            }
        );
        pane.key(key(KeyCode::Char('a')), &rows, 5);
        assert!(pane.every);
        let mut board_pane = Follow::new(View::Questions { all: false });
        board_pane.key(key(KeyCode::Char('a')), &rows, 5);
        assert!(!board_pane.every, "a means nothing on the board");
    }
}
