//! The window: paints the grid, hands on keys and mouse, and says why a
//! session is gone when nobody asked for that.

mod typing;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::{
    BorderStyle, Bounds, ClipboardItem, ContentMask, Context, Corners, Edges, ElementInputHandler,
    FocusHandle, Font, FontId, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollEvent, Styled, TextRun, TextSystem, Window, canvas, div, fill, outline, point, px, quad,
    rgb, size, transparent_black,
};
use imkr::embed::event::{Event, MouseEventKind};
use imkr::embed::grid::{FollowedColours, Parser, Rgb, TerminalColours};
use imkr::embed::plain;

use crate::boxes::{self, Shape, Turn};
use crate::compose::Composed;
use crate::fonts::{self, Fonts};
use crate::keys::Alt;
use crate::mouse;
use crate::mouse::{Cells, Wheel};
use crate::palette::Palette;
use crate::pictures::{Place, Shown};
use crate::runs::{self, Drawn, Row, Span};
use crate::screen::{Room, Screen, Told};
use crate::settings::{self, Settings};
use crate::times::{self, Times};

/// Between the window's edge and the cells.
const MARGIN: Pixels = px(8.);
/// How often the theme is looked at.
const THEME_EVERY: Duration = Duration::from_secs(1);
const TITLE: &str = "imkr";
/// How long the window is empty before it says what it waits for.
const PATIENCE: Duration = Duration::from_secs(1);
/// A program names the window as it likes; a title bar has an end.
const LONGEST_TITLE: usize = 120;

/// What the window is to show instead of a session, or above it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub title: String,
    pub lines: Vec<String>,
    /// A command below the lines, which a click copies.
    pub command: Option<&'static str>,
}

/// Starts the client on the screen it is given, or why there is none.
pub type Start = Result<StartClient, Message>;
type StartClient = Box<dyn FnOnce(Arc<Screen>)>;

pub struct View {
    screen: Arc<Screen>,
    /// Waits until the window's size is known.
    start: Option<StartClient>,
    focus: FocusHandle,
    font: FontChoice,
    fonts: Rc<RefCell<Fonts>>,
    colours: FollowedColours,
    palette: Palette,
    cells: Cells,
    /// The buttons held down, the last one pressed at the end, and the cell
    /// the mouse was last in.
    held: Vec<MouseButton>,
    mouse_at: Option<(u16, u16)>,
    wheel: Wheel,
    alt: Alt,
    /// What an input method is composing.
    composed: Option<Rc<Composed>>,
    /// The session's cursor as painted last, as (row, column). Also while
    /// its program hides it: input methods show their list there.
    cursor: (u16, u16),
    title: String,
    /// The session is gone, for this reason.
    over: Option<Message>,
    /// What went wrong beside the session, until it is clicked away.
    notice: Option<Message>,
    /// The client has shown something.
    begun: bool,
    times: Option<Rc<RefCell<Times>>>,
}

/// The font and its size in pixels.
#[derive(Clone)]
struct FontChoice {
    font: Font,
    size: Pixels,
}

/// The font as measured for the screen the window is on.
#[derive(Clone)]
struct Measured {
    choice: FontChoice,
    /// From a row's upper edge down to the line letters stand on.
    baseline: Pixels,
    /// One pixel of the screen or more, for lines.
    stroke: Pixels,
    cell: gpui_kit::Size<Pixels>,
    /// From the window's edge to the cells.
    margin: Pixels,
    /// The screen's pixels in one of the window's.
    scale: f32,
}

impl FontChoice {
    fn of(settings: &Settings, system: &TextSystem) -> Self {
        let family = settings::family(settings.font.as_deref(), settings::monospace, || {
            system.all_font_names()
        });
        Self {
            font: gpui_kit::font(family),
            // Points, 72 to an inch, in pixels, 96 to one.
            size: px(settings.font_size * 96. / 72.),
        }
    }

    /// Cells end on whole pixels of the screen: otherwise the colours behind
    /// neighbouring ones leave a seam.
    fn measured(&self, window: &Window) -> Measured {
        let text = window.text_system();
        let id = text.resolve_font(&self.font);
        let scale = window.scale_factor();
        let snapped =
            |length: Pixels, whole: fn(f32) -> f32| px(whole(length / px(1.) * scale) / scale);
        let advance = text.ch_advance(id, self.size).unwrap_or(self.size * 0.6);
        let ascent = text.ascent(id, self.size);
        // Below the line letters stand on, so a system may call it negative.
        let descent = text.descent(id, self.size).abs();
        let least = px(1. / scale);
        Measured {
            choice: self.clone(),
            baseline: snapped(ascent, f32::round),
            stroke: snapped(self.size / 14., f32::round).max(least),
            cell: size(
                snapped(advance, f32::round).max(least),
                snapped(ascent + descent, f32::ceil).max(least),
            ),
            margin: snapped(MARGIN, f32::round),
            scale,
        }
    }
}

