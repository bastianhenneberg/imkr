use std::collections::HashMap;

use crate::graphics::Placement;
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::protocol::Caps;

use super::{App, Client, Mode, Placements, pane_inner, placements};

/// What the panes' programs show as images, all of one moment.
#[derive(Default)]
pub(super) struct ImagesNow {
    /// The data that is new since the last look, for every client that
    /// shows images: see `Client::keep_images`.
    pub(super) fresh: Vec<u8>,
    /// All the data kept, if it was asked for.
    every: Vec<u8>,
    placements: HashMap<PaneId, Vec<Placement>>,
}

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

    /// The panes' images as they are now, with `every` for a client that
    /// needs all of them again.
    pub(super) fn images_now(&self, every: bool) -> ImagesNow {
        let mut now = ImagesNow::default();
        for (&id, pane) in &self.panes {
            // Locked once for all of it: the pane's reader takes images in
            // meanwhile, and one whose data came after its place, or twice,
            // would not be seen.
            let mut graphics = pane.graphics.lock_ok();
            if every {
                let sent = graphics.sent();
                sent.for_each(|c| now.every.extend_from_slice(c));
            }
            let fresh = graphics.outbox.drain(..);
            fresh.for_each(|c| now.fresh.extend_from_slice(&c));
            now.placements.insert(id, graphics.placements.clone());
        }
        now
    }

    /// What `client` needs for the images after a frame: the data it was
    /// not sent yet, or every image, and where they go in the shown window.
    pub(super) fn images_for(&self, client: &mut Client, now: &ImagesNow) -> Vec<u8> {
        let mut out = std::mem::take(&mut client.images);
        if std::mem::take(&mut client.resend_images) {
            // An image sent again loses its places, so they go first.
            let shown = std::mem::take(&mut client.shown_images);
            out.clear();
            placements(&mut out, &shown, &Placements::new());
            out.extend_from_slice(&now.every);
        }
        let wanted = self.image_places(now);
        placements(&mut out, &client.shown_images, &wanted);
        client.shown_images = wanted;
        out
    }

    /// Where the images of the shown window go, see `placements`. Images
    /// show only in panes nothing is drawn over.
    fn image_places(&self, now: &ImagesNow) -> Placements {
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
                for p in now.placements.get(&id).into_iter().flatten() {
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
