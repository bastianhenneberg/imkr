use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};

use crate::bindings::Command;
use crate::config::{self, Placement, Side};
use crate::keys;
use crate::layout::PaneId;
use crate::mouse;
use crate::sidebar;
use crate::workspace::Workspace;

use super::{
    App, Drag, Mode, NEW_TAB, ScreenLayout, Selection, badge_text, pane_buttons, pane_inner,
    sat_u16, screen_layout, sidebar_buttons, tab_label,
};

/// The most notches one `Request::Scroll` turns the wheel: a long way back
/// to a transcript's end, a few kilobytes to the program.
const MAX_WHEEL_STEPS: u32 = 1000;

/// The panes' area and the sidebar's, if it is on and there is room for it
/// next to panes at least as wide.
/// A focused sidebar is shown even when it is turned off.
/// `gap` columns keep the sidebar apart from the panes.
fn split_sidebar(
    body: Rect,
    config: &config::Sidebar,
    focused: bool,
    gap: u16,
) -> (Rect, Option<Rect>) {
    let width = sidebar::WIDTH;
    if !(config.enabled || focused) || body.width < 2 * width + gap {
        return (body, None);
    }
    let rest = body.width - width - gap;
    match config.side {
        Side::Left => (
            Rect {
                x: body.x + width + gap,
                width: rest,
                ..body
            },
            Some(Rect { width, ..body }),
        ),
        Side::Right => (
            Rect {
                width: rest,
                ..body
            },
            Some(Rect {
                x: body.x + rest + gap,
                width,
                ..body
            }),
        ),
    }
}

/// Two clicks on the same cell within this time make a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// The first and last column of the word around column `col` in `line`,
/// `None` on a space.
fn word_bounds(line: &str, col: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let is_word = |c: &char| !c.is_whitespace() && !"\"'`()[]{}<>|,;".contains(*c);
    if !chars.get(col).is_some_and(is_word) {
        return None;
    }
    let start = chars[..col]
        .iter()
        .rposition(|c| !is_word(c))
        .map_or(0, |i| i + 1);
    let end = chars[col..]
        .iter()
        .position(|c| !is_word(c))
        .map_or(chars.len(), |i| col + i)
        - 1;
    Some((start, end))
}

impl App {
    /// The bar lines, the panes' area and the sidebar's. Focus mode leaves
    /// all of the screen to the panes; a focused sidebar still shows.
    pub(super) fn areas(&self, screen: Rect) -> (ScreenLayout, Rect, Option<Rect>) {
        if self.focus_mode {
            let layout = ScreenLayout {
                top: None,
                body: screen,
                bottom: None,
            };
            let (body, sidebar) = if self.sidebar_focused() {
                split_sidebar(screen, &self.config.sidebar, true, 0)
            } else {
                (screen, None)
            };
            return (layout, body, sidebar);
        }
        let spacing = &self.config.spacing;
        crate::workspace::set_gaps(spacing.gap_x, spacing.gap_y);
        crate::workspace::set_shared_borders(self.config.shared_borders);
        let layout = screen_layout(screen, &self.config.bars, spacing);
        let (body, sidebar) = split_sidebar(
            layout.body,
            &self.config.sidebar,
            self.sidebar_focused(),
            spacing.gap_x,
        );
        (layout, body, sidebar)
    }

    /// The panes of `ws` that are shown, with their areas. In focus mode
    /// that is only the focused one, over all of the panes' area.
    pub(super) fn rects_of(&self, ws: &Workspace) -> Vec<(PaneId, Rect)> {
        if self.focus_mode {
            vec![(ws.focus, self.body)]
        } else {
            ws.rects(self.body)
        }
    }

    /// The shown pane at `pos`, the topmost where floating panes overlap.
    pub(super) fn pane_at(&self, pos: Position) -> Option<(PaneId, Rect)> {
        if self.focus_mode {
            return Some((self.ws.focus, self.body)).filter(|(_, r)| r.contains(pos));
        }
        self.ws.pane_at(pos, self.body)
    }

    /// The area of a pane's screen: inside its border, or all of it in
    /// focus mode, which has no borders.
    pub(super) fn inner(&self, rect: Rect) -> Rect {
        if self.focus_mode {
            rect
        } else {
            pane_inner(rect)
        }
    }

