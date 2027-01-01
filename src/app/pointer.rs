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

/// The panes' area and the sidebar's, `width` columns wide, if it is on
/// and there is room for it next to panes at least as wide.
/// A focused sidebar is shown even when it is turned off.
/// `gap` columns keep the sidebar apart from the panes.
fn split_sidebar(
    body: Rect,
    config: &config::Sidebar,
    width: u16,
    focused: bool,
    gap: u16,
) -> (Rect, Option<Rect>) {
    let needed = 2 * u32::from(width) + u32::from(gap);
    if !(config.enabled || focused) || u32::from(body.width) < needed {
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
        let width = self.sidebar_width();
        if self.focus_mode {
            let layout = ScreenLayout {
                top: None,
                body: screen,
                bottom: None,
            };
            let (body, sidebar) = if self.sidebar_focused() {
                split_sidebar(screen, &self.config.sidebar, width, true, 0)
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
            width,
            self.sidebar_focused(),
            spacing.gap_x,
        );
        (layout, body, sidebar)
    }

    /// The widest the sidebar can be on this screen and still show: as
    /// wide as the panes beside it, see `split_sidebar`.
    pub(super) fn sidebar_room(&self) -> u16 {
        if self.focus_mode {
            return self.screen.width / 2;
        }
        let spacing = &self.config.spacing;
        let body = screen_layout(self.screen, &self.config.bars, spacing).body;
        body.width.saturating_sub(spacing.gap_x) / 2
    }

    /// The column that moves the sidebar's width when dragged: its border
    /// on the panes' side, and the gap between it and the panes.
    fn on_sidebar_edge(&self, pos: Position) -> bool {
        let Some(area) = self.sidebar else {
            return false;
        };
        if pos.y < area.y || pos.y >= area.bottom() {
            return false;
        }
        let gap = if self.focus_mode {
            0
        } else {
            self.config.spacing.gap_x
        };
        match self.config.sidebar.side {
            Side::Right => pos.x >= area.x.saturating_sub(gap) && pos.x <= area.x,
            Side::Left => pos.x + 1 >= area.right() && pos.x < area.right() + gap,
        }
    }

    /// The sidebar's width with its edge dragged to column `x`.
    fn sidebar_width_at(&self, x: u16) -> u16 {
        let Some(area) = self.sidebar else {
            return self.sidebar_width();
        };
        match self.config.sidebar.side {
            Side::Right => area.right().saturating_sub(x),
            Side::Left => (x + 1).saturating_sub(area.x),
        }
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
                Some(Drag::Sidebar) => self.keep_sidebar_width(),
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
        if self.on_sidebar_edge(pos) {
            self.drag = Some(Drag::Sidebar);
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
            Some(
                sidebar::Target::SessionPane(i, pane) | sidebar::Target::SessionWindow(i, pane),
            ) => self.go_to_row_pane(i, pane),
            Some(sidebar::Target::Tab(tab)) => self.open_sidebar_tab(tab),
            Some(sidebar::Target::Pane(id)) => self.reveal(id),
            Some(sidebar::Target::Change(i)) => self.open_change(i, false),
            Some(sidebar::Target::File(i)) => {
                self.open_file(i);
            }
            Some(sidebar::Target::Questions) => {
                self.open_questions(&crate::protocol::session_name());
            }
            Some(sidebar::Target::SessionsView) => self.next_sessions_view(),
            Some(sidebar::Target::Machine(i)) => self.show_machine_of_row(i),
            Some(sidebar::Target::NextWaiting) => self.go_to_next_waiting(),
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
            Some(Drag::Sidebar) => {
                let width = self.sidebar_width_at(pos.x);
                self.set_sidebar_width(width, false);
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
            pane.write_aside(&bytes).map_err(|e| format!("{e:#}"))?;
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
        match event.kind {
            MouseEventKind::Down(_) | MouseEventKind::Up(_) | MouseEventKind::Drag(_) => {
                pane.write(&bytes)?;
            }
            // Passing over a dialog, or reading up in it, decides nothing.
            _ => pane.write_aside(&bytes)?,
        }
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
        let (panes, side) = split_sidebar(body, &config, 30, false, 2);
        let side = side.unwrap();
        assert_eq!(panes.right() + 2, side.x);
        assert_eq!(side.right(), body.right());
    }

    #[test]
    fn sidebar_takes_its_side_when_there_is_room() {
        let body = Rect::new(0, 1, 120, 30);
        let mut config = config::Sidebar::default();
        let (panes, side) = split_sidebar(body, &config, 30, false, 0);
        assert_eq!(panes, Rect::new(0, 1, 90, 30));
        assert_eq!(side, Some(Rect::new(90, 1, 30, 30)));

        config.side = Side::Left;
        let (panes, side) = split_sidebar(body, &config, 30, false, 0);
        assert_eq!(panes, Rect::new(30, 1, 90, 30));
        assert_eq!(side, Some(Rect::new(0, 1, 30, 30)));

        assert_eq!(
            split_sidebar(Rect::new(0, 0, 50, 20), &config, 30, false, 0).1,
            None
        );
        config.enabled = false;
        assert_eq!(split_sidebar(body, &config, 30, false, 0), (body, None));
        assert!(split_sidebar(body, &config, 30, true, 0).1.is_some());
    }

    /// The sidebar goes when the panes beside it would be narrower than
    /// it is at its own width: a wide one sooner, a narrow one later.
    #[test]
    fn the_sidebar_hides_by_its_own_width() {
        let config = config::Sidebar::default();
        let shown = |columns, width| {
            split_sidebar(Rect::new(0, 0, columns, 20), &config, width, false, 1)
                .1
                .map(|side| side.width)
        };
        assert_eq!(shown(89, 44), Some(44));
        assert_eq!(shown(88, 44), None);
        assert_eq!(shown(49, 24), Some(24));
        assert_eq!(shown(48, 24), None);
        assert_eq!(shown(61, 30), Some(30));
        assert_eq!(shown(60, 30), None);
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
mod sidebar_width_tests {
    use std::path::{Path, PathBuf};

    use ratatui::crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::layout::Rect;

    use crate::config::Side;
    use crate::persist::SidebarWidth;
    use crate::sidebar;

    use super::super::{App, Mode};

    fn kept_in(name: &str) -> PathBuf {
        let dir = crate::testdir::root().join(format!("sidebar-width-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("sidebar.toml")
    }

    /// An app on a 120 × 30 screen, the sidebar on `side`, its width set
    /// by hand kept at `path`.
    fn app_on(side: Side, path: &Path) -> App {
        let (mut app, rx) = App::for_test();
        std::mem::forget(rx);
        app.config.sidebar.side = side;
        app.screen = Rect::new(0, 0, 120, 30);
        app.sidebar_width_path = Some(path.to_path_buf());
        app.lay_out();
        app
    }

    impl App {
        fn lay_out(&mut self) {
            (_, self.body, self.sidebar) = self.areas(self.screen);
        }
    }

    fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
        app.mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
        app.lay_out();
    }

    fn drag(app: &mut App, from: u16, to: u16) {
        mouse(app, MouseEventKind::Down(MouseButton::Left), from, 5);
        mouse(app, MouseEventKind::Drag(MouseButton::Left), to, 5);
        mouse(app, MouseEventKind::Up(MouseButton::Left), to, 5);
    }

    /// Dragging the sidebar's edge towards the panes widens it and the
    /// panes give way; on the left it is the other edge. Once let go, the
    /// width is kept for every session.
    #[test]
    fn dragging_the_sidebar_edge_sets_its_width() {
        let path = kept_in("drag");
        let mut app = app_on(Side::Right, &path);
        let side = app.sidebar.unwrap();
        assert_eq!(side.width, sidebar::DEFAULT_WIDTH);
        let panes = app.body.width;
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), side.x, 5);
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            side.x - 6,
            5,
        );
        assert_eq!(app.sidebar.unwrap().width, 44);
        assert_eq!(app.body.width, panes - 6, "the panes give way");
        assert!(!path.exists(), "kept only once let go");
        mouse(
            &mut app,
            MouseEventKind::Up(MouseButton::Left),
            side.x - 14,
            5,
        );
        assert_eq!(
            SidebarWidth::load(&path),
            Some(SidebarWidth {
                width: 44,
                config_width: sidebar::DEFAULT_WIDTH
            })
        );

        let path = kept_in("drag-left");
        let mut app = app_on(Side::Left, &path);
        let edge = app.sidebar.unwrap().right() - 1;
        drag(&mut app, edge, edge - 6);
        assert_eq!(app.sidebar.unwrap().width, sidebar::DEFAULT_WIDTH - 6);
        assert_eq!(app.sidebar.unwrap().x, 0);
    }

    /// On a 120-column terminal the default sidebar shows, 38 wide, with
    /// 82 columns for the panes; it goes below 76 columns.
    #[test]
    fn the_default_width_fits_a_120_column_terminal() {
        let path = kept_in("default");
        let mut app = app_on(Side::Right, &path);
        assert_eq!(app.sidebar.map(|side| side.width), Some(38));
        assert_eq!(app.body.width, 82);
        app.screen = Rect::new(0, 0, 76, 30);
        app.lay_out();
        assert_eq!(app.sidebar.map(|side| side.width), Some(38));
        app.screen = Rect::new(0, 0, 75, 30);
        app.lay_out();
        assert_eq!(app.sidebar, None);
    }

    /// A press inside the sidebar, not on its edge, is a click there.
    #[test]
    fn only_the_edge_drags() {
        let path = kept_in("inside");
        let mut app = app_on(Side::Right, &path);
        let side = app.sidebar.unwrap();
        drag(&mut app, side.x + 3, side.x - 10);
        assert_eq!(app.sidebar.unwrap().width, sidebar::DEFAULT_WIDTH);
        drag(&mut app, side.right() - 1, side.x - 10);
        assert_eq!(app.sidebar.unwrap().width, sidebar::DEFAULT_WIDTH);
    }

    /// Never narrower than `MIN_WIDTH`, never wider than the panes beside
    /// it: dragged past either, it stops there and stays shown.
    #[test]
    fn dragging_stops_at_the_limits() {
        let path = kept_in("limits");
        let mut app = app_on(Side::Right, &path);
        let edge = app.sidebar.unwrap().x;
        drag(&mut app, edge, 119);
        assert_eq!(app.sidebar.unwrap().width, sidebar::MIN_WIDTH);
        let edge = app.sidebar.unwrap().x;
        drag(&mut app, edge, 0);
        let side = app.sidebar.expect("still shown");
        assert_eq!(side.width, (120 - app.config.spacing.gap_x) / 2);
        assert!(app.body.width >= side.width);

        app.screen = Rect::new(0, 0, 400, 30);
        app.lay_out();
        let edge = app.sidebar.unwrap().x;
        drag(&mut app, edge, 0);
        assert_eq!(app.sidebar.unwrap().width, sidebar::MAX_WIDTH);
    }

    /// In the sidebar (Ctrl+B e), Ctrl and Alt with ←/→ move its edge by
    /// 1 and 5, as they resize panes after the prefix.
    #[test]
    fn keys_in_the_sidebar_set_its_width() {
        let key = |code, modifiers| KeyEvent::new(code, modifiers);
        for (side, wider) in [(Side::Right, KeyCode::Left), (Side::Left, KeyCode::Right)] {
            let narrower = if wider == KeyCode::Left {
                KeyCode::Right
            } else {
                KeyCode::Left
            };
            let path = kept_in(&format!("keys-{side:?}"));
            let mut app = app_on(side, &path);
            app.mode = Mode::Sidebar(0);
            app.sidebar_key(key(wider, KeyModifiers::CONTROL), 0);
            let start = sidebar::DEFAULT_WIDTH;
            assert_eq!(app.sidebar_width(), start + 1, "{side:?}");
            app.sidebar_key(key(wider, KeyModifiers::ALT), 0);
            assert_eq!(app.sidebar_width(), start + 6, "{side:?}");
            assert_eq!(SidebarWidth::load(&path).map(|s| s.width), Some(start + 6));
            app.sidebar_key(key(narrower, KeyModifiers::ALT), 0);
            assert_eq!(app.sidebar_width(), start + 1, "{side:?}");
            for _ in 0..10 {
                app.sidebar_key(key(narrower, KeyModifiers::ALT), 0);
            }
            assert_eq!(app.sidebar_width(), sidebar::MIN_WIDTH, "{side:?}");
            assert!(
                matches!(app.mode, Mode::Sidebar(_)),
                "the sidebar keeps the keys"
            );
        }
    }

    /// `[sidebar] width` sets it; one set by hand wins until the config
    /// says another width, and what is out of bounds is brought in.
    #[test]
    fn the_config_width_and_the_one_set_by_hand() {
        let parse = |text| crate::config::Config::parse(text).unwrap().sidebar.width;
        assert_eq!(parse(""), sidebar::DEFAULT_WIDTH);
        assert_eq!(parse("[sidebar]\nwidth = 44\n"), 44);
        let path = kept_in("config");
        let mut app = app_on(Side::Right, &path);
        app.config.sidebar.width = 40;
        assert_eq!(app.sidebar_width(), 40);
        app.set_sidebar_width(50, true);
        assert_eq!(app.sidebar_width(), 50);
        app.config.sidebar.width = 36;
        assert_eq!(app.sidebar_width(), 36, "a changed config wins");
        app.config.sidebar.width = 40;
        assert_eq!(app.sidebar_width(), 50, "…while it says what it said");
        app.sidebar_set = None;
        app.config.sidebar.width = 5;
        assert_eq!(app.sidebar_width(), sidebar::MIN_WIDTH);
        app.config.sidebar.width = 500;
        assert_eq!(app.sidebar_width(), sidebar::MAX_WIDTH);
    }

    /// A width set by hand in one session shows in the others at their
    /// next upkeep, and in a session started later.
    #[test]
    fn other_sessions_take_up_the_width() {
        let path = kept_in("follow");
        let mut one = app_on(Side::Right, &path);
        let mut other = app_on(Side::Right, &path);
        one.set_sidebar_width(42, true);
        assert_eq!(other.sidebar_width(), sidebar::DEFAULT_WIDTH);
        other.follow_sidebar_file();
        assert_eq!(other.sidebar_width(), 42);
        assert_eq!(SidebarWidth::load(&path).map(|s| s.width), Some(42));
    }

    /// Two widths kept within one tick of the kernel's clock, as long as
    /// each other in the file: the second one is taken up as well.
    #[test]
    fn a_width_set_again_in_the_same_tick_is_taken_up() {
        let path = kept_in("tick");
        let mut one = app_on(Side::Right, &path);
        let mut other = app_on(Side::Right, &path);
        one.set_sidebar_width(42, true);
        other.follow_sidebar_file();
        assert_eq!(other.sidebar_width(), 42);
        let text = std::fs::read_to_string(&path).unwrap();
        crate::seen::rewrite_unnoticed(&path, &text.replace("42", "46"));
        other.follow_sidebar_file();
        assert_eq!(other.sidebar_width(), 46);
    }

    /// `a` in the sidebar and a click on the session tree's heading switch
    /// between all sessions and this one's family; the choice is kept
    /// beside the width for every session, which take it up at their next
    /// upkeep, until the config's `[sidebar] sessions` changes.
    #[test]
    fn the_session_view_switches_and_is_kept() {
        use crate::config::SessionsView;
        use crate::persist::SidebarSessions;
        let path = kept_in("view");
        let mut app = app_on(Side::Right, &path);
        let mut other = app_on(Side::Right, &path);
        assert_eq!(app.sessions_view(), SessionsView::All);
        app.set_sidebar_width(44, true);
        app.mode = Mode::Sidebar(0);
        app.sidebar_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), 0);
        assert_eq!(app.sessions_view(), SessionsView::Here);
        assert_eq!(app.sidebar_data().view, SessionsView::Here);
        let heading = sidebar::targets(&app.sidebar_data())
            .iter()
            .position(|t| *t == sidebar::Target::SessionsView);
        assert!(
            matches!(app.mode, Mode::Sidebar(i) if Some(i) == heading),
            "the keyboard stays on the heading"
        );
        assert_eq!(
            SidebarSessions::load(&path),
            Some(SidebarSessions {
                sessions: SessionsView::Here,
                config_sessions: SessionsView::All,
            })
        );
        assert_eq!(SidebarWidth::load(&path).map(|s| s.width), Some(44));
        other.follow_sidebar_file();
        assert_eq!(other.sessions_view(), SessionsView::Here);
        assert_eq!(other.sidebar_width(), 44, "the width came along");

        // A click on the heading switches on: to this machine's sessions.
        app.mode = Mode::Normal;
        let area = app.sidebar.unwrap();
        let data = app.sidebar_data();
        let row = sidebar::lines(&data, area.width - 2)
            .iter()
            .position(|(_, t)| *t == Some(sidebar::Target::SessionsView))
            .unwrap();
        let y = area.y + 1 + u16::try_from(row).unwrap();
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            area.x + 3,
            y,
        );
        mouse(
            &mut app,
            MouseEventKind::Up(MouseButton::Left),
            area.x + 3,
            y,
        );
        assert_eq!(app.sessions_view(), SessionsView::Machine);
        other.follow_sidebar_file();
        assert_eq!(other.sessions_view(), SessionsView::Machine);
        app.mode = Mode::Sidebar(0);
        app.sidebar_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), 0);
        assert_eq!(app.sessions_view(), SessionsView::All, "here, machine, all");

        // Set by hand under the config's "all"; the config saying "here"
        // wins, and switching then is kept under it.
        app.sidebar_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), 0);
        app.config.sidebar.sessions = SessionsView::Here;
        assert_eq!(
            app.sessions_view(),
            SessionsView::Here,
            "a changed config wins"
        );
        app.next_sessions_view();
        assert_eq!(app.sessions_view(), SessionsView::Machine);
        app.next_sessions_view();
        assert_eq!(app.sessions_view(), SessionsView::All);
        app.config.sidebar.sessions = SessionsView::All;
        assert_eq!(app.sessions_view(), SessionsView::All);

        // `w` with nothing waiting elsewhere says so and leaves the sidebar.
        app.mode = Mode::Sidebar(0);
        app.sidebar_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE), 0);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(app.flash.as_deref(), Some("no other session is waiting"));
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

    fn received(app: &mut App, log: &Path) -> String {
        crate::app::tests::received(app.panes.get_mut(&7).unwrap(), log)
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
            received(&mut app, &log),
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
        assert_eq!(received(&mut app, &log), "");
        assert_eq!(app.wheel_program(8, 1), Err("no pane 8".to_owned()));
    }
}