fn colour([red, green, blue]: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, red, green, blue])).into()
}

impl View {
    /// A window on `screen`, which `told` hears from. `start` runs the
    /// client; without one `message` says why there is none.
    pub fn new(
        (screen, told): (Arc<Screen>, UnboundedReceiver<Told>),
        settings: &Settings,
        start: Start,
        notice: Option<Message>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.composed = None;
            }
            cx.notify();
        })
        .detach();
        let mut colours = FollowedColours::default();
        let palette = Palette(colours.changed().unwrap_or(TerminalColours::DARK));
        let (start, over) = match start {
            Ok(start) => (Some(start), None),
            Err(message) => (None, Some(message)),
        };
        Self::listen(told, window, cx);
        Self::follow_theme(cx);
        Self::say_it_waits(cx);
        let font = FontChoice::of(settings, cx.text_system());
        Self::find_fonts(font.font.family.to_string(), cx);
        let times = Times::from_env().map(|times| Rc::new(RefCell::new(times)));
        if let Some(times) = &times {
            keep_times(times, window, cx);
        }
        Self {
            screen,
            start,
            focus,
            fonts: Rc::new(RefCell::new(Fonts::new(font.font.clone()))),
            font,
            colours,
            palette,
            cells: Cells::default(),
            held: Vec::new(),
            mouse_at: None,
            wheel: Wheel::default(),
            alt: Alt::of(cfg!(target_os = "macos"), settings.option_as_alt),
            composed: None,
            cursor: (0, 0),
            title: String::new(),
            over,
            notice,
            begun: false,
            times,
        }
    }

    #[cfg(test)]
    pub fn cells(&self) -> Cells {
        self.cells
    }

    /// Why the session is not shown any more.
    #[cfg(test)]
    pub fn over(&self) -> Option<Message> {
        self.over.clone()
    }

    fn listen(mut told: UnboundedReceiver<Told>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(news) = told.next().await {
                let heard = this.update_in(cx, |this, window, cx| this.hear(news, window, cx));
                if heard.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn follow_theme(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(THEME_EVERY).await;
                let looked = this.update(cx, |this, cx| {
                    if let Some(colours) = this.colours.changed() {
                        this.palette = Palette(colours);
                        cx.notify();
                    }
                });
                if looked.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Without a picture after a while, the window says so: ssh can take
    /// long, or wait for an answer nobody sees it ask for.
    fn say_it_waits(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update(cx, |this, cx| {
                if !this.begun && this.over.is_none() {
                    this.over = Some(Message {
                        title: "Waiting for the session".to_owned(),
                        lines: vec![
                            "Nothing came from it yet. If it is on another machine, `ssh` to \
                             that machine in a terminal shows what it waits for."
                                .to_owned(),
                        ],
                        command: None,
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn find_fonts(own: String, cx: &mut Context<Self>) {
        let system = Arc::clone(cx.text_system());
        let found = cx
            .background_executor()
            .spawn(async move { fonts::installed(&own, &system) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.fonts.borrow_mut().found(found);
                cx.notify();
            });
        })
        .detach();
    }

    /// Has the fonts the last picture lacked made ready, and paints again.
    fn ready_fonts(&mut self, cx: &mut Context<Self>) {
        let Some(order) = self.fonts.borrow_mut().order() else {
            return;
        };
        let system = Arc::clone(cx.text_system());
        let own = self.font.font.clone();
        let made = cx
            .background_executor()
            .spawn(async move { fonts::make_ready(&order, &own, &system) });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let _ = this.update(cx, |this, cx| {
                this.fonts.borrow_mut().ready(&made);
                cx.notify();
            });
        })
        .detach();
    }

    fn hear(&mut self, news: Told, window: &mut Window, cx: &mut Context<Self>) {
        match news {
            Told::Picture => {
                if !std::mem::replace(&mut self.begun, true) {
                    // That it waits.
                    self.over = None;
                }
                let title = self.screen.look(|grid, _| grid.title());
                self.name(title.as_deref().unwrap_or_default(), window);
                // `look` took the news as seen, so it must be painted.
                cx.notify();
            }
            Told::Copied(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Told::Ended(None) => window.remove_window(),
            Told::Ended(Some(why)) => {
                let title = if self.begun {
                    "The session is not shown any more"
                } else {
                    "The session cannot be shown"
                };
                self.over = Some(Message {
                    title: title.to_owned(),
                    lines: vec![
                        plain::line(&uncoloured(&why)),
                        "If it still runs, it goes on. Close this window and start imkr-desktop \
                         again."
                            .to_owned(),
                    ],
                    command: None,
                });
                self.composed = None;
                self.name("", window);
                cx.notify();
            }
        }
    }

    fn name(&mut self, title: &str, window: &mut Window) {
        let title = window_title(title);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
    }

    /// The session is there to be seen. What is typed or clicked before its
    /// first picture was meant for something else, and after it nobody
    /// listens.
    fn shown(&self) -> bool {
        self.begun && self.over.is_none()
    }

    fn pointed(&mut self, kind: MouseEventKind, at: (u16, u16), held: gpui_kit::Modifiers) {
        if self.shown() {
            self.mouse_at = Some(at);
            self.screen.send(Event::Mouse(mouse::event(kind, at, held)));
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent) {
        if !self.shown() {
            return;
        }
        if let Some(button) = mouse::button(event.button) {
            self.held.retain(|held| *held != event.button);
            self.held.push(event.button);
            let at = self.cells.at(event.position);
            self.pointed(MouseEventKind::Down(button), at, event.modifiers);
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent) {
        // Only what was pressed in here is let go in here.
        let Some(held) = self.held.iter().position(|held| *held == event.button) else {
            return;
        };
        self.held.remove(held);
        if let Some(button) = mouse::button(event.button) {
            let at = self.cells.at(event.position);
            self.pointed(MouseEventKind::Up(button), at, event.modifiers);
        }
    }

    /// Said once per cell, as a terminal does.
    fn mouse_moved(&mut self, event: &MouseMoveEvent) {
        let at = self.cells.at(event.position);
        if self.mouse_at == Some(at) {
            return;
        }
        let kind = match self.held.last().copied().and_then(mouse::button) {
            Some(button) => MouseEventKind::Drag(button),
            None => MouseEventKind::Moved,
        };
        self.pointed(kind, at, event.modifiers);
    }

    fn wheel_turned(&mut self, event: &ScrollEvent) {
        let at = self.cells.at(event.position);
        for step in self
            .wheel
            .turned(event.delta, self.cells.cell, event.modifiers)
        {
            self.pointed(step, at, event.modifiers);
        }
    }

    /// As many cells as fit, and the session told if they are others.
    fn lay_out(&mut self, font: &Measured, window: &Window) {
        let view = window.viewport_size();
        let count = |length: Pixels, cell: Pixels| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "floats turn into the nearest number there is"
            )]
            let count = ((length - font.margin * 2.) / cell).floor() as u16;
            count.max(1)
        };
        self.cells = Cells {
            origin: point(font.margin, font.margin),
            cell: font.cell,
            cols: count(view.width, font.cell.width),
            rows: count(view.height, font.cell.height),
        };
        let pixels = |length: Pixels| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "floats turn into the nearest number there is"
            )]
            let pixels = (length / px(1.) * window.scale_factor()).round() as u16;
            pixels
        };
        self.screen.resize(Room {
            cols: self.cells.cols,
            rows: self.cells.rows,
            cell: (pixels(font.cell.width), pixels(font.cell.height)),
        });
        if let Some(start) = self.start.take() {
            start(Arc::clone(&self.screen));
        }
    }

    fn message(&self, message: &Message) -> gpui_kit::Div {
        let colours = &self.palette.0;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .max_w(px(640.))
            .border_1()
            .border_color(colour(colours.sixteen[8]))
            .bg(colour(colours.background))
            .text_color(colour(colours.foreground))
            .font_family(self.font.font.family.clone())
            .text_size(self.font.size)
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(colour(colours.sixteen[3]))
                    .child(message.title.clone()),
            )
            .children(message.lines.iter().map(|line| div().child(line.clone())))
            .children(message.command.map(|command| {
                div()
                    .p_2()
                    .bg(colour(colours.sixteen[8]).opacity(0.3))
                    .cursor_pointer()
                    .child(command)
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
                    })
            }))
    }
}

