// Structural arms (duplicate / merge / flatten / rasterize / adjustment bake)
// mutate the single authoritative layer set in place under one history entry.
use super::*;
use crate::document::content::{BlendMode, LayerType, Transform2D};
use crate::engine::duplicate_name::next_duplicate_name;

/// Build an E_INVALID-style ProtocolError (mirrors the other arms' reject shape).
fn e_invalid(msg: &str) -> ProtocolError {
    ProtocolError {
        code: "E_INVALID".to_string(),
        message: msg.to_string(),
    }
}

/// Document dims, or E_INVALID when none is seeded.
fn canonical_dims(engine: &DocumentCore) -> Result<(f64, f64), ProtocolError> {
    engine.doc_size.ok_or_else(|| {
        e_invalid(
            "structural merge/flatten requires a seeded document (host must seed before merge/flatten)",
        )
    })
}

/// Resolve optional tight merge bounds, or fall back to canonical canvas dims at (0, 0).
fn resolve_merge_bounds(
    engine: &DocumentCore,
    bounds: Option<crate::wire::command::MergeBounds>,
) -> Result<(f64, f64, f64, f64), ProtocolError> {
    let (canonical_width, canonical_height) = canonical_dims(engine)?;
    let Some(bounds) = bounds else {
        return Ok((0.0, 0.0, canonical_width, canonical_height));
    };
    if !bounds.x.is_finite()
        || !bounds.y.is_finite()
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
        || bounds.width < 1.0
        || bounds.height < 1.0
    {
        return Err(e_invalid(
            "merge bounds must be finite with positive dimensions",
        ));
    }
    Ok((bounds.x, bounds.y, bounds.width, bounds.height))
}

/// Identity placement shared by the engine-minted raster nodes.
fn identity_transform() -> Transform2D {
    Transform2D {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
    }
}

impl DocumentCore {
    /// Duplicate a layer above its source with a fresh resource id (it owns an
    /// independent bitmap), dropping the background flag and bottom locks. The
    /// name follows the duplicate-name planner.
    pub(crate) fn apply_duplicate(&mut self, id: &str, new_id: &str) -> Result<(), ProtocolError> {
        // Host owns identity: a non-empty, unique new_id is required.
        if self.layers.0.len() >= crate::limits::MAX_LAYER_COUNT {
            return Err(ProtocolError {
                code: "E_RESOURCE_LIMIT".to_string(),
                message: format!(
                    "layer count limit ({}) exceeded",
                    crate::limits::MAX_LAYER_COUNT
                ),
            });
        }
        if new_id.is_empty() {
            return Err(e_invalid("a duplicated layer needs a non-empty id"));
        }
        if self.layers.position_by_id(new_id).is_some() {
            return Err(e_invalid(&format!(
                "duplicate layer id already present: {}",
                new_id
            )));
        }
        // Unknown source id is a silent no-op, unlike the host-side duplicate,
        // which throws (documented divergence).
        let pos = match self.layers.position_by_id(id) {
            Some(p) => p,
            None => return Ok(()),
        };
        let Some(src) = self.layers.get(pos).cloned() else {
            return Ok(());
        };
        let names: Vec<&str> = self.layers.0.iter().map(|l| l.name.as_str()).collect();
        let name = next_duplicate_name(&names, &src.name);
        let used: HashSet<ResourceId> = self.layers.iter().filter_map(|l| l.resource_id).collect();
        let rid = self.mint_resource(&used);
        let has_mask = src.mask.is_some();
        let mut nl = src;
        nl.id = new_id.to_string();
        nl.name = name;
        nl.resource_id = Some(rid);
        nl.locked = false;
        nl.is_background = None;
        nl.lock_position = None;
        nl.lock_rotation = None;
        nl.lock_transparency = None;
        let _e = self.begin_forward("Duplicate Layer");
        let entry_seq = self.entries[_e].seq;
        // Insert above the source (at the source index; index 0 = top of stack).
        self.layers = self.layers.insert_at(nl, pos);
        if has_mask {
            self.pending_mask_ops
                .push(crate::engine::mask::PendingMaskOp::Clone {
                    entry_seq,
                    src_id: id.to_owned(),
                    dst_id: new_id.to_owned(),
                });
        }
        self.finish_forward(_e);
        Ok(())
    }

