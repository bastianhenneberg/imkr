//! The mouse as a terminal reports it: by cell, a wheel in steps.

use gpui_kit::{Modifiers, MouseButton, Pixels, Point, ScrollDelta, Size};
use imkr::embed::event as term;
use imkr::embed::event::{KeyModifiers, MouseEvent, MouseEventKind};

/// How many lines imkr scrolls per step of the wheel, and GPUI counts per
/// notch.
const LINES_PER_STEP: f32 = 3.;

/// Where the cells are in the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cells {
    pub origin: Point<Pixels>,
    pub cell: Size<Pixels>,
    pub cols: u16,
    pub rows: u16,
}

impl Cells {
    /// The cell at `position` as (column, row); outside of them the nearest.
    pub fn at(&self, position: Point<Pixels>) -> (u16, u16) {
        let index = |offset: Pixels, step: Pixels, count: u16| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "floats turn into the nearest number there is"
            )]
            let index = (offset / step).floor() as u16;
            index.min(count.saturating_sub(1))
        };
        let offset = position - self.origin;
        (
            index(offset.x, self.cell.width, self.cols),
            index(offset.y, self.cell.height, self.rows),
        )
    }
}

/// `None` for a button terminals do not report.
pub fn button(button: MouseButton) -> Option<term::MouseButton> {
    match button {
        MouseButton::Left => Some(term::MouseButton::Left),
        MouseButton::Right => Some(term::MouseButton::Right),
        MouseButton::Middle => Some(term::MouseButton::Middle),
        MouseButton::Navigate(_) => None,
    }
}

pub fn event(kind: MouseEventKind, (column, row): (u16, u16), held: Modifiers) -> MouseEvent {
    let mut modifiers = KeyModifiers::NONE;
    modifiers.set(KeyModifiers::SHIFT, held.shift);
    modifiers.set(KeyModifiers::ALT, held.alt);
    modifiers.set(KeyModifiers::CONTROL, held.control);
    MouseEvent {
        kind,
        column,
        row,
        modifiers,
    }
}

/// Gathers what a wheel or a touchpad moved into steps.
#[derive(Debug, Default)]
pub struct Wheel {
    /// Of a step, what has not made a whole one yet: across, down.
    rest: (f32, f32),
}

/// More at once is a fault of the device, not a wish.
const MOST_STEPS: u16 = 50;

impl Wheel {
    /// The steps `delta` completes, in cells of `cell`.
    pub fn turned(
        &mut self,
        delta: ScrollDelta,
        cell: Size<Pixels>,
        held: Modifiers,
    ) -> Vec<MouseEventKind> {
        let (mut across, mut down) = match delta {
            ScrollDelta::Lines(lines) => (lines.x, lines.y),
            ScrollDelta::Pixels(pixels) => (pixels.x / cell.width, pixels.y / cell.height),
        };
        // With Shift GPUI turns the wheel sideways. To imkr, Shift means
        // that it takes the mouse rather than the program.
        if held.shift {
            (across, down) = (0., down + across);
        }
        let mut steps = Vec::new();
        let (back, forth) = (MouseEventKind::ScrollUp, MouseEventKind::ScrollDown);
        whole(&mut self.rest.1, down, back, forth, &mut steps);
        let (back, forth) = (MouseEventKind::ScrollLeft, MouseEventKind::ScrollRight);
        whole(&mut self.rest.0, across, back, forth, &mut steps);
        steps
    }
}

fn whole(
    rest: &mut f32,
    lines: f32,
    back: MouseEventKind,
    forth: MouseEventKind,
    steps: &mut Vec<MouseEventKind>,
) {
    if !lines.is_finite() {
        return;
    }
    // Turned around, what was left of the other way is gone.
    if lines * *rest < 0. {
        *rest = 0.;
    }
    *rest += lines / LINES_PER_STEP;
    let count = rest.trunc();
    *rest -= count;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "floats turn into the nearest number there is"
    )]
    let times = (count.abs() as u16).min(MOST_STEPS);
    let step = if count > 0. { back } else { forth };
    steps.extend(std::iter::repeat_n(step, usize::from(times)));
}

