//! What is typed: keys, and text from the system. All text takes the way an
//! input method's does, so that nothing arrives by two.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    Bounds, ClipboardItem, Context, EntityInputHandler, KeyDownEvent, Pixels, Point,
    UTF16Selection, Window, point,
};
use imkr::embed::event::{Event, KeyEvent, KeyEventKind, KeyModifiers};

use super::{Message, View};
use crate::clipboard;
use crate::compose::Composed;
use crate::keys::{Pressed, pressed, typed};

impl View {
    /// What it lets pass the system turns into text, and hands that to
    /// `replace_text_in_range`.
    pub(super) fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        // The desktop's own keys. A Mac opens its emoji with one.
        if !self.shown() || event.keystroke.modifiers.platform {
            return;
        }
        match pressed(&event.keystroke, self.alt) {
            // Repeated by us: a Mac offers accents instead.
            Pressed::Text(text) if event.is_held => self.types(&typed(&text, KeyModifiers::NONE)),
            Pressed::Text(_) => return,
            Pressed::Keys(keys) => self.types(&keys),
            Pressed::Paste => self.paste_item(cx.read_from_clipboard(), cx),
            Pressed::Nothing => {}
        }
        cx.stop_propagation();
    }

    fn types(&self, keys: &[KeyEvent]) {
        if let Some(times) = self.times.as_ref().filter(|_| !keys.is_empty()) {
            times.borrow_mut().key();
        }
        for key in keys {
            self.screen.send(Event::Key(KeyEvent {
                // A terminal repeats a key that is held as more of them.
                kind: KeyEventKind::Press,
                ..*key
            }));
        }
    }

    fn paste_item(&mut self, item: Option<ClipboardItem>, cx: &mut Context<Self>) {
        let text = item.and_then(|item| item.text());
        let Some(text) = text.as_deref().and_then(clipboard::pasted) else {
            return;
        };
        if clipboard::fits(&text) {
            self.screen.send(Event::Paste(text));
            return;
        }
        self.notice = Some(Message {
            title: "Too long to paste, click to close".to_owned(),
            lines: vec![
                "There is more text on the clipboard than the 16 MB imkr takes at once. Nothing \
                 was pasted."
                    .to_owned(),
            ],
            command: None,
        });
        cx.notify();
    }

    /// The cursor was painted at `cursor`: the list of an input method goes
    /// with it.
    pub(super) fn cursor_is(&mut self, cursor: (u16, u16), window: &Window) {
        if std::mem::replace(&mut self.cursor, cursor) != cursor {
            window.invalidate_character_coordinates();
        }
    }

    fn compose(&mut self, composed: Option<Composed>, window: &Window, cx: &mut Context<Self>) {
        if composed.is_some() || self.composed.is_some() {
            self.composed = composed.map(Rc::new);
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }
}

/// There is no text here an input method could look at or change, other than
/// what it is composing: what is in the session is the program's.
impl EntityInputHandler for View {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _adjusted: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        self.composed.as_ref()?.text(&range)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let chosen = self.composed.as_ref().map(|text| text.chosen());
        Some(UTF16Selection {
            range: chosen.unwrap_or_default(),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.composed.as_ref().map(|text| 0..text.len())
    }

    /// The input method takes back what it was composing. One that wants it
    /// typed says so itself, and sent here too it would arrive twice.
    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compose(None, window, cx);
    }

    fn paste(&mut self, item: ClipboardItem, _window: &mut Window, cx: &mut Context<Self>) {
        if self.shown() {
            self.paste_item(Some(item), cx);
        }
    }

    /// The text is final. It takes the place of what was composed.
    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.compose(None, window, cx);
        if self.shown() {
            self.types(&typed(text, KeyModifiers::NONE));
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        chosen: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composed = Composed::new(text, chosen).filter(|_| self.shown());
        self.compose(composed, window, cx);
    }