/// `said` without the sequences that colour it in a terminal.
fn uncoloured(said: &str) -> String {
    let mut parts = said.split("\x1b[");
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |text, part| {
        // Numbers, and the letter that ends them.
        let end = part.find(|c: char| ('@'..='~').contains(&c));
        text + end.map_or("", |end| &part[end + 1..])
    })
}

/// `said` as the window's title: in one line, without control characters.
fn window_title(said: &str) -> String {
    let title = plain::line(said);
    if title.is_empty() {
        return TITLE.to_owned();
    }
    if title.chars().count() > LONGEST_TITLE {
        let cut: String = title.chars().take(LONGEST_TITLE - 1).collect();
        return format!("{cut}…");
    }
    title
}

fn keep_times(times: &Rc<RefCell<Times>>, window: &Window, cx: &mut Context<View>) {
    let card = window.gpu_specs().map_or_else(
        || "unknown graphics card".to_owned(),
        |gpu| {
            let soft = if gpu.is_software_emulated {
                ", software rendering"
            } else {
                ""
            };
            format!(
                "{}, {} {}{soft}",
                gpu.device_name, gpu.driver_name, gpu.driver_info
            )
        },
    );
    times
        .borrow_mut()
        .about(format!("{card}\nscale {}", window.scale_factor()));
    let last = Rc::clone(times);
    cx.on_release(move |_, _| last.borrow_mut().write())
        .detach();
    let times = Rc::downgrade(times);
    cx.spawn(async move |_, cx| {
        loop {
            cx.background_executor().timer(times::EVERY).await;
            let Some(times) = times.upgrade() else {
                return;
            };
            times.borrow_mut().write();
        }
    })
    .detach();
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = self.font.measured(window);
        self.lay_out(&font, window);
        let this = cx.entity();
        let picture = Picture {
            screen: Arc::clone(&self.screen),
            font,
            fonts: Rc::clone(&self.fonts),
            palette: self.palette,
            composed: self.composed.clone(),
            active: window.is_window_active(),
            times: self.times.clone(),
        };
        let focus = self.focus.clone();
        let shown = self.over.is_none().then(|| {
            canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    hear_mouse(&this, window);
                    let typing = ElementInputHandler::new(bounds, this.clone());
                    window.handle_input(&focus, typing, cx);
                    let cursor = picture.paint(bounds.origin, window);
                    this.update(cx, |this, cx| {
                        this.cursor_is(cursor, window);
                        this.ready_fonts(cx);
                    });
                },
            )
            .absolute()
            .size_full()
        });
        div()
            .size_full()
            .bg(colour(self.palette.0.background))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .children(shown)
            .children(self.over.as_ref().map(|message| {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.message(message))
            }))
            .children(self.notice.as_ref().map(|message| {
                self.message(message)
                    .absolute()
                    .top_4()
                    .right_4()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
            }))
    }
}

