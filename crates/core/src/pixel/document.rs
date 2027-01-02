use std::collections::HashMap;
use std::sync::Arc;

use crate::engine::DocumentCore;
use crate::protocol::CanvasTransform;
use crate::raster::layer::PixelLayer;
use crate::raster::state_node::{RegionChange, StateNode};
use crate::raster::tile::TilePatch;

use crate::engine::history::PixelDelta;

/// Standalone document owner: the canonical `PixelLayer` per raster layer id
/// plus the document's authoritative history stream.
///
/// The raw layer map and the history engine stay inaccessible outside this
/// crate.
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
/// ```compile_fail,E0599
/// use photrez_core::pixel::Document;
/// fn main() {
///     let mut document = Document::new();
///     let _ = document.get_layer_mut("layer");
/// }
/// ```
pub struct Document {
    pub(crate) layers: HashMap<String, PixelLayer>,
    pub(crate) masks: HashMap<String, crate::raster::MaskLayer>,
    /// Single authoritative history cursor for this document. Pixel deltas are
    /// stored as `EntryPayload::Pixel` entries here, holding the same
    /// `Arc<StateNode>` allocations the layers re-anchor to.
    pub(crate) history: DocumentCore,
    /// A Background remap computed off the UI thread, consumed by the next
    /// canvas transform bake when its layer, layer epoch and size still match.
    prepared_canvas_transform: Option<(String, u64, Arc<StateNode>)>,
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
            masks: HashMap::new(),
            history: DocumentCore::new(),
            prepared_canvas_transform: None,
        }
    }

    /// Seed or replace the canonical buffer, which is how a failed commit
    /// recovers. A re-seed invalidates pixel history: cached before/after nodes
    /// would replay stale bytes.
    fn init_layer(&mut self, layer_id: &str, w: u32, h: u32, bytes: Vec<u8>) {
        self.layers
            .insert(layer_id.to_string(), PixelLayer::new(w, h, bytes));
        self.history.invalidate_layer(layer_id);
    }

    /// Drop the layer's pixel storage (layer removed).
    pub fn remove_layer(&mut self, layer_id: &str) {
        self.layers.remove(layer_id);
        self.masks.remove(layer_id);
    }

    /// Reclaim pixel layers no longer reachable from live metadata or retained history.
    pub(crate) fn gc_unreachable_layers(&mut self) {
        if !std::mem::take(&mut self.history.history_pruned) {
            return;
        }
        let mut reachable = std::collections::HashSet::with_capacity(self.history.layers.0.len());
        let mut reachable_masks = std::collections::HashSet::new();
        for layer in self.history.layers.iter() {
            reachable.insert(layer.id.as_str());
            if layer.mask.is_some() {
                reachable_masks.insert(layer.id.as_str());
            }
        }
        for entry in &self.history.entries {
            match &entry.payload {
                crate::engine::history::EntryPayload::Native {
                    before,
                    after,
                    pixel_deltas,
                    mask_deltas,
                    ..
                } => {
                    for layer in before.iter().chain(after.iter()) {
                        reachable.insert(layer.id.as_str());
                        if layer.mask.is_some() {
                            reachable_masks.insert(layer.id.as_str());
                        }
                    }
                    for delta in pixel_deltas {
                        reachable.insert(delta.layer_id.as_str());
                    }
                    for delta in mask_deltas {
                        reachable_masks.insert(delta.layer_id.as_str());
                    }
                }
                crate::engine::history::EntryPayload::Pixel { layer_id, .. } => {
                    reachable.insert(layer_id.as_str());
                }
                crate::engine::history::EntryPayload::MultiPixel { deltas } => {
                    for delta in deltas {
                        reachable.insert(delta.layer_id.as_str());
                    }
                }
                crate::engine::history::EntryPayload::Mask { layer_id, .. } => {
                    reachable_masks.insert(layer_id.as_str());
                }
            }
        }
        self.layers.retain(|id, _| reachable.contains(id.as_str()));
        self.masks
            .retain(|id, _| reachable_masks.contains(id.as_str()));
    }

    /// COW the change regions into the layer's canonical grid and return the
    /// `(before, after)` pair for a commit. Malformed patch geometry (zero w/h,
    /// OOB, or len != w*h*4) returns `None`, so the commit is skipped instead of
    /// tripping the grid's asserts.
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
        let layer = self.layers.get_mut(layer_id)?;
        Some(layer.cow_batch(&regions, epoch))
    }

    /// Apply one typed command and complete any parked pixel step: re-anchor the
    /// canon to the entry's state, bump the epoch and report tiles on
    /// `pixel_patches`. The host must upload them and not run its own pixel
    /// step, or one press undoes twice.
    fn validate_pixel_command(
        &self,
        command: &crate::wire::command::Command,
    ) -> Result<(), crate::protocol::ProtocolError> {
        use crate::document::content::LayerType;
        use crate::wire::command::Command;
        let err = |message: &str| crate::protocol::ProtocolError {
            code: "E_INVALID".to_string(),
            message: message.to_string(),
        };
        match command {
            Command::ApplyBasicAdjustment { id, pixels } => {
                let Some(pos) = self.history.layers.position_by_id(id) else {
                    return Ok(());
                };
                let Some(layer) = self.history.layers.get(pos) else {
                    return Ok(());
                };
                if layer.locked {
                    return Ok(());
                }
                let Some(adj) = &layer.basic_adjustment else {
                    return Ok(());
                };
                if adj.brightness == 0.0 && adj.contrast == 0.0 && adj.saturation == 0.0 {
                    return Ok(());
                }
                if !matches!(layer.layer_type, LayerType::Raster) {
                    return Err(err(
                        "applyBasicAdjustment requires a raster layer for a non-zero bake",
                    ));
                }
                let Some(px_in) = pixels else {
                    return Ok(());
                };
                if !px_in.width.is_finite()
                    || !px_in.height.is_finite()
                    || px_in.width < 1.0
                    || px_in.height < 1.0
                    || px_in.width.fract() != 0.0
                    || px_in.height.fract() != 0.0
                    || px_in.width > 16_384.0
                    || px_in.height > 16_384.0
                {
                    return Err(err(
                        "applyBasicAdjustment pixel dimensions must be integral within 1..=16384",
                    ));
                }
                let Some(existing) = self.layers.get(id) else {
                    return Err(err("applyBasicAdjustment target layer has no pixel buffer"));
                };
                let w = px_in.width as u32;
                let h = px_in.height as u32;
                if existing.width != w || existing.height != h {
                    return Err(err(
                        "applyBasicAdjustment pixel dimensions do not match the canonical buffer",
                    ));
                }
                Ok(())
            }
            Command::ApplyLayerMask { id, pixels } => {
                let Some(px_in) = pixels else {
                    return Ok(());
                };
                if !px_in.width.is_finite()
                    || !px_in.height.is_finite()
                    || px_in.width < 1.0
                    || px_in.height < 1.0
                    || px_in.width.fract() != 0.0
                    || px_in.height.fract() != 0.0
                    || px_in.width > 16_384.0
                    || px_in.height > 16_384.0
                {
                    return Err(err(
                        "applyLayerMask pixel dimensions must be integral within 1..=16384",
                    ));
                }
                let Some(existing) = self.layers.get(id) else {
                    return Err(err("applyLayerMask target layer has no pixel buffer"));
                };
                let w = px_in.width as u32;
                let h = px_in.height as u32;
                if existing.width != w || existing.height != h {
                    return Err(err(
                        "applyLayerMask pixel dimensions do not match the canonical buffer",
                    ));
                }
                let expected_len = (w as usize)
                    .checked_mul(h as usize)
                    .and_then(|n| n.checked_mul(4));
                if expected_len != Some(px_in.rgba.len()) {
                    return Err(err(
                        "applyLayerMask rgba length does not match the canonical buffer",
                    ));
                }
                Ok(())
            }
            Command::ApplyCrop {
                width,
                height,
                target_width,
                target_height,
                delete_cropped_pixels,
                fill_background,
                ..
            } if (*delete_cropped_pixels || fill_background.is_some())
                && *width > 0.0
                && *height > 0.0 =>
            {
                let final_w = target_width.unwrap_or(*width);
                let final_h = target_height.unwrap_or(*height);
                if final_w > 0.0
                    && final_h > 0.0
                    && final_w.is_finite()
                    && final_h.is_finite()
                    && final_w <= 16_384.0
                    && final_h <= 16_384.0
                    && (final_w.fract() != 0.0
                        || final_h.fract() != 0.0
                        || final_w < 1.0
                        || final_h < 1.0)
                {
                    let reason = if fill_background.is_some() {
                        "applyCrop with fill_background requires integral positive output dimensions"
                    } else {
                        "applyCrop with delete_cropped_pixels requires integral positive output dimensions"
                    };
                    return Err(err(reason));
                }
                Ok(())
            }
            Command::RasterizeLayer { id, pixels: None } => {
                if let Some(pos) = self.history.layers.position_by_id(id)
                    && let Some(layer) = self.history.layers.get(pos)
                    && matches!(layer.layer_type, LayerType::Shape | LayerType::Text)
                {
                    return Err(err(
                        "rasterizeLayer requires a rendered pixel buffer on a Document",
                    ));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn apply_command(
        &mut self,
        (command, expected_version): (
            crate::wire::command::Command,
            Option<crate::wire::command::DocumentVersion>,
        ),
    ) -> Result<crate::wire::command::CommandResult, crate::protocol::ProtocolError> {
        if let Some(expected) = expected_version
            && expected != self.history.version()
        {
            return Err(crate::protocol::ProtocolError {
                code: "E_VERSION_MISMATCH".to_string(),
                message: format!(
                    "expected version {expected}, current version is {}",
                    self.history.version()
                ),
            });
        }
        self.validate_pixel_command(&command)?;
        let mut result = self.history.apply((command, expected_version))?;
        if let Some(plan) = self.history.pending_crop_bake.take() {
            self.apply_crop_bake(plan);
        }
        let canvas_plans = std::mem::take(&mut self.history.pending_canvas_transform);
        if !canvas_plans.is_empty() {
            self.apply_canvas_transform_bake(canvas_plans);
        }
        if let Some(plan) = self.history.pending_adjustment_bake.take() {
            self.apply_adjustment_bake(plan);
        }
        if let Some(plan) = self.history.pending_rasterize.take() {
            self.apply_rasterize_pixels(plan);
        }
        let mask_ops = std::mem::take(&mut self.history.pending_mask_ops);
        if !mask_ops.is_empty() {
            self.apply_pending_mask_ops(mask_ops);
        }
        let pending_masks = std::mem::take(&mut self.history.pending_masks);
        for (layer_id, node) in pending_masks {
            match node {
                Some(state) => {
                    if let Some(mask) = self.masks.get_mut(&layer_id) {
                        mask.set_current(state);
                        mask.bump_epoch();
                    } else {
                        self.masks
                            .insert(layer_id, crate::raster::MaskLayer::from_state(state));
                    }
                }
                None => {
                    self.masks.remove(&layer_id);
                }
            }
        }
        let pending = std::mem::take(&mut self.history.pending_pixels);
        let mut handoffs = Vec::with_capacity(pending.len());
        for (layer_id, tiles, node) in pending {
            let epoch = self.write_restored_tiles(&layer_id, &node);
            handoffs.push(crate::wire::command::PixelPatchHandoff {
                layer_id,
                tiles,
                epoch,
                version: self.history.version(),
            });
        }
        if !handoffs.is_empty() {
            result.pixel_patches = Some(handoffs);
        }
        self.gc_unreachable_layers();
        Ok(result)
    }

    /// Fold the two newest native history entries into one undo step.
    pub fn coalesce_last_native_entry(&mut self) -> bool {
        let merged = self.history.coalesce_last_native_entry();
        if merged {
            self.gc_unreachable_layers();
        }
        merged
    }

    /// Materialize the host bitmap as the layer's buffer. No pixel-history
    /// entry: the metadata entry is the undo unit.
    fn apply_rasterize_pixels(&mut self, plan: crate::engine::rasterize_bake::RasterizePlan) {
        self.init_layer(&plan.layer_id, plan.width, plan.height, plan.rgba);
    }

    /// COW the baked bytes and fold the before/after pair into `pixel_deltas`,
    /// so undo restores the pixels too.
    fn apply_adjustment_bake(&mut self, plan: crate::engine::adjustment_bake::ApplyAdjustmentPlan) {
        let Some(entry_index) = self
            .history
            .entries
            .iter()
            .position(|entry| entry.seq == plan.entry_seq)
        else {
            return;
        };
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
            px.bump_epoch();
        }
        if let Some(px) = self.layers.get(&plan.layer_id) {
            px.grid().prewarm_mips();
        }
        self.history.attach_pixel_deltas(
            entry_index,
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
        // The entry is addressed by seq: trimming may have shifted its index.
        let Some(entry_index) = self
            .history
            .entries
            .iter()
            .position(|entry| entry.seq == plan.entry_seq)
        else {
            return;
        };
        let mut deltas = Vec::new();
        let doc_w = plan.doc_width.round().max(1.0) as u32;
        let doc_h = plan.doc_height.round().max(1.0) as u32;
        if let Some(fill) = &plan.fill {
            if fill.create_background {
                let bytes = crate::engine::crop_bake::composite_layer_over_fill(
                    &crate::engine::crop_bake::CropCompositeInput {
                        source: &[],
                        width: fill.width,
                        height: fill.height,
                        placement: &fill.placement,
                        doc_width: doc_w,
                        doc_height: doc_h,
                        fill: fill.color,
                        opacity: fill.opacity,
                        adjustment: fill.basic_adjustment.as_ref(),
                    },
                );
                self.init_layer(&fill.layer_id, doc_w, doc_h, bytes);
                if let Some(px) = self.layers.get(&fill.layer_id) {
                    px.grid().prewarm_mips();
                }
            } else {
                let before = self
                    .layers
                    .get(&fill.layer_id)
                    .map(|layer| layer.current_state());
                let source = self
                    .layers
                    .get(&fill.layer_id)
                    .map(|layer| layer.to_row_major());
                if let (Some(before), Some(source)) = (before, source) {
                    let bytes = crate::engine::crop_bake::composite_layer_over_fill(
                        &crate::engine::crop_bake::CropCompositeInput {
                            source: &source,
                            width: fill.width,
                            height: fill.height,
                            placement: &fill.placement,
                            doc_width: doc_w,
                            doc_height: doc_h,
                            fill: fill.color,
                            opacity: fill.opacity,
                            adjustment: fill.basic_adjustment.as_ref(),
                        },
                    );
                    if let Some(layer) = self.layers.get_mut(&fill.layer_id) {
                        let grid = crate::raster::state_node::TileGrid::from_row_major(
                            doc_w, doc_h, &bytes,
                        );
                        let after = Arc::new(StateNode::new(grid, layer.epoch()));
                        layer.set_current(after.clone());
                        layer.bump_epoch();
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
            let (w, h) = (px.width, px.height);
            if w == 0 || h == 0 {
                continue;
            }
            let before = px.current_state();
            let source = px.to_row_major();
            let bytes = crate::engine::crop_bake::bake_layer_to_document(
                &source,
                w,
                h,
                &layer.placement,
                doc_w,
                doc_h,
                layer.basic_adjustment.as_ref(),
            );
            if let Some(px) = self.layers.get_mut(&layer.layer_id) {
                let grid =
                    crate::raster::state_node::TileGrid::from_row_major(doc_w, doc_h, &bytes);
                let after = Arc::new(StateNode::new(grid, px.epoch()));
                px.set_current(after.clone());
                px.bump_epoch();
                deltas.push(PixelDelta {
                    layer_id: layer.layer_id.clone(),
                    before,
                    after,
                });
            }
        }
        if !deltas.is_empty() {
            for delta in &deltas {
                if let Some(px) = self.layers.get(&delta.layer_id) {
                    px.grid().prewarm_mips();
                }
            }
            self.history.attach_pixel_deltas(entry_index, deltas);
        }
    }

    /// Pixel half of a canvas rotate/flip: remap every matched Background and record undo deltas.
    fn apply_canvas_transform_bake(
        &mut self,
        plans: Vec<crate::engine::canvas_transform::CanvasTransformPlan>,
    ) {
        let Some(first_seq) = plans.first().map(|plan| plan.entry_seq) else {
            return;
        };
        // The entry is addressed by seq: trimming may have shifted its index.
        let Some(entry_index) = self
            .history
            .entries
            .iter()
            .position(|entry| entry.seq == first_seq)
        else {
            return;
        };
        let mut deltas = Vec::with_capacity(plans.len());
        for plan in plans {
            let Some(px) = self.layers.get(&plan.layer_id) else {
                continue;
            };
            let (width, height, epoch) = (px.width, px.height, px.epoch());
            if width == 0 || height == 0 {
                continue;
            }
            let before = px.current_state();
            let (expected_width, expected_height) = match plan.op {
                CanvasTransform::Rotate90Cw | CanvasTransform::Rotate90Ccw => (height, width),
                _ => (width, height),
            };
            // A host may have remapped this exact state in the background already.
            let prepared =
                self.prepared_canvas_transform
                    .take_if(|(layer_id, layer_epoch, after)| {
                        layer_id == &plan.layer_id
                            && *layer_epoch == epoch
                            && after.grid.width() == expected_width
                            && after.grid.height() == expected_height
                    });
            let after = match prepared {
                Some((_, _, after)) => after,
                None => {
                    let source = before.to_row_major();
                    let (new_width, new_height, remapped) =
                        crate::engine::canvas_transform::remap_pixels(
                            &source, width, height, plan.op,
                        );
                    let grid = crate::raster::state_node::TileGrid::from_row_major(
                        new_width, new_height, &remapped,
                    );
                    Arc::new(StateNode::new(grid, epoch))
                }
            };
            if let Some(layer) = self.layers.get_mut(&plan.layer_id) {
                layer.set_current(after.clone());
                layer.bump_epoch();
            }
            if let Some(px) = self.layers.get(&plan.layer_id) {
                px.grid().prewarm_mips();
            }
            deltas.push(PixelDelta {
                layer_id: plan.layer_id,
                before,
                after,
            });
        }
        // Drop any unmatched prepared remap so it never lingers for a later command.
        self.prepared_canvas_transform = None;
        if !deltas.is_empty() {
            self.history.attach_pixel_deltas(entry_index, deltas);
        }
    }

    /// Remap one immutable Background state for a canvas rotate/flip, off the
    /// UI thread. The result is installed with [`Self::install_canvas_transform`].
    pub fn remap_canvas_state(before: &StateNode, op: CanvasTransform) -> Option<Arc<StateNode>> {
        let (width, height) = (before.grid.width(), before.grid.height());
        if width == 0 || height == 0 {
            return None;
        }
        let source = before.to_row_major();
        let (new_width, new_height, remapped) =
            crate::engine::canvas_transform::remap_pixels(&source, width, height, op);
        let grid =
            crate::raster::state_node::TileGrid::from_row_major(new_width, new_height, &remapped);
        grid.prewarm_mips();
        Some(Arc::new(StateNode::new(grid, before.epoch)))
    }

    /// Hand a background remap to the next canvas transform bake.
    pub fn install_canvas_transform(
        &mut self,
        layer_id: &str,
        layer_epoch: u64,
        after: Arc<StateNode>,
    ) {
        self.prepared_canvas_transform = Some((layer_id.to_string(), layer_epoch, after));
    }

    fn apply_pending_mask_ops(&mut self, ops: Vec<crate::engine::mask::PendingMaskOp>) {
        use crate::engine::history::MaskDelta;
        use crate::engine::mask::PendingMaskOp;
        use crate::raster::mask::MaskStateNode;

        for op in ops {
            match op {
                PendingMaskOp::Create {
                    entry_seq,
                    layer_id,
                    width,
                    height,
                    default_value,
                } => {
                    let mask = crate::raster::MaskLayer::new(width, height, default_value);
                    let after = mask.current_state();
                    self.masks.insert(layer_id.clone(), mask);
                    if let Some(entry_index) = self
                        .history
                        .entries
                        .iter()
                        .position(|entry| entry.seq == entry_seq)
                    {
                        self.history.attach_mask_deltas(
                            entry_index,
                            vec![MaskDelta {
                                layer_id,
                                before: None,
                                after: Some(after),
                            }],
                        );
                    }
                }
                PendingMaskOp::Remove {
                    entry_seq,
                    layer_id,
                } => {
                    let before = self
                        .masks
                        .remove(&layer_id)
                        .map(|mask| mask.current_state());
                    if let Some(entry_index) = self
                        .history
                        .entries
                        .iter()
                        .position(|entry| entry.seq == entry_seq)
                    {
                        self.history.attach_mask_deltas(
                            entry_index,
                            vec![MaskDelta {
                                layer_id,
                                before,
                                after: None,
                            }],
                        );
                    }
                }
                PendingMaskOp::Clone {
                    entry_seq,
                    src_id,
                    dst_id,
                } => {
                    let Some(state) = self.masks.get(&src_id).map(|m| m.current_state()) else {
                        continue;
                    };
                    self.masks.insert(
                        dst_id.clone(),
                        crate::raster::MaskLayer::from_state(state.clone()),
                    );
                    if let Some(entry_index) = self
                        .history
                        .entries
                        .iter()
                        .position(|entry| entry.seq == entry_seq)
                    {
                        self.history.attach_mask_deltas(
                            entry_index,
                            vec![MaskDelta {
                                layer_id: dst_id,
                                before: None,
                                after: Some(state),
                            }],
                        );
                    }
                }
                PendingMaskOp::ApplyToRaster {
                    entry_seq,
                    layer_id,
                    mask_meta,
                    layer_transform,
                    pixels,
                } => {
                    let before_mask = self
                        .masks
                        .remove(&layer_id)
                        .map(|mask| mask.current_state());
                    let Some(entry_index) = self
                        .history
                        .entries
                        .iter()
                        .position(|entry| entry.seq == entry_seq)
                    else {
                        continue;
                    };
                    self.history.attach_mask_deltas(
                        entry_index,
                        vec![MaskDelta {
                            layer_id: layer_id.clone(),
                            before: before_mask.clone(),
                            after: None,
                        }],
                    );
                    let Some((w, h, epoch)) = self
                        .layers
                        .get(&layer_id)
                        .map(|px| (px.width, px.height, px.epoch()))
                    else {
                        continue;
                    };
                    if w == 0 || h == 0 {
                        continue;
                    }
                    let baked_rgba = match pixels {
                        Some(px_in) => {
                            if px_in.rgba.len() != w as usize * h as usize * 4 {
                                continue;
                            }
                            px_in.rgba
                        }
                        None => {
                            let Some(px) = self.layers.get(&layer_id) else {
                                continue;
                            };
                            let mut rgba = px.to_row_major();
                            if mask_meta.enabled {
                                let grid = before_mask.as_ref().map(|m| &m.grid);
                                bake_mask_into_raster(
                                    &mut rgba,
                                    w,
                                    h,
                                    &layer_transform,
                                    &mask_meta,
                                    grid,
                                );
                            }
                            rgba
                        }
                    };
                    let patch = TilePatch {
                        x: 0,
                        y: 0,
                        w: w as usize,
                        h: h as usize,
                        data: baked_rgba,
                    };
                    if let Some((before, after)) =
                        self.cow_tiles(&layer_id, std::slice::from_ref(&patch), epoch)
                    {
                        if let Some(px) = self.layers.get_mut(&layer_id) {
                            px.bump_epoch();
                        }
                        if let Some(px) = self.layers.get(&layer_id) {
                            px.grid().prewarm_mips();
                        }
                        if let Some(pixel_entry_index) = self
                            .history
                            .entries
                            .iter()
                            .position(|entry| entry.seq == entry_seq)
                        {
                            self.history.attach_pixel_deltas(
                                pixel_entry_index,
                                vec![PixelDelta {
                                    layer_id,
                                    before,
                                    after,
                                }],
                            );
                        }
                    }
                }
                PendingMaskOp::Crop {
                    entry_seq,
                    layer_id,
                    crop_x,
                    crop_y,
                    width,
                    height,
                } => {
                    let Some(mask) = self.masks.get_mut(&layer_id) else {
                        continue;
                    };
                    let before = mask.current_state();
                    let next_grid = before.grid.crop(crop_x, crop_y, width, height);
                    let after = Arc::new(MaskStateNode::new(next_grid, mask.epoch() + 1));
                    mask.set_current(after.clone());
                    mask.bump_epoch();
                    if let Some(entry_index) = self
                        .history
                        .entries
                        .iter()
                        .position(|entry| entry.seq == entry_seq)
                    {
                        self.history.attach_mask_deltas(
                            entry_index,
                            vec![MaskDelta {
                                layer_id,
                                before: Some(before),
                                after: Some(after),
                            }],
                        );
                    }
                }
                PendingMaskOp::RemapCanvas {
                    entry_seq,
                    layer_id,
                    op,
                } => {
                    let Some(mask) = self.masks.get_mut(&layer_id) else {
                        continue;
                    };
                    let before = mask.current_state();
                    let next_grid = match op {
                        CanvasTransform::Rotate90Cw => before.grid.remap_90_cw(),
                        CanvasTransform::Rotate90Ccw => before.grid.remap_90_ccw(),
                        CanvasTransform::Rotate180 => before.grid.remap_180(),
                        CanvasTransform::FlipHorizontal => before.grid.flip_horizontal(),
                        CanvasTransform::FlipVertical => before.grid.flip_vertical(),
                    };
                    let after = Arc::new(MaskStateNode::new(next_grid, mask.epoch() + 1));
                    mask.set_current(after.clone());
                    mask.bump_epoch();
                    if let Some(entry_index) = self
                        .history
                        .entries
                        .iter()
                        .position(|entry| entry.seq == entry_seq)
                    {
                        self.history.attach_mask_deltas(
                            entry_index,
                            vec![MaskDelta {
                                layer_id,
                                before: Some(before),
                                after: Some(after),
                            }],
                        );
                    }
                }
            }
        }
    }

    /// Re-anchor the layer to a replayed state and bump its epoch. A layer with
    /// no buffer reports epoch 0; the cursor move stays authoritative.
    fn write_restored_tiles(&mut self, layer_id: &str, node: &Arc<StateNode>) -> u64 {
        let Some(layer) = self.layers.get_mut(layer_id) else {
            return 0;
        };
        // `set_current` also re-seats a baked Background whose bitmap size
        // changed, and it keeps the epoch counter monotonic for derived caches.
        layer.set_current(node.clone());
        layer.bump_epoch()
    }
}

fn bake_mask_into_raster(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    layer_transform: &crate::document::content::Transform2D,
    mask_meta: &crate::document::content::LayerMaskMeta,
    grid: Option<&crate::raster::mask::MaskGrid>,
) {
    let lw = f64::from(width);
    let lh = f64::from(height);
    let l_sx = layer_transform.scale_x * if layer_transform.flip_h { -1.0 } else { 1.0 };
    let l_sy = layer_transform.scale_y * if layer_transform.flip_v { -1.0 } else { 1.0 };
    let l_cx = layer_transform.x + (lw * layer_transform.scale_x.abs()) / 2.0;
    let l_cy = layer_transform.y + (lh * layer_transform.scale_y.abs()) / 2.0;
    let (l_sin, l_cos) = layer_transform.rotation.to_radians().sin_cos();
    let uniform = grid.is_none_or(crate::raster::mask::MaskGrid::is_uniform);

    for y in 0..height {
        for x in 0..width {
            let lx = (f64::from(x) + 0.5 - lw / 2.0) * l_sx;
            let ly = (f64::from(y) + 0.5 - lh / 2.0) * l_sy;
            let doc_x = l_cx + lx * l_cos - ly * l_sin;
            let doc_y = l_cy + lx * l_sin + ly * l_cos;
            let mask_val = crate::render::compositor::sample_mask_at_doc_point(
                mask_meta, grid, uniform, doc_x, doc_y,
            );
            let idx = (y as usize * width as usize + x as usize) * 4 + 3;
            if let Some(alpha) = rgba.get_mut(idx) {
                let prod = u32::from(*alpha) * u32::from(mask_val);
                *alpha = ((prod + 128 + ((prod + 128) >> 8)) >> 8) as u8;
            }
        }
    }
}

mod access;
mod history;
mod pixels;

pub use pixels::{CommitPhases, LayerRegionWrite};

#[cfg(test)]
mod tests;
