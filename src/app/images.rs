use std::collections::HashMap;

use crate::locks::Recover;
use crate::protocol::Caps;

use super::{App, Client, Mode, Placements, pane_inner, placements};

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

    /// The image data the panes have new since the last call, for every
    /// client that shows images: see `Client::keep_images`.
    pub(super) fn new_images(&self) -> Vec<u8> {
        let panes = self.panes.values();
        panes
            .flat_map(|pane| std::mem::take(&mut pane.graphics.lock_ok().outbox))
            .flatten()
            .collect()
    }

    /// What `client` needs for the images after a frame: the data it was
    /// not sent yet, or every image, and where they go in the shown window.
    pub(super) fn images_for(&self, client: &mut Client) -> Vec<u8> {
        let mut out = std::mem::take(&mut client.images);
        if std::mem::take(&mut client.resend_images) {
            // An image sent again loses its places, so they go first.
            let shown = std::mem::take(&mut client.shown_images);
            out.clear();
            placements(&mut out, &shown, &Placements::new());
            for pane in self.panes.values() {
                out.extend(pane.graphics.lock_ok().sent().flatten());
            }
        }
        let wanted = self.image_places();
        placements(&mut out, &client.shown_images, &wanted);
        client.shown_images = wanted;
        out
    }

    /// Where the images of the shown window go, see `placements`. Images
    /// show only in panes nothing is drawn over.
    fn image_places(&self) -> Placements {
        let mut wanted: Placements = HashMap::new();
        // Nothing may be drawn over them, a popup included.
        let quiet = matches!(self.mode, Mode::Normal | Mode::Repeat(..) | Mode::Copy)
            && self.shown_popup().is_none();
        if quiet {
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