/// For the whole window, so that a mouse dragged out of the cells, or let
/// go outside of them, is heard of too.
fn hear_mouse(view: &gpui_kit::Entity<View>, window: &mut Window) {
    macro_rules! hear {
        ($event:ty, $handle:ident) => {{
            let view = view.clone();
            window.on_mouse_event(move |event: &$event, phase, _, cx| {
                if phase.bubble() {
                    view.update(cx, |view, _| view.$handle(event));
                }
            });
        }};
    }
    hear!(MouseDownEvent, mouse_down);
    hear!(MouseUpEvent, mouse_up);
    hear!(MouseMoveEvent, mouse_moved);
    hear!(ScrollEvent, wheel_turned);
}

/// What painting needs, apart from the view: it runs after `render`.
struct Picture {
    screen: Arc<Screen>,
    font: Measured,
    fonts: Rc<RefCell<Fonts>>,
    palette: Palette,
    composed: Option<Rc<Composed>>,
    active: bool,
    times: Option<Rc<RefCell<Times>>>,
}

/// Why there is no picture, if so, as a screen of one row and `cols`
/// columns.
fn note(shown: &Shown, cols: u16) -> Option<Parser> {
    let Shown::Refused(why) = shown else {
        return None;
    };
    let mut row = Parser::new(1, cols.max(1), 0);
    // Clear of the frame.
    let room = usize::from(cols).saturating_sub(2);
    let said: String = why.says().chars().take(room).collect();
    row.process(format!(" {said}").as_bytes());
    Some(row)
}

