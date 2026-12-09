use std::collections::HashMap;

use crate::locks::Recover;
use crate::protocol::Caps;

use super::{App, Mode, Placements, pane_inner};

impl App {
    /// Whether images are shown: an attached client whose terminal can, and
    /// the setting on.
    pub(super) fn graphics_enabled(&self) -> bool {
        self.config.images && self.graphics_caps().is_some()
    }

    /// What the first client that shows images can do. Programs are told
    /// its cell size, the others may scale a little differently.
    fn graphics_caps(&self) -> Option<Caps> {
        self.clients
            .iter()
            .map(|c| &c.caps)
            .find(|c| c.graphics)
            .cloned()
    }

    /// Tells every pane whether to handle images and the cell size, and
    /// writes the answers to programs' graphics queries.
    pub(super) fn sync_graphics(&mut self) {
        let enabled = self.graphics_enabled();
        let caps = self.graphics_caps().unwrap_or_default();
        let cell = (caps.cell_width, caps.cell_height);
        for pane in self.panes.values_mut() {
            let replies = {
                let mut g = pane.graphics.lock_ok();
                g.enabled = enabled;
                g.cell = cell;
                std::mem::take(&mut g.replies)
            };
            for reply in replies {
                let _ = pane.write(&reply);
            }
        }
    }

    /// What every client that shows images needs after a frame: the new
    /// image data, every image with `resend`, and where the images go, see
    /// `placements`. Images show only in panes nothing is drawn over.
    pub(super) fn image_state(&self, enabled: bool, resend: bool) -> (Vec<u8>, Placements) {
        let mut out = Vec::new();
        for pane in self.panes.values() {
            let mut g = pane.graphics.lock_ok();
            if enabled && resend {
                g.resend();
            }
            for command in g.outbox.drain(..) {
                if enabled {
                    out.extend_from_slice(&command);
                }
            }
        }

        (out, self.image_places(enabled))
    }

    /// Where the images of the shown window go, see `image_state`.
    pub(super) fn image_places(&self, enabled: bool) -> Placements {
        let mut wanted: Placements = HashMap::new();
        // Nothing may be drawn over them, a popup included.
        let quiet = matches!(self.mode, Mode::Normal | Mode::Repeat(..) | Mode::Copy)
            && self.shown_popup().is_none();
        if enabled && quiet {
            let rects = self.rects_of(&self.ws);
            for (i, &(id, rect)) in rects.iter().enumerate() {
                // Anything drawn later, i.e. a floating pane, hides it.
                if rects[i + 1..].iter().any(|(_, r)| r.intersects(rect)) {
                    continue;
                }
                let Some(pane) = self.panes.get(&id) else {
                    continue;
                };
                let inner = pane_inner(rect);
                let top =
                    i64::try_from(pane.history_len() - pane.scroll_offset()).unwrap_or(i64::MAX);
                let placements = pane.graphics.lock_ok().placements.clone();
                for p in placements {
                    let row = i64::try_from(p.row).unwrap_or(i64::MAX) - top;
                    let fits = row >= 0
                        && row + i64::from(p.rows) <= i64::from(inner.height)
                        && p.col + p.cols <= inner.width;
                    if fits {
                        #[expect(
                            clippy::cast_possible_truncation,
                            clippy::cast_sign_loss,
                            reason = "fits: 0 <= row < inner.height"
                        )]
                        let at = (inner.x + p.col, inner.y + row as u16, p.cols, p.rows);
                        wanted.insert((p.image, p.id), at);
                    }
                }
            }
        }
        wanted
    }
}