    /// Merge a layer down: a raster node named after the bottom layer, with its
    /// blend mode, locked when either source is. Unknown id or a bottom-most
    /// layer is a silent no-op.
    pub(crate) fn apply_merge_down(
        &mut self,
        id: &str,
        merged_id: &str,
        bounds: Option<crate::wire::command::MergeBounds>,
    ) -> Result<(), ProtocolError> {
        if merged_id.is_empty() {
            return Err(e_invalid("a merged layer needs a non-empty id"));
        }
        if self.layers.position_by_id(merged_id).is_some() {
            return Err(e_invalid(&format!(
                "merged layer id already present: {}",
                merged_id
            )));
        }
        let pos = match self.layers.position_by_id(id) {
            Some(p) => p,
            None => return Ok(()),
        };
        let bottom_pos = pos + 1;
        if bottom_pos >= self.layers.0.len() {
            // Nothing below: cannot merge (index guard).
            return Ok(());
        }
        let Some(top) = self.layers.get(pos).cloned() else {
            return Ok(());
        };
        let Some(bottom) = self.layers.get(bottom_pos).cloned() else {
            return Ok(());
        };
        if selection_splits_clipping_run(&self.layers.0, &[pos, bottom_pos]) {
            return Err(e_invalid(
                "mergeDown cannot split an active clipping mask group",
            ));
        }
        let name = bottom.name.clone();
        let locked = bottom.locked || top.locked;
        let blend_mode = bottom.blend_mode.clone();
        let (x, y, w, h) = resolve_merge_bounds(self, bounds)?;
        let used: HashSet<ResourceId> = self.layers.iter().filter_map(|l| l.resource_id).collect();
        let rid = self.mint_resource(&used);
        let merged = PtzLayer {
            id: merged_id.to_string(),
            name,
            layer_type: LayerType::Raster,
            visible: true,
            opacity: 1.0,
            locked,
            is_background: None,
            lock_transparency: None,
            lock_position: None,
            lock_rotation: None,
            has_adjustments: None,
            basic_adjustment: None,
            resource_id: Some(rid),
            blend_mode,
            transform: Transform2D {
                x,
                y,
                ..identity_transform()
            },
            width: w,
            height: h,
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        };
        let _e = self.begin_forward("Merge Down");
        // Remove bottom first, then top: the higher removal does not shift `pos`.
        // Insert the merged node back at the pair's original position.
        self.layers = self
            .layers
            .removed(bottom_pos)
            .removed(pos)
            .insert_at(merged, pos);
        self.finish_forward(_e);
        Ok(())
    }

    /// Merge selected layers into one raster node at their highest position:
    /// Normal blend, locked when ANY is. Fewer than two matches is a no-op.
    pub(crate) fn apply_merge_selected(
        &mut self,
        ids: &[String],
        merged_id: &str,
        bounds: Option<crate::wire::command::MergeBounds>,
    ) -> Result<(), ProtocolError> {
        if merged_id.is_empty() {
            return Err(e_invalid("mergeSelected mergedId must not be empty"));
        }
        if self.layers.position_by_id(merged_id).is_some() {
            return Err(e_invalid(&format!(
                "mergeSelected mergedId already present: {}",
                merged_id
            )));
        }
        if ids.len() < 2 {
            return Ok(());
        }
        // selected = engine layers with id in ids, IN STACK ORDER (top first).
        let mut selected: Vec<PtzLayer> = Vec::new();
        for l in self.layers.0.iter() {
            if ids.contains(&l.id) {
                selected.push(l.as_ref().clone());
            }
        }
        if selected.len() < 2 {
            return Ok(());
        }
        let mut positions: Vec<usize> = selected
            .iter()
            .filter_map(|s| self.layers.position_by_id(&s.id))
            .collect();
        if selection_splits_clipping_run(&self.layers.0, &positions) {
            return Err(e_invalid(
                "mergeSelected cannot split an active clipping mask group",
            ));
        }
        let name = selected[0].name.clone();
        let locked = selected.iter().any(|l| l.locked);
        let (x, y, w, h) = resolve_merge_bounds(self, bounds)?;
        let used: HashSet<ResourceId> = self.layers.iter().filter_map(|l| l.resource_id).collect();
        let rid = self.mint_resource(&used);
        let merged = PtzLayer {
            id: merged_id.to_string(),
            name,
            layer_type: LayerType::Raster,
            visible: true,
            opacity: 1.0,
            locked,
            is_background: None,
            lock_transparency: None,
            lock_position: None,
            lock_rotation: None,
            has_adjustments: None,
            basic_adjustment: None,
            resource_id: Some(rid),
            blend_mode: BlendMode::Normal,
            transform: Transform2D {
                x,
                y,
                ..identity_transform()
            },
            width: w,
            height: h,
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        };
        // Remove all selected ids in descending index order (keeps indices
        // stable), then insert the merged node at the highest selected position.
        let Some(highest_pos) = positions.iter().copied().min() else {
            return Ok(());
        };
        positions.sort_unstable_by(|a, b| b.cmp(a));
        let _e = self.begin_forward("Merge Selected Layers");
        let mut set = self.layers.clone();
        for p in &positions {
            set = set.removed(*p);
        }
        set = set.insert_at(merged, highest_pos);
        self.layers = set;
        self.finish_forward(_e);
        Ok(())
    }