impl Picture {
    /// Says where the cursor is, shown or not.
    fn paint(&self, window_at: Point<Pixels>, window: &mut Window) -> (u16, u16) {
        let began = Instant::now();
        let origin = window_at + point(self.font.margin, self.font.margin);
        let system = Arc::clone(window.text_system());
        let mut fonts = self.fonts.borrow_mut();
        fonts.fit(self.font.choice.size, self.font.cell.width);
        let mut line = |grid: &Parser, row, cursor| {
            runs::row(grid, row, &self.palette, cursor, |text, room, face| {
                fonts.pick(text, room, face, &*system)
            })
        };
        let (rows, cursor, hidden, cols, drawn) = self.screen.look(|grid, drawn| {
            let (cursor, hidden) = (grid.cursor_position(), grid.hide_cursor());
            let (count, cols) = grid.size();
            let rows: Vec<Row> = (0..count)
                .map(|row| {
                    let here = self.active && !hidden && cursor.0 == row;
                    line(grid, row, here.then_some(cursor.1))
                })
                .collect();
            (rows, cursor, hidden, cols, drawn)
        });
        let pictures = self.screen.pictures();
        let pictures: Vec<(Place, Shown, Option<Row>)> = pictures
            .into_iter()
            .map(|(place, shown)| {
                let note = note(&shown, place.cols.min(cols));
                (place, shown, note.map(|note| line(&note, 0, None)))
            })
            .collect();
        let composed = self.composed.as_deref();
        let composed = composed.map(|text| (text, line(text.row(), 0, None)));
        let cell = self.font.cell;
        for (i, row) in (0u16..).zip(&rows) {
            let at = point(origin.x, origin.y + cell.height * f32::from(i));
            self.paint_row(row, at, &fonts, window);
        }
        let all = size(
            cell.width * f32::from(cols),
            cell.height * f32::from(u16::try_from(rows.len()).unwrap_or(u16::MAX)),
        );
        let all = ContentMask {
            bounds: Bounds::new(origin, all),
        };
        window.with_content_mask(Some(all), |window| {
            for (place, shown, note) in &pictures {
                self.paint_picture(*place, shown, note.as_ref(), origin, &fonts, window);
            }
        });
        // Without the keyboard the cursor is a frame.
        let (row, col) = cursor;
        let left = |col: u16| origin.x + cell.width * f32::from(col);
        let top = origin.y + cell.height * f32::from(row);
        if !self.active && !hidden {
            window.paint_quad(outline(
                Bounds::new(point(left(col), top), cell),
                colour(self.palette.0.cursor),
                BorderStyle::Solid,
            ));
        }
        if let Some((text, row)) = &composed {
            let place = text.place(col, cols);
            let room = Bounds::new(
                point(left(place.col), top),
                size(cell.width * f32::from(place.width), cell.height),
            );
            self.paint_composed(text, row, place.hidden, room, &fonts, window);
        }
        if let Some(times) = &self.times {
            times.borrow_mut().painted(began, drawn);
        }
        cursor
    }

    /// A frame instead, with `note`, if there is no picture to paint.
    fn paint_picture(
        &self,
        place: Place,
        shown: &Shown,
        note: Option<&Row>,
        origin: Point<Pixels>,
        fonts: &Fonts,
        window: &mut Window,
    ) {
        let cell = self.font.cell;
        let along = |length: Pixels, cells: u16| length * f32::from(cells);
        let room = Bounds::new(
            origin + point(along(cell.width, place.col), along(cell.height, place.row)),
            size(
                along(cell.width, place.cols),
                along(cell.height, place.rows),
            ),
        );
        if let Shown::Picture(picture) = shown {
            let picture = Arc::clone(picture);
            let painted = window.paint_image(room, room, Corners::default(), picture, 0, false);
            if painted.is_ok() {
                return;
            }
        }
        window.paint_quad(fill(room, colour(self.palette.0.background)));
        window.paint_quad(outline(
            room,
            colour(self.palette.0.sixteen[8]),
            BorderStyle::Solid,
        ));
        if let Some(note) = note {
            self.paint_row(note, room.origin, fonts, window);
        }
    }

    /// Over what the session has in `room`: `row`, which is `text`, without
    /// its first `hidden` columns.
    fn paint_composed(
        &self,
        text: &Composed,
        row: &Row,
        hidden: u16,
        room: Bounds<Pixels>,
        fonts: &Fonts,
        window: &mut Window,
    ) {
        let begins = room.origin.x - self.font.cell.width * f32::from(hidden);
        window.with_content_mask(Some(ContentMask { bounds: room }), |window| {
            window.paint_quad(fill(room, colour(self.palette.0.background)));
            self.paint_row(row, point(begins, room.origin.y), fonts, window);
        });
        if let Some(caret) = text.caret() {
            let at = begins + self.font.cell.width * f32::from(caret);
            let width = self.font.stroke * 2.;
            let caret = Bounds::new(
                point(at.max(room.origin.x), room.origin.y),
                size(width, room.size.height),
            );
            window.paint_quad(fill(caret, colour(self.palette.0.cursor)));
        }
    }

