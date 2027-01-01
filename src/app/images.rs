use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use crate::graphics::{PaneGraphics, Placement, Transmission};
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::protocol::Caps;

use super::{App, Mode, Placements, pane_inner};

/// What the panes' programs show as images, all of one moment.
#[derive(Default)]
pub(super) struct ImagesNow {
    /// The images that are new since the last look, for every client that
    /// shows images: see `ImageFeed::take_in`.
    pub(super) fresh: Vec<Arc<Transmission>>,
    /// The images kept for clients that have none of them.
    pub(super) kept: Vec<Arc<Transmission>>,
    /// Every image a program can still show, the others are gone. Only if
    /// some may have gone since the last look.
    pub(super) known: Option<HashSet<u32>>,
    placements: HashMap<PaneId, Vec<Placement>>,
}

impl ImagesNow {
    /// Takes in the images of one pane, but for where they are. Whether
    /// some of it may be gone.
    pub(super) fn add(&mut self, graphics: &mut PaneGraphics) -> bool {
        self.fresh.append(&mut graphics.fresh);
        self.kept.extend(graphics.kept.iter().cloned());
        std::mem::take(&mut graphics.dropped)
    }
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
                let _ = pane.write_aside(&reply);
            }
        }
    }

    /// The panes' images as they are now.
    pub(super) fn images_now(&mut self) -> ImagesNow {
        let mut now = ImagesNow::default();
        let panes: BTreeSet<PaneId> = self.panes.keys().copied().collect();
        let before = std::mem::replace(&mut self.looked_at, panes);
        let mut dropped = !before.is_subset(&self.looked_at);
        for (&id, pane) in &self.panes {
            // Locked once for all of it: the pane's reader takes images in
            // meanwhile, and one whose data came after its place, or twice,
            // would not be seen.
            let mut graphics = pane.graphics.lock_ok();
            dropped |= now.add(&mut graphics);
            now.placements.insert(id, graphics.placements.clone());
        }
        if dropped {
            // What comes or goes meanwhile is seen with the next look.
            let panes = self.panes.values();
            now.known = Some(panes.flat_map(|p| p.graphics.lock_ok().known()).collect());
        }
        now
    }

    /// Where the images of the shown window go. Images show only in panes
    /// nothing is drawn over.
    pub(super) fn image_places(&self, now: &ImagesNow) -> Placements {
        let mut wanted = Placements::new();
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
                        && u32::from(p.col) + u32::from(p.cols) <= u32::from(inner.width);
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