    /// Flatten every layer into one Background raster node. A single-layer
    /// document is a silent no-op.
    pub(crate) fn apply_flatten(&mut self, merged_id: &str) -> Result<(), ProtocolError> {
        if merged_id.is_empty() {
            return Err(e_invalid("flatten mergedId must not be empty"));
        }
        if self.layers.position_by_id(merged_id).is_some() {
            return Err(e_invalid(&format!(
                "flatten mergedId already present: {}",
                merged_id
            )));
        }
        if self.layers.0.len() <= 1 {
            return Ok(());
        }
        let (w, h) = canonical_dims(self)?;
        let used: HashSet<ResourceId> = self.layers.iter().filter_map(|l| l.resource_id).collect();
        let rid = self.mint_resource(&used);
        let merged = PtzLayer {
            id: merged_id.to_string(),
            name: "Background".to_string(),
            layer_type: LayerType::Raster,
            visible: true,
            opacity: 1.0,
            // Flatten rule: the base lock stays false; the background flags
            // carry the position/rotation locks.
            locked: false,
            is_background: Some(true),
            lock_transparency: None,
            lock_position: Some(true),
            lock_rotation: Some(true),
            has_adjustments: None,
            basic_adjustment: None,
            resource_id: Some(rid),
            blend_mode: BlendMode::Normal,
            transform: identity_transform(),
            width: w,
            height: h,
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        };
        let _e = self.begin_forward("Flatten Image");
        // Replace the entire layer set with the single merged node.
        self.layers = LayerSet::from_layers(vec![merged]);
        self.finish_forward(_e);
        Ok(())
    }