    /// Where the input method shows its list.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _element: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (row, col) = self.cursor;
        let col = self.composed.as_ref().map_or(col, |text| {
            let place = text.place(col, self.cells.cols);
            place.col + text.column(range.start).saturating_sub(place.hidden)
        });
        let cell = self.cells.cell;
        let offset = point(cell.width * f32::from(col), cell.height * f32::from(row));
        Some(Bounds::new(self.cells.origin + offset, cell))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    /// Before, an input method would compose for a session nobody sees.
    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.shown()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{begins, opened, sent};
    use super::View;
    use crate::screen::{Screen, Told};
    use futures::channel::mpsc::UnboundedSender;
    use gpui_kit::{
        Context, EntityInputHandler, KeyDownEvent, Keystroke, TestAppContext, VisualTestContext,
        Window, WindowHandle, px,
    };
    use imkr::embed::Surface;
    use imkr::embed::event::{Event, KeyCode};
    use std::io::Write;
    use std::sync::Arc;

    /// A window on a session that was shown, and an input method.
    struct Typist {
        cx: VisualTestContext,
        window: WindowHandle<View>,
        screen: Arc<Screen>,
        tell: UnboundedSender<Told>,
    }

    impl Typist {
        fn new(cx: &mut TestAppContext) -> Self {
            let (mut cx, window, screen, tell) = opened(cx);
            begins(&mut cx, &tell);
            Self {
                cx,
                window,
                screen,
                tell,
            }
        }

        fn with<T>(
            &mut self,
            act: impl FnOnce(&mut View, &mut Window, &mut Context<View>) -> T,
        ) -> T {
            let done = self.window.update(&mut self.cx, act).unwrap();
            self.cx.run_until_parked();
            done
        }