#[cfg(test)]
mod tests {
    use super::{Cells, MOST_STEPS, Wheel, event};
    use gpui_kit::{Modifiers, ScrollDelta, point, px, size};
    use imkr::embed::event::{KeyModifiers, MouseEventKind as Kind};

    const NO_STEP: [Kind; 0] = [];

    #[test]
    fn a_position_is_the_cell_under_it() {
        // Cells as on a screen scaled by 1.25: no whole pixels.
        let cells = Cells {
            origin: point(px(8.), px(8.)),
            cell: size(px(8.8), px(19.2)),
            cols: 80,
            rows: 24,
        };
        for ((x, y), cell) in [
            ((8., 8.), (0, 0)),
            ((16.7, 27.1), (0, 0)),
            ((16.9, 27.3), (1, 1)),
            // The margin, and dragged out of the window.
            ((0., 0.), (0, 0)),
            ((-500., 90.), (0, 4)),
            ((8. + 8.8 * 80. - 0.1, 8. + 19.2 * 24. - 0.1), (79, 23)),
            ((9999., 9999.), (79, 23)),
        ] {
            assert_eq!(cells.at(point(px(x), px(y))), cell, "{x}, {y}");
        }
        // Before the window was ever laid out.
        assert_eq!(Cells::default().at(point(px(5.), px(5.))), (0, 0));
    }

    #[test]
    fn held_keys_come_along() {
        let held = Modifiers {
            control: true,
            shift: true,
            ..Modifiers::default()
        };
        let clicked = event(Kind::Moved, (3, 4), held);
        assert_eq!((clicked.column, clicked.row), (3, 4));
        assert_eq!(
            clicked.modifiers,
            KeyModifiers::CONTROL | KeyModifiers::SHIFT
        );
    }

    #[test]
    fn a_notch_is_a_step_and_a_touchpad_gathers() {
        let cell = size(px(10.), px(20.));
        let none = Modifiers::default();
        let mut wheel = Wheel::default();
        let lines = |x, y| ScrollDelta::Lines(point(x, y));
        let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
        assert_eq!(wheel.turned(lines(0., 3.), cell, none), [Kind::ScrollUp]);
        assert_eq!(
            wheel.turned(lines(0., -6.), cell, none),
            [Kind::ScrollDown, Kind::ScrollDown]
        );
        assert_eq!(
            wheel.turned(lines(-3., 0.), cell, none),
            [Kind::ScrollRight]
        );
        // Three lines of 20 pixels are a step.
        assert_eq!(wheel.turned(pixels(40.), cell, none), NO_STEP);
        assert_eq!(wheel.turned(pixels(20.), cell, none), [Kind::ScrollUp]);
        // The other way starts anew.
        assert_eq!(wheel.turned(pixels(50.), cell, none), NO_STEP);
        assert_eq!(wheel.turned(pixels(-50.), cell, none), NO_STEP);
        assert_eq!(wheel.turned(pixels(-10.), cell, none), [Kind::ScrollDown]);
        let all = wheel.turned(lines(0., f32::MAX), cell, none);
        assert_eq!(all.len(), usize::from(MOST_STEPS));
        assert_eq!(wheel.turned(lines(0., f32::NAN), cell, none), NO_STEP);
        assert_eq!(wheel.turned(lines(0., 3.), cell, none), [Kind::ScrollUp]);
    }

    #[test]
    fn shift_does_not_turn_the_wheel_sideways() {
        let held = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let turned = Wheel::default().turned(
            ScrollDelta::Lines(point(3., 0.)),
            size(px(10.), px(20.)),
            held,
        );
        assert_eq!(turned, [Kind::ScrollUp]);
    }
}