    /// Bake a basic adjustment into the pixels: clear it and adopt the bitmap
    /// dims. A non-zero adjustment requires the baked buffer, drained through
    /// `pending_adjustment_bake`; unknown id or zero adjustment is a no-op.
    pub(crate) fn apply_adjustment(
        &mut self,
        id: &str,
        pixels: Option<crate::wire::command::RasterizePixels>,
    ) -> Result<(), ProtocolError> {
        let pos = match self.layers.position_by_id(id) {
            Some(p) => p,
            None => return Ok(()),
        };
        let Some(layer) = self.layers.get(pos).cloned() else {
            return Ok(());
        };
        if layer.locked {
            return Err(e_invalid(
                "applyBasicAdjustment cannot bake into a locked layer",
            ));
        }
        let Some(adjustment) = layer.basic_adjustment.clone() else {
            return Ok(());
        };
        let all_zero = adjustment.brightness == 0.0
            && adjustment.contrast == 0.0
            && adjustment.saturation == 0.0;
        let material = if all_zero {
            None
        } else {
            let Some(pixels) = pixels else {
                return Err(e_invalid(
                    "applyBasicAdjustment with a non-zero adjustment requires the baked pixel buffer",
                ));
            };
            let width = pixels.width.max(0.0) as u32;
            let height = pixels.height.max(0.0) as u32;
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|len| len.checked_mul(4))
                .ok_or_else(|| e_invalid("applyBasicAdjustment pixel buffer overflows"))?;
            if width == 0 || height == 0 || !pixels.width.is_finite() || !pixels.height.is_finite()
            {
                return Err(e_invalid(
                    "applyBasicAdjustment pixel buffer must be positive and finite",
                ));
            }
            if pixels.rgba.len() != expected {
                return Err(e_invalid(&format!(
                    "applyBasicAdjustment pixel buffer is {} bytes, expected {expected}",
                    pixels.rgba.len()
                )));
            }
            Some((width, height, pixels.rgba))
        };
        let entry = self.begin_forward("Apply Adjustment");
        let entry_seq = self.entries[entry].seq;
        let mut nl = layer;
        nl.basic_adjustment = None;
        nl.has_adjustments = Some(false);
        if let Some((width, height, rgba)) = material {
            nl.width = f64::from(width);
            nl.height = f64::from(height);
            self.pending_adjustment_bake =
                Some(crate::engine::adjustment_bake::ApplyAdjustmentPlan {
                    entry_seq,
                    layer_id: id.to_string(),
                    width,
                    height,
                    rgba,
                });
        }
        self.layers = self.layers.replaced(pos, nl);
        self.finish_forward(entry);
        Ok(())
    }

    /// Rasterize a parametric (shape/text) layer: drop its params, keep bitmap,
    /// dims, transform and adjustments. A non-parametric layer is a silent
    /// no-op.
    ///
    /// `pixels` is the host-rendered bitmap that materializes the canonical
    /// buffer, drained by `Document` through `pending_rasterize`.
    pub(crate) fn apply_rasterize(
        &mut self,
        id: &str,
        pixels: Option<crate::wire::command::RasterizePixels>,
    ) -> Result<(), ProtocolError> {
        let pos = match self.layers.position_by_id(id) {
            Some(p) => p,
            None => return Ok(()),
        };
        // Capture the original parametric kind before overwriting.
        let Some(layer) = self.layers.get(pos) else {
            return Ok(());
        };
        let kind = match &layer.layer_type {
            kind @ (LayerType::Shape | LayerType::Text) => kind.clone(),
            _ => return Ok(()),
        };
        let material = match pixels {
            Some(pixels) => {
                let width = pixels.width.max(0.0) as u32;
                let height = pixels.height.max(0.0) as u32;
                let expected = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|len| len.checked_mul(4))
                    .ok_or_else(|| ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "rasterize pixel buffer overflows".to_string(),
                    })?;
                if width == 0
                    || height == 0
                    || !pixels.width.is_finite()
                    || !pixels.height.is_finite()
                {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "rasterize pixel dimensions must be positive and finite"
                            .to_string(),
                    });
                }
                // The saved raster layer carries these dims; past the
                // per-side limit the file cannot be reopened.
                if pixels.width > 16_384.0 || pixels.height > 16_384.0 {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "rasterize pixel dimensions exceed the layer limit".to_string(),
                    });
                }
                if pixels.rgba.len() != expected {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: format!(
                            "rasterize pixel buffer is {} bytes, expected {expected}",
                            pixels.rgba.len()
                        ),
                    });
                }
                Some((width, height, pixels.rgba))
            }
            None => None,
        };
        let Some(mut nl) = self.layers.get(pos).cloned() else {
            return Ok(());
        };
        let _e = self.begin_forward("Rasterize Layer");
        nl.layer_type = LayerType::Raster;
        match kind {
            LayerType::Shape => nl.shape_params = None,
            LayerType::Text => nl.text_data = None,
            _ => {}
        }
        if let Some((width, height, rgba)) = material {
            // The materialized bitmap defines the layer frame.
            nl.width = f64::from(width);
            nl.height = f64::from(height);
            self.pending_rasterize = Some(crate::engine::rasterize_bake::RasterizePlan {
                layer_id: id.to_string(),
                width,
                height,
                rgba,
            });
        }
        // Adjustments, dims (without a materialized bitmap) and transform stay.
        self.layers = self.layers.replaced(pos, nl);
        self.finish_forward(_e);
        Ok(())
    }
}

fn selection_splits_clipping_run(layers: &[std::sync::Arc<PtzLayer>], selected: &[usize]) -> bool {
    let mut base = layers.len();
    while base > 0 {
        base -= 1;
        if layers[base].clipping_mask == Some(true) {
            continue;
        }
        let mut top = base;
        while top > 0 && layers[top - 1].clipping_mask == Some(true) {
            top -= 1;
        }
        if top < base {
            let selected_in_run = (top..=base).filter(|idx| selected.contains(idx)).count();
            let run_len = base - top + 1;
            if selected_in_run > 0 && selected_in_run < run_len {
                return true;
            }
        }
        base = top;
    }
    false
}
