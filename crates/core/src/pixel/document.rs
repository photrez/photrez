use std::collections::HashMap;
use std::sync::Arc;

use crate::engine::DocumentCore;
use crate::raster::layer::PixelLayer;
use crate::raster::state_node::{LayerState, RegionChange, StateNode};
use crate::raster::tile::TilePatch;

use crate::engine::history::PixelDelta;

/// Standalone document owner: one `PixelLayer` per raster layer id plus the
/// document's authoritative history stream.
///
/// The raw layer map, the history engine and the per-layer state canon stay
/// inaccessible outside this crate.
///
/// ```compile_fail,E0616
/// use photrez_core::pixel::Document;
/// fn main() {
///     let document = Document::new();
///     let _ = document.layers;
/// }
/// ```
///
/// ```compile_fail,E0616
/// use photrez_core::pixel::Document;
/// fn main() {
///     let document = Document::new();
///     let _ = document.history;
/// }
/// ```
///
/// ```compile_fail,E0616
/// use photrez_core::pixel::Document;
/// fn main() {
///     let document = Document::new();
///     let _ = document.state_nodes;
/// }
/// ```
///
/// ```compile_fail,E0599
/// use photrez_core::pixel::Document;
/// fn main() {
///     let mut document = Document::new();
///     let _ = document.get_layer_mut("layer");
/// }
/// ```
pub struct Document {
    pub(crate) layers: HashMap<String, PixelLayer>,
    /// Single authoritative history cursor for this document. Pixel deltas are
    /// stored as `EntryPayload::Pixel` entries here.
    pub(crate) history: DocumentCore,
    /// Per-layer immutable `StateNode` COW seam, kept in sync with `PixelLayer`
    /// and re-anchored on undo/redo.
    pub(crate) state_nodes: HashMap<String, LayerState>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        Self {
            layers: HashMap::new(),
            history: DocumentCore::new(),
            state_nodes: HashMap::new(),
        }
    }

    /// Seed or replace the canonical buffer, which is how a failed commit
    /// recovers. A re-seed invalidates the StateNode canon and pixel history:
    /// cached before/after nodes would replay stale bytes.
    fn init_layer(&mut self, layer_id: &str, w: u32, h: u32, bytes: Vec<u8>) {
        self.layers
            .insert(layer_id.to_string(), PixelLayer::new(w, h, bytes));
        self.state_nodes.remove(layer_id);
        self.history.invalidate_layer(layer_id);
    }

    /// Drop the layer's pixel storage (layer removed).
    pub fn remove_layer(&mut self, layer_id: &str) {
        self.layers.remove(layer_id);
        self.state_nodes.remove(layer_id);
    }

    /// Resize: recreate the buffer and invalidate the StateNode canon and pixel
    /// history, since replaying a stale-dim node onto it is a real crash repro.
    pub fn resize_layer(
        &mut self,
        layer_id: &str,
        w: u32,
        h: u32,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        access::validate_layer_pixels(w, h, bytes.len())?;
        self.layers
            .insert(layer_id.to_string(), PixelLayer::new(w, h, bytes));
        self.state_nodes.remove(layer_id);
        self.history.invalidate_layer(layer_id);
        Ok(())
    }

    /// Get-or-create the per-layer canon, seeded lazily from `PixelLayer` (the
    /// only full ingest). `None` when the layer has no pixel storage.
    pub(crate) fn layer_state(&mut self, layer_id: &str) -> Option<&mut LayerState> {
        // Dims snapshot for the desync cross-check below.
        let (lw, lh) = {
            let layer = self.layers.get(layer_id)?;
            (layer.width, layer.height)
        };
        if !self.state_nodes.contains_key(layer_id) {
            let layer = self.layers.get(layer_id)?;
            let ls = LayerState::new(layer.width, layer.height, &layer.pixels, layer.epoch());
            self.state_nodes.insert(layer_id.to_string(), ls);
        }
        let ls = self.state_nodes.get_mut(layer_id)?;
        // Desync cross-check (I1/I9): the per-layer canon must track the live
        // PixelLayer dims; a stale-dim canon would panic on replay.
        let cur = ls.current_state();
        debug_assert_eq!(cur.meta.width, lw, "StateNode canon width != PixelLayer");
        debug_assert_eq!(cur.meta.height, lh, "StateNode canon height != PixelLayer");
        Some(ls)
    }

    /// COW the change regions into the current state and return the
    /// `(before, after)` pair for a commit. Malformed patch geometry (zero w/h,
    /// OOB, or len != w*h*4) returns `None`, so the commit is skipped instead of
    /// tripping `cow_batch`'s asserts.
    fn cow_tiles(
        &mut self,
        layer_id: &str,
        after: &[TilePatch],
        epoch: u64,
    ) -> Option<(Arc<StateNode>, Arc<StateNode>)> {
        let (lw, lh) = {
            let layer = self.layers.get(layer_id)?;
            (layer.width, layer.height)
        };
        // Validate before COW. Any invalid patch -> None (graceful skip).
        for t in after {
            if t.w == 0 || t.h == 0 {
                return None;
            }
            if (t.w as u64).wrapping_mul(t.h as u64).wrapping_mul(4) != t.data.len() as u64 {
                return None;
            }
            if t.x < 0 || t.y < 0 {
                return None;
            }
            if (t.x as u64) + (t.w as u64) > lw as u64 || (t.y as u64) + (t.h as u64) > lh as u64 {
                return None;
            }
        }
        let ls = self.layer_state(layer_id)?;
        let regions: Vec<RegionChange> = after
            .iter()
            .map(|t| {
                RegionChange::new(
                    t.x as u32,
                    t.y as u32,
                    t.w as u32,
                    t.h as u32,
                    t.data.clone(),
                )
            })
            .collect();
        Some(ls.cow_batch(&regions, epoch))
    }

    /// Apply one typed command and complete any parked pixel step: replay
    /// tiles, re-anchor the canon, bump the epoch and report tiles on
    /// `pixel_patches`. The host must upload them and not run its own pixel
    /// step, or one press undoes twice.
    pub fn apply_command(
        &mut self,
        (command, expected_version): (
            crate::wire::command::Command,
            Option<crate::wire::command::DocumentVersion>,
        ),
    ) -> Result<crate::wire::command::CommandResult, crate::protocol::ProtocolError> {
        let mut result = self.history.apply((command, expected_version))?;
        if let Some(plan) = self.history.pending_crop_bake.take() {
            self.apply_crop_bake(plan);
        }
        if let Some(plan) = self.history.pending_adjustment_bake.take() {
            self.apply_adjustment_bake(plan);
        }
        if let Some(plan) = self.history.pending_rasterize.take() {
            self.apply_rasterize_pixels(plan);
        }
        let pending = std::mem::take(&mut self.history.pending_pixels);
        if pending.is_empty() {
            return Ok(result);
        }
        let mut handoffs = Vec::with_capacity(pending.len());
        for (layer_id, tiles, node) in pending {
            let epoch = self.write_restored_tiles(&layer_id, &tiles, &node);
            if let Some(ls) = self.state_nodes.get_mut(&layer_id) {
                ls.set_current(node);
            }
            handoffs.push(crate::wire::command::PixelPatchHandoff {
                layer_id,
                tiles,
                epoch,
                version: self.history.version(),
            });
        }
        result.pixel_patches = Some(handoffs);
        Ok(result)
    }

    /// Materialize the host bitmap as the layer's buffer. No pixel-history
    /// entry: the metadata entry is the undo unit.
    fn apply_rasterize_pixels(&mut self, plan: crate::engine::rasterize_bake::RasterizePlan) {
        self.init_layer(&plan.layer_id, plan.width, plan.height, plan.rgba);
    }

    /// Write the baked bytes and fold the before/after pair into
    /// `pixel_deltas`, so undo restores the pixels too.
    fn apply_adjustment_bake(&mut self, plan: crate::engine::adjustment_bake::ApplyAdjustmentPlan) {
        let Some((w, h, epoch)) = self
            .layers
            .get(&plan.layer_id)
            .map(|px| (px.width, px.height, px.epoch()))
        else {
            return;
        };
        if w == 0
            || h == 0
            || w != plan.width
            || h != plan.height
            || plan.rgba.len() != w as usize * h as usize * 4
        {
            // Refuse an inconsistent bake rather than corrupt the canon.
            return;
        }
        let patch = TilePatch {
            x: 0,
            y: 0,
            w: w as usize,
            h: h as usize,
            data: plan.rgba,
        };
        let Some((before, after)) =
            self.cow_tiles(&plan.layer_id, std::slice::from_ref(&patch), epoch)
        else {
            return;
        };
        if let Some(px) = self.layers.get_mut(&plan.layer_id) {
            px.write_tile(&patch);
            px.bump_epoch();
        }
        self.history.attach_pixel_deltas(
            plan.entry_index,
            vec![PixelDelta {
                layer_id: plan.layer_id.clone(),
                before,
                after,
            }],
        );
    }

    /// Pixel half of a destructive crop: discard outside pixels and fold the
    /// before/after states into the crop's entry. One command, one history step.
    fn apply_crop_bake(&mut self, plan: crate::engine::crop_bake::CropBakePlan) {
        let mut deltas = Vec::new();
        if let Some(fill) = &plan.fill {
            // Bake the colour under the Background, then draw the cropped
            // Background over it at document size.
            let doc_w = plan.doc_width.max(0.0) as u32;
            let doc_h = plan.doc_height.max(0.0) as u32;
            if fill.create_background {
                let bytes = crate::engine::crop_bake::composite_layer_over_fill(
                    &[],
                    fill.width,
                    fill.height,
                    &fill.placement,
                    doc_w,
                    doc_h,
                    fill.color,
                );
                self.init_layer(&fill.layer_id, doc_w, doc_h, bytes);
            } else {
                let before = self
                    .layer_state(&fill.layer_id)
                    .map(|ls| ls.current_state().clone());
                let source = self.layers.get(&fill.layer_id).map(|px| px.pixels.clone());
                if let (Some(before), Some(source)) = (before, source) {
                    let bytes = crate::engine::crop_bake::composite_layer_over_fill(
                        &source,
                        fill.width,
                        fill.height,
                        &fill.placement,
                        doc_w,
                        doc_h,
                        fill.color,
                    );
                    self.state_nodes.remove(&fill.layer_id);
                    if let Some(layer) = self.layers.get_mut(&fill.layer_id) {
                        layer.width = doc_w;
                        layer.height = doc_h;
                        layer.pixels = bytes;
                        layer.bump_epoch();
                    }
                    if let Some(ls) = self.layer_state(&fill.layer_id) {
                        let after = ls.current_state().clone();
                        deltas.push(PixelDelta {
                            layer_id: fill.layer_id.clone(),
                            before,
                            after,
                        });
                    }
                }
            }
        }
        for layer in &plan.layers {
            let Some(px) = self.layers.get(&layer.layer_id) else {
                continue;
            };
            let (w, h, epoch) = (px.width, px.height, px.epoch());
            if w == 0 || h == 0 {
                continue;
            }
            let mut bytes = px.pixels.clone();
            let discarded = crate::engine::crop_bake::discard_outside_document(
                &mut bytes,
                w,
                h,
                &layer.placement,
                plan.doc_width,
                plan.doc_height,
            );
            if discarded == 0 {
                continue;
            }
            let patch = TilePatch {
                x: 0,
                y: 0,
                w: w as usize,
                h: h as usize,
                data: bytes,
            };
            let Some((before, after)) =
                self.cow_tiles(&layer.layer_id, std::slice::from_ref(&patch), epoch)
            else {
                continue;
            };
            if let Some(px) = self.layers.get_mut(&layer.layer_id) {
                px.write_tile(&patch);
                px.bump_epoch();
            }
            deltas.push(PixelDelta {
                layer_id: layer.layer_id.clone(),
                before,
                after,
            });
        }
        if !deltas.is_empty() {
            self.history.attach_pixel_deltas(plan.entry_index, deltas);
        }
    }

    /// Write replayed tiles into the canonical buffer and bump its epoch. A
    /// layer with no buffer reports epoch 0; the cursor move stays authoritative.
    fn write_restored_tiles(
        &mut self,
        layer_id: &str,
        tiles: &[TilePatch],
        node: &Arc<StateNode>,
    ) -> u64 {
        let (node_w, node_h) = (node.meta.width, node.meta.height);
        let needs_resize = self
            .layers
            .get(layer_id)
            .is_some_and(|layer| layer.width != node_w || layer.height != node_h);
        if needs_resize {
            // A baked Background may change bitmap size; tiles are meaningless
            // across sizes, so replay the whole state and re-seed the canon.
            let bytes = node.to_row_major();
            self.state_nodes.remove(layer_id);
            let epoch = match self.layers.get_mut(layer_id) {
                Some(layer) => {
                    *layer = PixelLayer::new(node_w, node_h, bytes);
                    layer.bump_epoch()
                }
                None => 0,
            };
            if self.layer_state(layer_id).is_some()
                && let Some(ls) = self.state_nodes.get_mut(layer_id)
            {
                ls.set_current(node.clone());
            }
            return epoch;
        }
        match self.layers.get_mut(layer_id) {
            Some(layer) => {
                for t in tiles {
                    layer.write_tile(t);
                }
                layer.bump_epoch()
            }
            None => 0,
        }
    }
}

mod access;
mod history;
mod pixels;

pub use pixels::CommitPhases;

#[cfg(test)]
mod tests;