    /// The area inside the focused pane's border.
    pub(super) fn focused_inner(&self) -> Option<Rect> {
        self.inner_of(self.ws.focus)
    }

    pub(super) fn inner_of(&self, id: PaneId) -> Option<Rect> {
        self.rects_of(&self.ws)
            .into_iter()
            .find_map(|(pane, rect)| (pane == id).then(|| self.inner(rect)))
    }

    /// The absolute position of a cell of pane `id` at `row`, `col` in its
    /// current view.
    pub(super) fn to_abs(&self, id: PaneId, row: u16, col: u16) -> (usize, u16) {
        let Some(pane) = self.panes.get(&id) else {
            return (0, col);
        };
        let top = pane.history_len() - pane.scroll_offset();
        (top + usize::from(row), col)
    }

    /// The view row of absolute row `abs` in pane `id`, outside the view
    /// when negative or past the bottom.
    pub(super) fn to_view(&self, id: PaneId, abs: usize) -> i64 {
        let Some(pane) = self.panes.get(&id) else {
            return -1;
        };
        let top = pane.history_len() - pane.scroll_offset();
        i64::try_from(abs).unwrap_or(i64::MAX) - i64::try_from(top).unwrap_or(i64::MAX)
    }

    /// Mouse: click focuses, dragging a floating pane's title bar moves it
    /// and its bottom right corner resizes it, dragging over text selects and
    /// copies it, the wheel scrolls back. Programs that asked for the mouse
    /// get the events instead, unless Shift is held.
    pub(super) fn mouse(&mut self, event: MouseEvent) -> Result<()> {
        if let Mode::Context(_) = self.mode {
            return self.context_mouse(event);
        }
        if !matches!(self.mode, Mode::Normal | Mode::Repeat(..) | Mode::Copy) {
            return Ok(());
        }
        let pos = Position::new(event.column, event.row);
        // A popup takes the mouse inside it; a click outside hides it.
        if let Some(popup) = self.shown_popup() {
            return self.popup_mouse(popup, event, pos);
        }
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => self.left_down(event, pos)?,
            MouseEventKind::Drag(MouseButton::Left) => self.left_drag(event, pos)?,
            MouseEventKind::Up(MouseButton::Left) => match self.drag.take() {
                Some(Drag::Select) => {
                    if self.selection.is_some_and(|s| s.anchor != s.head) {
                        self.copy_selection();
                    } else {
                        self.selection = None;
                    }
                }
                Some(_) => {}
                None => self.forward_to_focused(event)?,
            },
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                self.mouse_scroll(event, pos)?;
            }
            MouseEventKind::Down(MouseButton::Right) => self.open_context(event)?,
            _ => self.forward_to_focused(event)?,
        }
        Ok(())
    }

    /// The mouse while a popup is shown: inside it the popup's program
    /// gets it, a click outside hides it or switches to another popup.
    fn popup_mouse(&mut self, popup: PaneId, event: MouseEvent, pos: Position) -> Result<()> {
        let inner = pane_inner(self.popup_rect());
        if inner.contains(pos) {
            self.forward_mouse(popup, event, inner)?;
        } else if matches!(event.kind, MouseEventKind::Down(_)) {
            // A popup's row in the sidebar switches to it, or hides it.
            let row = self
                .sidebar
                .filter(|area| area.contains(pos))
                .and_then(|area| {
                    sidebar::target_at(&self.sidebar_data(), area, pos, self.sidebar_scroll)
                });
            match row {
                Some(sidebar::Target::Popup(i)) => self.toggle_popup_at(i),
                _ => self.popup_shown = false,
            }
        }
        Ok(())
    }

    /// A left click: on a tab, a button, the sidebar, a divider or a
    /// floating pane's edge, else into a pane.
    fn left_down(&mut self, event: MouseEvent, pos: Position) -> Result<()> {
        self.selection = None;
        self.flash = None;
        // 0 is the + after the tabs.
        if let Some(n) = self.tab_at(pos) {
            if n == 0 {
                self.run_command(Command::NewWorkspace)?;
            } else {
                self.switch_workspace(n);
            }
            return Ok(());
        }
        if let Some(area) = self.sidebar
            && let Some(button) = sidebar_buttons(area)
                .into_iter()
                .find(|b| b.area.contains(pos))
        {
            return self.run_command(button.command);
        }
        if let Some(area) = self.sidebar.filter(|area| area.contains(pos)) {
            self.sidebar_click(area, pos);
            return Ok(());
        }
        let Some((id, rect)) = self.pane_at(pos) else {
            return Ok(());
        };
        if !self.focus_mode
            && let Some(button) = pane_buttons(rect, self.ws.is_floating(id))
                .into_iter()
                .find(|b| b.area.contains(pos))
        {
            self.ws.focus(id);
            return self.run_command(button.command);
        }
        // A border where two tiled panes meet moves when dragged.
        if !self.ws.is_floating(id)
            && self.ws.zoomed.is_none()
            && !self.focus_mode
            && let Some(path) = self.ws.layout.divider_at(pos, self.body)
        {
            self.divider = path;
            self.drag = Some(Drag::Divider);
            return Ok(());
        }
        self.click_into_pane(event, pos, id, rect)
    }

    /// A left click at `pos` into pane `id`, there at `rect`: focuses it,
    /// grabs a floating pane's edge, opens a link with Ctrl, or goes to its
    /// program, else starts a selection or selects a word.
    fn click_into_pane(
        &mut self,
        event: MouseEvent,
        pos: Position,
        id: PaneId,
        rect: Rect,
    ) -> Result<()> {
        if self.copy.is_some_and(|c| c.pane != id) {
            self.leave_copy();
        }
        self.ws.focus(id);
        if self.ws.is_floating(id) && !self.focus_mode {
            if pos.y == rect.y {
                self.drag = Some(Drag::Move {
                    id,
                    dx: pos.x - rect.x,
                });
                return Ok(());
            }
            if pos.x == rect.right() - 1 && pos.y == rect.bottom() - 1 {
                self.drag = Some(Drag::Resize { id });
                return Ok(());
            }
        }
        let inner = self.inner(rect);
        // Ctrl+click opens a link, before the program sees the click.
        if event.modifiers.contains(KeyModifiers::CONTROL) && inner.contains(pos) {
            let at = self.to_abs(id, pos.y - inner.y, pos.x - inner.x);
            if let Some(url) = self.panes.get(&id).and_then(|pane| pane.link_at(at)) {
                self.open_link(url);
                return Ok(());
            }
        }
        if !inner.contains(pos) || self.forward_mouse(id, event, inner)? {
            return Ok(());
        }
        let at = self.to_abs(id, pos.y - inner.y, pos.x - inner.x);
        let double = self
            .last_click
            .is_some_and(|(when, at)| at == pos && when.elapsed() < DOUBLE_CLICK);
        self.last_click = Some((Instant::now(), pos));
        if double {
            self.select_word(id, at);
            return Ok(());
        }
        self.selection = Some(Selection {
            pane: id,
            anchor: at,
            head: at,
        });
        self.drag = Some(Drag::Select);
        Ok(())
    }

    /// A left click into the sidebar at `pos`.
    fn sidebar_click(&mut self, area: Rect, pos: Position) {
        let data = self.sidebar_data();
        match sidebar::target_at(&data, area, pos, self.sidebar_scroll) {
            Some(sidebar::Target::Workspace(n)) => self.switch_workspace(n),
            Some(sidebar::Target::Session(i)) => self.go_to_row(i),
            Some(sidebar::Target::SessionQuestions(i)) => self.questions_of_row(i),
            Some(sidebar::Target::Popup(i)) => self.toggle_popup_at(i),
            Some(sidebar::Target::SessionPane(i, pane)) => self.go_to_row_pane(i, pane),
            Some(sidebar::Target::Tab(tab)) => self.open_sidebar_tab(tab),
            Some(sidebar::Target::Pane(id)) => self.reveal(id),
            Some(sidebar::Target::Change(i)) => self.open_change(i, false),
            Some(sidebar::Target::File(i)) => {
                self.open_file(i);
            }
            Some(sidebar::Target::Questions) => {
                self.open_questions(&crate::protocol::session_name());
            }
            None => {}
        }
    }

    /// Dragging with the left button: a floating pane, its size, a divider
    /// or the selection.
    fn left_drag(&mut self, event: MouseEvent, pos: Position) -> Result<()> {
        match self.drag {
            Some(Drag::Move { id, dx }) => {
                if let Some((_, rect)) =
                    self.ws.rects(self.body).into_iter().find(|(p, _)| *p == id)
                {
                    let moved = Rect {
                        x: pos.x.saturating_sub(dx),
                        y: pos.y,
                        ..rect
                    };
                    self.ws.set_float_rect(id, moved, self.body);
                }
            }
            Some(Drag::Resize { id }) => {
                if let Some((_, rect)) =
                    self.ws.rects(self.body).into_iter().find(|(p, _)| *p == id)
                {
                    let resized = Rect {
                        width: (pos.x + 1).saturating_sub(rect.x),
                        height: (pos.y + 1).saturating_sub(rect.y),
                        ..rect
                    };
                    self.ws.set_float_rect(id, resized, self.body);
                }
            }
            Some(Drag::Divider) => {
                let path = self.divider.clone();
                self.ws.layout.move_divider(&path, pos, self.body);
            }
            Some(Drag::Select) => {
                let Some(sel) = self.selection else {
                    return Ok(());
                };
                let Some(inner) = self.inner_of(sel.pane) else {
                    return Ok(());
                };
                // Dragging past the top or bottom edge scrolls.
                if let Some(pane) = self.panes.get_mut(&sel.pane) {
                    if pos.y < inner.y {
                        pane.scroll(1);
                    } else if pos.y >= inner.bottom() {
                        pane.scroll(-1);
                    }
                }
                let row = pos.y.clamp(inner.y, inner.bottom() - 1) - inner.y;
                let col = pos.x.clamp(inner.x, inner.right() - 1) - inner.x;
                let head = self.to_abs(sel.pane, row, col);
                if let Some(sel) = &mut self.selection {
                    sel.head = head;
                }
            }
            None => self.forward_to_focused(event)?,
        }
        Ok(())
    }

    /// The wheel: scrolls the sidebar, or the pane under the pointer if
    /// its program does not take the mouse.
    fn mouse_scroll(&mut self, event: MouseEvent, pos: Position) -> Result<()> {
        if let Some(area) = self.sidebar.filter(|area| area.contains(pos)) {
            let max = sidebar::max_scroll(&self.sidebar_data(), area.height - 2);
            self.sidebar_scroll = if event.kind == MouseEventKind::ScrollUp {
                self.sidebar_scroll.saturating_sub(3)
            } else {
                (self.sidebar_scroll + 3).min(max)
            };
            return Ok(());
        }
        let Some((id, rect)) = self.pane_at(pos) else {
            return Ok(());
        };
        let inner = self.inner(rect);
        if self.forward_mouse(id, event, inner)? {
            return Ok(());
        }
        let up = event.kind == MouseEventKind::ScrollUp;
        let Some(pane) = self.panes.get_mut(&id) else {
            return Ok(());
        };
        let (alternate, app_cursor) = {
            let parser = pane.screen();
            (
                parser.screen().alternate_screen(),
                parser.screen().application_cursor(),
            )
        };
        if alternate {
            // Full screen programs without mouse support, like less,
            // get arrow keys, as most terminals do.
            let code = if up { KeyCode::Up } else { KeyCode::Down };
            if let Some(bytes) = keys::encode(KeyEvent::new(code, KeyModifiers::NONE), app_cursor) {
                for _ in 0..3 {
                    pane.write(&bytes)?;
                }
            }
        } else {
            pane.scroll(if up { 3 } else { -3 });
        }
        Ok(())
    }

    /// A phone's swipe past the text it holds (`Request::Scroll`): the
    /// wheel turned `steps` notches over the middle of pane `id`, positive
    /// up to older lines, when its program takes the mouse (a full screen
    /// agent scrolling its own transcript). Otherwise nothing, and `false`:
    /// arrow keys could move a selection in a menu, and the pane's own
    /// history is what the phone already shows; the view here never moves.
    pub(super) fn wheel_program(&mut self, id: PaneId, steps: i32) -> Result<bool, String> {
        let pane = self.panes.get_mut(&id).ok_or(format!("no pane {id}"))?;
        let (mode, encoding) = {
            let parser = pane.screen();
            (
                parser.screen().mouse_protocol_mode(),
                parser.screen().mouse_protocol_encoding(),
            )
        };
        let (rows, cols) = pane.size();
        let kind = if steps > 0 {
            MouseEventKind::ScrollUp
        } else {
            MouseEventKind::ScrollDown
        };
        let Some(bytes) =
            mouse::encode(kind, KeyModifiers::NONE, cols / 2, rows / 2, mode, encoding)
        else {
            return Ok(false);
        };
        for _ in 0..steps.unsigned_abs().min(MAX_WHEEL_STEPS) {
            pane.write(&bytes).map_err(|e| format!("{e:#}"))?;
        }
        Ok(true)
    }

    /// Selects and copies the word at `at` in pane `id`, for a double click.
    fn select_word(&mut self, id: PaneId, at: (usize, u16)) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let Some(line) = pane.rows_text().into_iter().nth(at.0) else {
            return;
        };
        let Some((start, end)) = word_bounds(&line, usize::from(at.1)) else {
            return;
        };
        self.selection = Some(Selection {
            pane: id,
            anchor: (at.0, sat_u16(start)),
            head: (at.0, sat_u16(end)),
        });
        self.copy_selection();
    }

    fn forward_to_focused(&mut self, event: MouseEvent) -> Result<()> {
        if let Some(inner) = self.focused_inner() {
            self.forward_mouse(self.ws.focus, event, inner)?;
        }
        Ok(())
    }

    /// Sends `event` to the program in pane `id` if it asked for mouse
    /// events and the pointer is inside the pane. Returns whether it did.
    pub(super) fn forward_mouse(
        &mut self,
        id: PaneId,
        event: MouseEvent,
        inner: Rect,
    ) -> Result<bool> {
        let pos = Position::new(event.column, event.row);
        if event.modifiers.contains(KeyModifiers::SHIFT) || !inner.contains(pos) {
            return Ok(false);
        }
        let Some(pane) = self.panes.get_mut(&id) else {
            return Ok(false);
        };
        let (mode, encoding) = {
            let parser = pane.screen();
            (
                parser.screen().mouse_protocol_mode(),
                parser.screen().mouse_protocol_encoding(),
            )
        };
        let Some(bytes) = mouse::encode(
            event.kind,
            event.modifiers,
            pos.x - inner.x,
            pos.y - inner.y,
            mode,
            encoding,
        ) else {
            return Ok(mode != crate::term::MouseProtocolMode::None);
        };
        pane.write(&bytes)?;
        Ok(true)
    }

    /// The workspace whose tab is at `pos`, if any.
    pub(super) fn tab_at(&self, pos: Position) -> Option<u8> {
        let bars = &self.config.bars;
        let (layout, ..) = self.areas(self.screen);
        let side = if layout.top.is_some_and(|r| r.contains(pos)) {
            Placement::Top
        } else if layout.bottom.is_some_and(|r| r.contains(pos)) {
            Placement::Bottom
        } else {
            return None;
        };
        if bars.tabs != side {
            return None;
        }
        let mut x = if bars.control() == side {
            sat_u16(badge_text(self.keeper).chars().count()).saturating_add(1)
        } else {
            0
        };
        for n in self.workspaces() {
            let Some(ws) = self.workspace_ref(n) else {
                continue;
            };
            let width = sat_u16(tab_label(n, ws).chars().count());
            if (x..x + width).contains(&pos.x) {
                return Some(n);
            }
            x += width;
        }
        (self.free_workspace().is_some() && (x..x + sat_u16(NEW_TAB.len())).contains(&pos.x))
            .then_some(0)
    }

    /// The first workspace number not in use.
    pub(super) fn free_workspace(&self) -> Option<u8> {
        (1..=9).find(|n| !self.workspace_exists(*n))
    }

    /// Remembers the previously focused pane whenever focus moves, however
    /// it moved: keys, mouse, sidebar or workspace switch.
    pub(super) fn track_focus(&mut self) {
        let now = Some(self.ws.focus);
        if now != self.current_focus {
            if self
                .current_focus
                .is_some_and(|id| self.panes.contains_key(&id))
            {
                self.last_focus = self.current_focus;
            }
            self.current_focus = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use crate::config::{self, Side};

    use super::{split_sidebar, word_bounds};

    #[test]
    fn sidebar_keeps_the_gap_from_the_panes() {
        let body = Rect::new(0, 0, 100, 20);
        let config = config::Sidebar::default();
        let (panes, side) = split_sidebar(body, &config, false, 2);
        let side = side.unwrap();
        assert_eq!(panes.right() + 2, side.x);
        assert_eq!(side.right(), body.right());
    }

    #[test]
    fn sidebar_takes_its_side_when_there_is_room() {
        let body = Rect::new(0, 1, 120, 30);
        let mut config = config::Sidebar::default();
        let (panes, side) = split_sidebar(body, &config, false, 0);
        assert_eq!(panes, Rect::new(0, 1, 90, 30));
        assert_eq!(side, Some(Rect::new(90, 1, 30, 30)));

        config.side = Side::Left;
        let (panes, side) = split_sidebar(body, &config, false, 0);
        assert_eq!(panes, Rect::new(30, 1, 90, 30));
        assert_eq!(side, Some(Rect::new(0, 1, 30, 30)));

        assert_eq!(
            split_sidebar(Rect::new(0, 0, 50, 20), &config, false, 0).1,
            None
        );
        config.enabled = false;
        assert_eq!(split_sidebar(body, &config, false, 0), (body, None));
        assert!(split_sidebar(body, &config, true, 0).1.is_some());
    }

    #[test]
    fn double_click_finds_the_word() {
        let line = "cargo test --lib (src/app.rs) done";
        assert_eq!(word_bounds(line, 2), Some((0, 4)));
        assert_eq!(word_bounds(line, 12), Some((11, 15)));
        assert_eq!(word_bounds(line, 20), Some((18, 27)));
        assert_eq!(word_bounds(line, 5), None);
    }
}

#[cfg(test)]
mod wheel_tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::App;

    fn log_in(name: &str) -> PathBuf {
        let dir = crate::testdir::root().join(format!("imkr-wheel-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("got")
    }

    /// An app with pane 7, 12 rows by 60 columns, whose program prints
    /// `modes` and then writes what it gets to `log`.
    fn app_with(modes: &str, log: &Path) -> App {
        let (mut app, rx) = App::for_test();
        std::mem::forget(rx);
        let (events, pane_rx) = std::sync::mpsc::channel();
        std::mem::forget(pane_rx);
        let script = format!(
            "stty raw -echo; printf '{modes}ready'; exec cat > '{}'",
            log.display()
        );
        let command = ["sh".to_owned(), "-c".to_owned(), script];
        let pane = crate::pane::Pane::spawn(
            crate::pane::Spawn {
                id: 7,
                rows: 12,
                cols: 60,
                cwd: None,
                command: &command,
                socket: Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
            },
            events,
        )
        .unwrap();
        let start = Instant::now();
        while !log.exists() || !pane.read(None).contains("ready") {
            assert!(start.elapsed().as_secs() < 10, "the stand-in never started");
            std::thread::sleep(Duration::from_millis(20));
        }
        app.panes.insert(7, pane);
        app
    }

    fn received(log: &Path) -> String {
        std::thread::sleep(Duration::from_millis(300));
        std::fs::read_to_string(log).unwrap()
    }

    /// A full screen agent that takes the mouse (Claude Code with
    /// `tui = "fullscreen"`) scrolls its own transcript: the phone's swipe
    /// reaches it as the wheel over the pane's middle, as at the computer.
    #[test]
    fn a_program_that_takes_the_mouse_gets_the_wheel() {
        let log = log_in("mouse");
        let mut app = app_with("\\033[?1049h\\033[?1000h\\033[?1006h", &log);
        assert_eq!(app.wheel_program(7, 2), Ok(true));
        assert_eq!(app.wheel_program(7, -1), Ok(true));
        assert_eq!(
            received(&log),
            "\x1b[<64;31;7M\x1b[<64;31;7M\x1b[<65;31;7M",
            "two notches up and one down over row 7, column 31"
        );
    }

    /// Without the mouse nothing goes in: arrow keys could move a
    /// selection in a menu, and a shell's history is the phone's own.
    #[test]
    fn a_program_without_the_mouse_gets_nothing() {
        let log = log_in("none");
        let mut app = app_with("\\033[?1049h", &log);
        assert_eq!(app.wheel_program(7, 3), Ok(false));
        assert_eq!(app.wheel_program(7, -3), Ok(false));
        assert_eq!(received(&log), "");
        assert_eq!(app.wheel_program(8, 1), Err("no pane 8".to_owned()));
    }
}