    fn paint_row(&self, row: &Row, at: Point<Pixels>, fonts: &Fonts, window: &mut Window) {
        let Measured {
            choice,
            baseline,
            stroke,
            cell,
            ..
        } = &self.font;
        let left = |col: u16| at.x + cell.width * f32::from(col);
        for span in &row.grounds {
            let area = Bounds::new(
                point(left(span.from), at.y),
                size(cell.width * f32::from(span.to - span.from), cell.height),
            );
            window.paint_quad(fill(area, colour(span.colour)));
        }
        for span in &row.underlines {
            let area = Bounds::new(
                point(left(span.from), at.y + *baseline + *stroke),
                size(cell.width * f32::from(span.to - span.from), *stroke),
            );
            window.paint_quad(fill(area, colour(span.colour)));
        }
        for drawn in &row.drawn {
            self.paint_drawn(drawn, point(left(drawn.col), at.y), window);
        }
        for span in &row.missing {
            self.paint_missing(*span, point(left(span.from), at.y), window);
        }
        if row.text.is_empty() {
            return;
        }
        let runs: Vec<TextRun> = row
            .pieces
            .iter()
            .map(|(len, style)| TextRun {
                len: *len,
                font: fonts.face(style.font, style.face),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            })
            .collect();
        let laid = window
            .text_system()
            .layout_line(&row.text, choice.size, &runs, None);
        // Where the font put the character a glyph belongs to: its marks
        // keep their place beside it.
        let mut start: Option<(usize, Pixels)> = None;
        for run in &laid.runs {
            for glyph in &run.glyphs {
                let Some(character) = row.glyph_at(glyph.index) else {
                    continue;
                };
                let first = match start {
                    Some((of, x)) if of == character.at => x,
                    _ => glyph.position.x,
                };
                start = Some((character.at, first));
                let place = point(
                    left(character.col) + (glyph.position.x - first) * character.scale,
                    at.y + *baseline + glyph.position.y * character.scale,
                );
                paint_glyph(
                    glyph,
                    run.font_id,
                    place,
                    choice.size * character.scale,
                    character.colour,
                    window,
                );
            }
        }
    }

    /// A box for a character no font has.
    fn paint_missing(&self, span: Span, at: Point<Pixels>, window: &mut Window) {
        let Measured { stroke, cell, .. } = &self.font;
        let edge = *stroke * 2.;
        let room = size(cell.width * f32::from(span.to - span.from), cell.height);
        let frame = Bounds::new(
            at + point(edge, edge),
            size(
                (room.width - edge * 2.).max(*stroke),
                (room.height - edge * 2.).max(*stroke),
            ),
        );
        window.paint_quad(quad(
            frame,
            px(0.),
            transparent_black(),
            *stroke,
            colour(span.colour),
            BorderStyle::Solid,
        ));
    }

    fn paint_drawn(&self, drawn: &Drawn, at: Point<Pixels>, window: &mut Window) {
        let Measured {
            stroke,
            cell,
            scale,
            ..
        } = &self.font;
        let pixels = |length: Pixels| (length / px(1.) * scale).round();
        let length = |pixels: f32| px(pixels / scale);
        let room = boxes::Cell {
            width: pixels(cell.width),
            height: pixels(cell.height),
            line: pixels(*stroke),
        };
        let colour = colour(drawn.colour);
        match boxes::shape(drawn.what, room) {
            Some(Shape::Blocks(blocks)) => {
                for block in blocks {
                    let area = Bounds::new(
                        at + point(length(block.x), length(block.y)),
                        size(length(block.width), length(block.height)),
                    );
                    window.paint_quad(fill(area, colour.opacity(block.cover)));
                }
            }
            Some(Shape::Corner(turn)) => {
                let middle = point(
                    length(room.middle(room.width)),
                    length(room.middle(room.height)),
                );
                paint_corner(
                    turn,
                    Bounds::new(at, *cell),
                    middle,
                    *stroke,
                    colour,
                    window,
                );
            }
            None => {}
        }
    }
}

/// A quarter of a round frame that reaches far out of its cell, of which the
/// cell shows its part.
fn paint_corner(
    turn: Turn,
    cell: Bounds<Pixels>,
    middle: Point<Pixels>,
    stroke: Pixels,
    colour: Hsla,
    window: &mut Window,
) {
    let far = cell.size.width.max(cell.size.height) * 2.;
    let none = px(0.);
    let across = |turned: bool, from: Pixels| if turned { from } else { from + stroke - far };
    let frame = Bounds::new(
        cell.origin + point(across(turn.right, middle.x), across(turn.down, middle.y)),
        size(far, far),
    );
    let radius = (cell.size.width - middle.x).min(cell.size.height - middle.y);
    let round = |right, down| {
        if turn == (Turn { right, down }) {
            radius
        } else {
            none
        }
    };
    let side = |there: bool| if there { stroke } else { none };
    let line = quad(
        frame,
        Corners {
            top_left: round(true, true),
            top_right: round(false, true),
            bottom_right: round(false, false),
            bottom_left: round(true, false),
        },
        transparent_black(),
        Edges {
            top: side(turn.down),
            right: side(!turn.right),
            bottom: side(!turn.down),
            left: side(turn.right),
        },
        colour,
        BorderStyle::Solid,
    );
    window.with_content_mask(Some(ContentMask { bounds: cell }), |window| {
        window.paint_quad(line);
    });
}