        fn composes(&mut self, text: &str) {
            self.with(|view, window, cx| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx);
            });
        }

        fn commits(&mut self, text: &str) {
            self.with(|view, window, cx| view.replace_text_in_range(None, text, window, cx));
        }

        fn composing(&mut self) -> Option<String> {
            self.with(|view, _, _| {
                view.composed
                    .as_ref()?
                    .text(&(0..view.composed.as_ref()?.len()))
            })
        }

        fn shows(&mut self, written: &[u8]) {
            let mut out = self.screen.output();
            out.write_all(written).unwrap();
            out.flush().unwrap();
            drop(out);
            self.cx.run_until_parked();
        }

        /// The column and row an input method's list goes to.
        fn list_at(&mut self) -> (u16, u16) {
            self.with(|view, window, cx| {
                let bounds = view
                    .bounds_for_range(0..0, gpui_kit::Bounds::default(), window, cx)
                    .unwrap();
                view.cells
                    .at(bounds.origin + gpui_kit::point(px(1.), px(1.)))
            })
        }

        fn typed(&self) -> String {
            typed_in(&sent(&self.screen))
        }
    }

    /// What was typed, other keys by their names.
    fn typed_in(events: &[Event]) -> String {
        let keys = events.iter().filter_map(|event| match event {
            Event::Key(key) => Some(key.code),
            _ => None,
        });
        keys.map(|code| match code {
            KeyCode::Char(c) => c.to_string(),
            other => format!("<{other}>"),
        })
        .collect()
    }

    /// In the order Wayland has it: the old text goes, the final one comes,
    /// then what is composed next.
    #[gpui_kit::test]
    fn text_arrives_once_it_is_final_and_once(cx: &mut TestAppContext) {
        let mut user = Typist::new(cx);
        for step in ["n", "に", "にほん", "日本"] {
            user.composes(step);
            assert_eq!(user.composing().as_deref(), Some(step));
        }
        user.commits("日本");
        assert_eq!(user.composing(), None);
        // GPUI then clears what it takes for marked still.
        user.commits("");
        user.commits("語");
        user.composes("で");
        // One byte comes as a key that was pressed.
        user.cx.simulate_keystrokes("a");
        assert_eq!(user.composing(), None);
        user.commits("👩‍💻\x1b\r");
        assert_eq!(user.typed(), "日本語a👩‍💻");
    }

    #[gpui_kit::test]
    fn text_that_is_not_final_goes_nowhere(cx: &mut TestAppContext) {
        let mut user = Typist::new(cx);
        user.composes("に");
        user.composes("");
        assert_eq!(user.composing(), None, "deleted again");
        user.composes("に");
        user.with(EntityInputHandler::unmark_text);
        assert_eq!(user.composing(), None, "taken back");
        user.cx.update(|window, _| window.activate_window());
        user.cx.run_until_parked();
        user.composes("に");
        user.cx.deactivate_window();
        assert_eq!(user.composing(), None, "another window has the keyboard");
        user.composes("に");
        user.tell
            .unbounded_send(Told::Ended(Some("gone".into())))
            .unwrap();
        user.cx.run_until_parked();
        assert_eq!(user.composing(), None, "the session is gone");
        user.composes("に");
        assert_eq!(user.composing(), None);
        user.commits("日");
        assert_eq!(user.typed(), "");
    }

    /// It would answer for a session nobody has seen.
    #[gpui_kit::test]
    fn an_input_method_waits_for_the_first_picture(cx: &mut TestAppContext) {
        let (cx, window, screen, tell) = opened(cx);
        let mut user = Typist {
            cx,
            window,
            screen,
            tell,
        };
        let accepts = |user: &mut Typist| user.with(|view, w, cx| view.accepts_text_input(w, cx));
        assert!(!accepts(&mut user));
        user.composes("に");
        assert_eq!(user.composing(), None);
        user.commits("日");
        begins(&mut user.cx, &user.tell);
        assert!(accepts(&mut user));
        user.commits("本");
        assert_eq!(user.typed(), "本");
    }

    /// What is no text is ours alone. Where we let it pass, the system would
    /// hand it over as text as well.
    #[gpui_kit::test]
    fn a_key_is_typed_once(cx: &mut TestAppContext) {
        let mut user = Typist::new(cx);
        user.cx
            .simulate_keystrokes("y space enter ctrl-b shift-tab alt-x->x Y up");
        let keys = sent(&user.screen);
        // Called Return on a Mac.
        let expected = format!("y <{}>b<Back Tab>xY<Up>", KeyCode::Enter);
        assert_eq!(typed_in(&keys), expected, "{keys:?}");
    }

    /// A Mac shows accents instead, and nothing would repeat.
    #[gpui_kit::test]
    fn a_held_key_repeats(cx: &mut TestAppContext) {
        let mut user = Typist::new(cx);
        for is_held in [true, true] {
            // Only the event: no system that makes text of it.
            user.cx.simulate_event(KeyDownEvent {
                keystroke: Keystroke {
                    key: "j".into(),
                    key_char: Some("j".into()),
                    ..Keystroke::default()
                },
                is_held,
                prefer_character_input: false,
            });
        }
        assert_eq!(user.typed(), "jj");
    }

    #[gpui_kit::test]
    fn the_list_is_where_the_text_is(cx: &mut TestAppContext) {
        let mut user = Typist::new(cx);
        user.shows(b"\x1b[3;5H");
        assert_eq!(user.list_at(), (4, 2));
        user.composes("にほん");
        assert_eq!(user.list_at(), (4, 2), "at its beginning");
        // Claude Code hides the cursor and draws one.
        user.shows(b"\x1b[?25l\x1b[5;7H");
        assert_eq!(user.list_at(), (6, 4));
        let cols = user.with(|view, _, _| view.cells.cols);
        user.shows(format!("\x1b[1;{cols}H").as_bytes());
        assert_eq!(user.list_at(), (cols - 6, 0), "room for it");
        user.commits("日");
        assert_eq!(user.list_at(), (cols - 1, 0));
    }
}