fn paint_glyph(
    glyph: &gpui_kit::ShapedGlyph,
    font: FontId,
    at: Point<Pixels>,
    size: Pixels,
    text: Rgb,
    window: &mut Window,
) {
    // A glyph the font cannot draw is left out, as GPUI does.
    let _ = if glyph.is_emoji {
        window.paint_emoji(at, font, glyph.id, size)
    } else {
        window.paint_glyph(at, font, glyph.id, size, colour(text))
    };
}

#[cfg(test)]
mod tests {
    use super::{LONGEST_TITLE, PATIENCE, TITLE, View, note, uncoloured, window_title};
    use crate::FIRST_ROOM;
    use crate::pictures::{Refused, Shown};
    use crate::screen::{Screen, Told};
    use crate::settings::Settings;
    use futures::channel::mpsc::{UnboundedSender, unbounded};
    use gpui_kit::{
        ClipboardItem, Modifiers, MouseButton, TestAppContext, VisualTestContext, WindowHandle,
        point, px, size,
    };
    use imkr::embed::Surface;
    use imkr::embed::event::{Event, KeyCode, MouseButton as Button, MouseEventKind};
    use std::sync::Arc;

    /// It takes a screen of its own, and there may be 1024 pictures.
    #[test]
    fn a_picture_that_is_shown_has_no_note() {
        let image = gpui_kit::RenderImage::new(Vec::new());
        assert!(note(&Shown::Picture(Arc::new(image)), 20).is_none());
        let refused = Shown::Refused(Refused::NamesAFile);
        let said = |cols| note(&refused, cols).unwrap().contents();
        assert_eq!(said(40).trim(), Refused::NamesAFile.says());
        assert_eq!(said(8), " image:");
    }

    /// A window whose client does nothing: the test does it.
    pub(super) fn opened(
        cx: &mut TestAppContext,
    ) -> (
        VisualTestContext,
        WindowHandle<View>,
        Arc<Screen>,
        UnboundedSender<Told>,
    ) {
        let (tell, told) = unbounded();
        let screen = Arc::new(Screen::new(FIRST_ROOM, tell.clone()));
        let shown = Arc::clone(&screen);
        let window = cx.open_window(size(px(800.), px(600.)), move |window, cx| {
            let start = Ok(Box::new(|_| ()) as super::StartClient);
            View::new((shown, told), &Settings::default(), start, None, window, cx)
        });
        let cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        (cx, window, screen, tell)
    }

    /// The session's first picture is there.
    pub(super) fn begins(cx: &mut VisualTestContext, tell: &UnboundedSender<Told>) {
        tell.unbounded_send(Told::Picture).unwrap();
        cx.run_until_parked();
    }

    /// What the session was sent, which then ends.
    pub(super) fn sent(screen: &Screen) -> Vec<Event> {
        screen.close();
        std::iter::from_fn(|| screen.next_event().ok()).collect()
    }

    #[gpui_kit::test]
    fn every_button_pressed_is_let_go(cx: &mut TestAppContext) {
        let (mut cx, _window, screen, tell) = opened(cx);
        begins(&mut cx, &tell);
        let none = Modifiers::default();
        let at = |x: f32| point(px(x), px(100.));
        let (left, right) = (MouseButton::Left, MouseButton::Right);
        cx.simulate_mouse_down(at(100.), left, none);
        cx.simulate_mouse_down(at(100.), right, none);
        cx.simulate_mouse_move(at(200.), right, none);
        cx.simulate_mouse_up(at(200.), right, none);
        cx.simulate_mouse_move(at(300.), left, none);
        cx.simulate_mouse_up(at(300.), left, none);
        // Pressed elsewhere.
        cx.simulate_mouse_up(at(300.), left, none);
        cx.simulate_mouse_move(at(400.), None, none);
        let sent = sent(&screen);
        let mouse = sent.iter().filter_map(|event| match event {
            Event::Mouse(mouse) => Some(mouse.kind),
            _ => None,
        });
        assert_eq!(
            mouse.collect::<Vec<_>>(),
            [
                MouseEventKind::Down(Button::Left),
                MouseEventKind::Down(Button::Right),
                MouseEventKind::Drag(Button::Right),
                MouseEventKind::Up(Button::Right),
                MouseEventKind::Drag(Button::Left),
                MouseEventKind::Up(Button::Left),
                MouseEventKind::Moved,
            ]
        );
    }

    /// imkr would hang up on it, and the window lose its session.
    #[gpui_kit::test]
    fn a_paste_too_long_is_refused_and_said(cx: &mut TestAppContext) {
        let (mut cx, window, screen, tell) = opened(cx);
        begins(&mut cx, &tell);
        let mut paste = |text: String| {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            cx.simulate_keystrokes("shift-insert");
            let notice = window.update(&mut cx, |view, _, _| view.notice.take());
            notice.unwrap().map(|said| said.lines.join(" "))
        };
        let said = paste("x".repeat(20 << 20)).unwrap();
        // A number for the text too was the same one for a little too much.
        let numbers = said.split(|c: char| !c.is_ascii_digit());
        let numbers: Vec<_> = numbers.filter(|number| !number.is_empty()).collect();
        assert_eq!(numbers, ["16"], "{said}");
        assert_eq!(paste("short".into()), None);
        let pasted = sent(&screen);
        let pasted = pasted.iter().filter_map(|event| match event {
            Event::Paste(text) => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(pasted.collect::<Vec<_>>(), ["short"]);
    }

    /// It was meant for what had the keyboard before, or for a session
    /// nobody has seen: an Enter could answer an agent there.
    #[gpui_kit::test]
    fn nothing_done_before_the_first_picture_reaches_the_session(cx: &mut TestAppContext) {
        let (mut cx, _window, screen, tell) = opened(cx);
        let none = Modifiers::default();
        let (at, left) = (point(px(100.), px(100.)), MouseButton::Left);
        cx.write_to_clipboard(ClipboardItem::new_string("pasted".into()));
        let clock = cx.executor();
        for _ in ["at once", "while it says that it waits"] {
            cx.simulate_keystrokes("y enter shift-insert");
            cx.simulate_click(at, none);
            cx.simulate_mouse_down(at, left, none);
            cx.simulate_mouse_move(point(px(300.), px(100.)), left, none);
            clock.advance_clock(PATIENCE);
            cx.run_until_parked();
        }
        cx.simulate_resize(size(px(500.), px(300.)));
        begins(&mut cx, &tell);
        // Pressed before.
        cx.simulate_mouse_up(at, left, none);
        cx.simulate_keystrokes("n");
        cx.simulate_mouse_move(at, None, none);
        let sent = sent(&screen);
        assert!(
            matches!(
                &sent[..],
                [Event::Resize(..), Event::Resize(..), Event::Key(key), Event::Mouse(mouse)]
                    if key.code == KeyCode::Char('n') && mouse.kind == MouseEventKind::Moved
            ),
            "{sent:?}"
        );
    }

    #[gpui_kit::test]
    fn a_window_says_that_it_waits_until_there_is_a_picture(cx: &mut TestAppContext) {
        let (mut cx, window, _screen, tell) = opened(cx);
        let clock = cx.executor();
        let mut title = || {
            cx.run_until_parked();
            let over = window.update(&mut cx, |view, _, _| view.over()).unwrap();
            over.map(|message| message.title)
        };
        assert_eq!(title(), None);
        clock.advance_clock(PATIENCE);
        assert_eq!(title().as_deref(), Some("Waiting for the session"));
        tell.unbounded_send(Told::Picture).unwrap();
        assert_eq!(title(), None);
        // Why it is gone stays, whatever comes after it.
        let gone = Told::Ended(Some("\u{1b}[1;31mrefused\u{1b}[0m by \u{1b}[Kssh".into()));
        tell.unbounded_send(gone).unwrap();
        tell.unbounded_send(Told::Picture).unwrap();
        assert_eq!(
            title().as_deref(),
            Some("The session is not shown any more")
        );
        let over = window.update(&mut cx, |view, _, _| view.over()).unwrap();
        assert_eq!(over.unwrap().lines[0], "refused by ssh");
    }

    #[gpui_kit::test]
    fn a_session_never_shown_is_not_called_gone(cx: &mut TestAppContext) {
        let (mut cx, window, screen, _tell) = opened(cx);
        screen.ended(Some("refused".into()));
        cx.run_until_parked();
        let over = window.update(&mut cx, |view, _, _| view.over()).unwrap();
        assert_eq!(over.unwrap().title, "The session cannot be shown");
    }

    #[test]
    fn colours_leave_nothing_behind() {
        assert_eq!(uncoloured("plain [31m"), "plain [31m");
        assert_eq!(uncoloured("\x1b[31mno\x1b[0m way"), "no way");
        assert_eq!(uncoloured("cut \x1b[31"), "cut ");
    }

    #[test]
    fn a_title_is_one_line_with_an_end() {
        assert_eq!(window_title("api › claude"), "api › claude");
        assert_eq!(window_title(" two\nlines\x1b[31m\u{9b}"), "two lines[31m");
        assert_eq!(window_title("\x07"), TITLE);
        let long = window_title(&"ü".repeat(5000));
        assert_eq!(long.chars().count(), LONGEST_TITLE);
        assert!(long.ends_with('…'));
    }
}
