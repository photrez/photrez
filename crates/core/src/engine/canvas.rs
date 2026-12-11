// Canvas-size arms set undoable `doc_size`; crop arms also re-derive layer
// transforms and restate every layer, while Resize Canvas emits an empty delta.
use super::*;
use crate::document::content::{BlendMode, LayerType};

const MAX_CROP_OUTPUT: f64 = 16_384.0;

/// Sine/cosine of the negated crop rotation, shared with the agent preflight.
/// Exact quarter turns use exact coefficients, and division precedes
/// multiplication so large |rot| stays finite.
pub fn crop_cos_sin(rot_degrees: f64) -> (f64, f64) {
    match (-rot_degrees).rem_euclid(360.0) {
        0.0 => (1.0, 0.0),
        90.0 => (0.0, 1.0),
        180.0 => (-1.0, 0.0),
        270.0 => (0.0, -1.0),
        _ => {
            let rad = (-rot_degrees / 180.0) * std::f64::consts::PI;
            (rad.cos(), rad.sin())
        }
    }
}

/// Build an E_INVALID-style ProtocolError (mirrors the other arms' reject shape).
fn e_invalid(msg: &str) -> ProtocolError {
    ProtocolError {
        code: "E_INVALID".to_string(),
        message: msg.to_string(),
    }
}

/// Normalize degrees to (-180, 180]: `angle % 360`, then fold the excess.
/// -270 -> 90, 360 -> 0, 181 -> -179.
fn normalize_rotation(angle_deg: f64) -> f64 {
    let mut a = angle_deg % 360.0;
    if a > 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

impl DocumentCore {
    /// Crop the canvas: shift every unlocked layer by (-x, -y) and set the
    /// document size. Non-finite inputs are rejected and a non-positive size is
    /// a silent no-op; layer pixels are untouched.
    pub(crate) fn apply_crop_canvas(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<Vec<LayerChange>, ProtocolError> {
        if ![x, y, width, height].iter().all(|v| v.is_finite()) {
            return Err(e_invalid("cropCanvas requires finite x/y/width/height"));
        }
        // Silent no-op on non-positive dims: no entry, snapshot unchanged, DV +1.
        if width <= 0.0 || height <= 0.0 {
            return Ok(Vec::new());
        }
        let affected: Vec<String> = self.layers.0.iter().map(|l| l.id.clone()).collect();
        // Compute every position before touching any layer: a finite offset can
        // still overflow to infinity, which must reject the whole crop.
        let mut updates = Vec::new();
        let mut i = 0;
        while i < self.layers.0.len() {
            let Some(layer) = self.layers.get(i).cloned() else {
                break;
            };
            if layer.locked != Some(true) {
                let mut changed = layer;
                changed.x -= x;
                changed.y -= y;
                if !changed.x.is_finite() || !changed.y.is_finite() {
                    return Err(e_invalid(
                        "cropCanvas would place a layer at a non-finite coordinate",
                    ));
                }
                changed.dirty_rect = Some(Rect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                });
                updates.push((i, changed));
            }
            i += 1;
        }
        let _e = self.begin_forward("Crop Canvas", &affected);
        // Offset every unlocked layer. COW: only changed (unlocked) layers get a
        // fresh Arc; locked layers keep their shared Arc pointer.
        for (i, changed) in updates {
            self.layers = self.layers.replaced(i, changed);
        }
        // Document size becomes the crop rect; keep the canonical shadow coherent.
        self.doc_size = Some((width, height));
        if let Some(sh) = &mut self.replica {
            sh.doc.width = width;
            sh.doc.height = height;
        }
        // A crop clears the selection; mirror that onto the shadow too.
        self.set_engine_selection(None);
        self.finish_forward(_e);
        // Delta: ordered Upserts of ALL layers in final engine order.
        Ok(self
            .layers
            .0
            .iter()
            .map(|l| LayerChange::Upsert {
                layer: l.as_ref().clone(),
            })
            .collect())
    }

    /// Apply a non-destructive crop with optional rotation and target size to
    /// every unlocked layer, preserving flips. Non-finite geometry and a half
    /// target pair are rejected; a non-positive size or target is a silent no-op.
    #[allow(clippy::too_many_arguments)] // flat args mirror the apply-crop command struct
    pub(crate) fn apply_apply_crop(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        rotation: Option<f64>,
        target_width: Option<f64>,
        target_height: Option<f64>,
        delete_cropped_pixels: bool,
        fill_background: Option<[u8; 4]>,
    ) -> Result<Vec<LayerChange>, ProtocolError> {
        // Reduce modulo 360 so equivalent rotations place layers identically;
        // a huge finite angle would lose meaning in the radian conversion.
        let rot = rotation.unwrap_or(0.0) % 360.0;
        if ![x, y, width, height, rot].iter().all(|v| v.is_finite()) {
            return Err(e_invalid(
                "applyCrop requires finite x/y/width/height/rotation",
            ));
        }
        // Target size is a complete pair or absent; a half-pair is meaningless.
        if target_width.is_some() != target_height.is_some() {
            return Err(e_invalid(
                "applyCrop target size requires both targetWidth and targetHeight",
            ));
        }
        if target_width.is_some_and(|value| !value.is_finite())
            || target_height.is_some_and(|value| !value.is_finite())
        {
            return Err(e_invalid(
                "applyCrop requires finite targetWidth and targetHeight",
            ));
        }
        // Silent no-op on non-positive crop rect (the first guard).
        if width <= 0.0 || height <= 0.0 {
            return Ok(Vec::new());
        }
        let final_w = target_width.unwrap_or(width);
        let final_h = target_height.unwrap_or(height);
        // A target that collapses to zero or below is a silent no-op, so the
        // document size can never become 0x0.
        if final_w <= 0.0 || final_h <= 0.0 {
            return Ok(Vec::new());
        }
        if final_w > MAX_CROP_OUTPUT || final_h > MAX_CROP_OUTPUT {
            return Err(e_invalid(
                "applyCrop output dimensions must not exceed 16384 pixels",
            ));
        }
        let crop_center_x = x + width / 2.0;
        let crop_center_y = y + height / 2.0;
        let (cos, sin) = crop_cos_sin(rot);
        let export_scale_x = final_w / width;
        let export_scale_y = final_h / height;
        // Existing Background content is sampled after the crop transform;
        // otherwise the fill creates one at the end of layer order.
        let existing_background_id = fill_background.and_then(|_| {
            self.layers
                .0
                .iter()
                .find(|l| l.is_background == Some(true))
                .map(|l| l.id.clone())
        });
        let new_background_id = if fill_background.is_some() && existing_background_id.is_none() {
            let prefix = format!("crop-fill-background-{}", self.next_resource);
            let mut candidate = prefix.clone();
            let mut suffix = 1;
            while self.layers.position_by_id(&candidate).is_some() {
                candidate = format!("{prefix}-{suffix}");
                suffix += 1;
            }
            Some(candidate)
        } else {
            None
        };
        let background_id = existing_background_id.or_else(|| new_background_id.clone());
        // The fill bakes an opaque bitmap into the Background; anywhere but the
        // bottom it would hide every layer beneath, so refuse. A new one is exempt.
        if fill_background.is_some()
            && let Some(background) = background_id
                .as_ref()
                .and_then(|id| self.layers.0.iter().find(|layer| &layer.id == id))
            && new_background_id.is_none()
            && background.layer_type != Some(LayerType::Raster)
        {
            return Err(e_invalid(
                "applyCrop cannot fill a non-raster Background layer; use a raster Background or omit fill_background",
            ));
        }
        // The stack is top-first (index 0 paints last); the Background is
        // re-seated at the last index, the only safe place for a fill.
        if fill_background.is_some()
            && let Some(position) = background_id
                .as_ref()
                .and_then(|id| self.layers.0.iter().position(|layer| &layer.id == id))
            && new_background_id.is_none()
            && position + 1 != self.layers.0.len()
        {
            return Err(e_invalid(
                "applyCrop cannot fill a Background that is not the bottom layer without hiding the layers beneath it; move it to the bottom or omit fill_background",
            ));
        }
        // The fill is baked into the Background bitmap, so its opacity and
        // adjustments would restyle the requested colour. Refuse those.
        if fill_background.is_some()
            && let Some(background) = background_id
                .as_ref()
                .and_then(|id| self.layers.0.iter().find(|layer| &layer.id == id))
            && new_background_id.is_none()
            && (background.opacity != 1.0 || background.has_adjustments == Some(true))
        {
            return Err(e_invalid(
                "applyCrop cannot fill a Background with opacity or adjustments; reset them to identity or omit fill_background",
            ));
        }
        // The fill replaces the Background's pixels and resets its placement,
        // which the locked-layer skip must not let through silently.
        if fill_background.is_some()
            && let Some(background) = background_id
                .as_ref()
                .and_then(|id| self.layers.0.iter().find(|layer| &layer.id == id))
            && background.locked == Some(true)
        {
            return Err(e_invalid(
                "applyCrop cannot fill a locked Background layer; unlock it or omit fill_background",
            ));
        }

        let mut affected: Vec<String> = self.layers.0.iter().map(|l| l.id.clone()).collect();
        if let Some(id) = &new_background_id {
            affected.push(id.clone());
        }
        // Compute every moved layer before touching any: a non-finite placement
        // must reject the whole crop, not leave a half-updated document.
        let mut updates = Vec::new();
        let mut i = 0;
        while i < self.layers.0.len() {
            let Some(layer) = self.layers.get(i).cloned() else {
                break;
            };
            if layer.locked != Some(true) {
                // Dims are Option on the render layer; the native shadow always
                // seeds them, so 0.0 only keeps the center math finite.
                let lw = layer.width.unwrap_or(0.0);
                let lh = layer.height.unwrap_or(0.0);
                let lsx = layer.scale_x;
                let lsy = layer.scale_y;
                let lcx = layer.x + (lw * lsx.abs()) / 2.0;
                let lcy = layer.y + (lh * lsy.abs()) / 2.0;
                let vx = lcx - crop_center_x;
                let vy = lcy - crop_center_y;
                let rvx = vx * cos - vy * sin;
                let rvy = vx * sin + vy * cos;
                let nlcx = width / 2.0 + rvx;
                let nlcy = height / 2.0 + rvy;
                let final_cx = nlcx * export_scale_x;
                let final_cy = nlcy * export_scale_y;
                let final_scale_x = lsx * export_scale_x;
                let final_scale_y = lsy * export_scale_y;
                // Normalize first: subtracting from a huge finite angle rounds
                // in binary64, so equal rotations would not cancel.
                let final_rotation = normalize_rotation(normalize_rotation(layer.rotation) - rot);
                let new_x = final_cx - (lw * final_scale_x.abs()) / 2.0;
                let new_y = final_cy - (lh * final_scale_y.abs()) / 2.0;
                if ![new_x, new_y, final_scale_x, final_scale_y, final_rotation]
                    .iter()
                    .all(|value| value.is_finite())
                {
                    return Err(e_invalid(
                        "applyCrop would place a layer at a non-finite coordinate",
                    ));
                }
                // The bake keeps or clears a source pixel by its mapped center,
                // so only a grid-aligned placement keeps exactly what the center
                // test should. Bilinear sampling can still lose an edge pixel; a
                // fill-reset Background is exempt and locked layers never get here.
                let fill_resets_background = fill_background.is_some()
                    && background_id.as_deref() == Some(layer.id.as_str())
                    && layer.width.is_some()
                    && layer.height.is_some();
                if delete_cropped_pixels
                    && layer.layer_type == Some(LayerType::Raster)
                    && !fill_resets_background
                {
                    let grid_aligned = |offset: f64, final_scale: f64| {
                        final_scale == 0.0
                            || (offset % final_scale).abs() < 1e-9
                            || (final_scale - (offset % final_scale)).abs() < 1e-9
                    };
                    // True when a cleared texel sits within one spacing of a
                    // retained edge sample, so the compositor blends it in.
                    let loses_samples = |offset: f64, spacing: f64, count: f64, final_size: f64| {
                        if spacing <= 0.0 || count <= 0.0 {
                            return false;
                        }
                        let first = offset + spacing / 2.0;
                        if first < 0.0 {
                            let cleared = (-first / spacing).ceil();
                            let nearest = first + (cleared - 1.0) * spacing;
                            if nearest > 0.5 - spacing {
                                return true;
                            }
                        }
                        let first_cleared = ((final_size - first) / spacing).ceil().max(0.0);
                        if first_cleared < count {
                            let nearest = first + first_cleared * spacing;
                            if nearest < final_size - 0.5 + spacing {
                                return true;
                            }
                        }
                        false
                    };
                    // Every texel center inside the output loses nothing, so
                    // alignment cannot matter.
                    let fully_retained = final_rotation == 0.0 && {
                        let axis_inside =
                            |offset: f64, spacing: f64, count: f64, final_size: f64| {
                                spacing <= 0.0
                                    || (offset + spacing / 2.0 >= 0.0
                                        && offset + (count - 0.5) * spacing < final_size)
                            };
                        axis_inside(new_x, final_scale_x.abs(), lw, final_w)
                            && axis_inside(new_y, final_scale_y.abs(), lh, final_h)
                    };
                    if final_rotation != 0.0
                        || (!fully_retained
                            && (!grid_aligned(new_x, final_scale_x.abs())
                                || !grid_aligned(new_y, final_scale_y.abs())
                                || loses_samples(new_x, final_scale_x.abs(), lw, final_w)
                                || loses_samples(new_y, final_scale_y.abs(), lh, final_h)))
                    {
                        return Err(e_invalid(
                            "applyCrop cannot destructively crop a raster layer whose final placement is not grid-aligned without losing visible pixels; use delete_cropped_pixels=false",
                        ));
                    }
                }
                let mut changed = layer;
                changed.x = new_x;
                changed.y = new_y;
                changed.scale_x = final_scale_x;
                changed.scale_y = final_scale_y;
                changed.rotation = final_rotation;
                // flips stay unchanged (non-destructive branch)
                changed.dirty_rect = Some(Rect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                });
                updates.push((i, changed));
            }
            i += 1;
        }
        let _e = self.begin_forward("Crop Canvas", &affected);
        for (i, changed) in updates {
            self.layers = self.layers.replaced(i, changed);
        }
        self.doc_size = Some((final_w, final_h));
        if let Some(sh) = &mut self.replica {
            sh.doc.width = final_w;
            sh.doc.height = final_h;
        }
        self.set_engine_selection(None);
        if let Some(id) = &new_background_id {
            let resource_id = self.next_resource;
            self.next_resource += 1;
            self.layers = self.layers.pushed(LayerMeta {
                id: id.clone(),
                name: "Background".to_string(),
                visible: true,
                opacity: 1.0,
                resource_id,
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                dirty_rect: Some(Rect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                }),
                layer_type: Some(LayerType::Raster),
                blend_mode: Some(BlendMode::Normal),
                locked: Some(false),
                lock_transparency: None,
                lock_position: Some(true),
                lock_rotation: Some(true),
                is_background: Some(true),
                has_adjustments: Some(false),
                width: Some(final_w),
                height: Some(final_h),
                flip_h: Some(false),
                flip_v: Some(false),
                shape_params: None,
                text_data: None,
                basic_adjustment: None,
            });
        }
        // Sample the post-crop Background before metadata resets its placement.
        let background_fill = match (fill_background, background_id.as_ref()) {
            (Some(color), Some(layer_id)) => self
                .layers
                .0
                .iter()
                .find(|l| &l.id == layer_id)
                .and_then(|layer| {
                    let (width, height) = (layer.width?, layer.height?);
                    let create_background = new_background_id.as_deref() == Some(layer_id.as_str());
                    Some(crate::engine::crop_bake::FillBakePlan {
                        layer_id: layer_id.clone(),
                        create_background,
                        placement: crate::engine::crop_bake::CropLayerPlacement {
                            x: layer.x,
                            y: layer.y,
                            scale_x: layer.scale_x,
                            scale_y: layer.scale_y,
                            rotation: layer.rotation,
                            flip_h: layer.flip_h.unwrap_or(false),
                            flip_v: layer.flip_v.unwrap_or(false),
                        },
                        width: if create_background { 0 } else { width as u32 },
                        height: if create_background { 0 } else { height as u32 },
                        color,
                    })
                }),
            _ => None,
        };
        if let Some(fill) = &background_fill {
            // The store replaces the baked Background's document-sized pixels,
            // so the metadata must describe that identity placement too.
            for index in 0..self.layers.0.len() {
                let Some(mut layer) = self.layers.get(index).cloned() else {
                    continue;
                };
                if layer.id != fill.layer_id {
                    continue;
                }
                layer.x = 0.0;
                layer.y = 0.0;
                layer.scale_x = 1.0;
                layer.scale_y = 1.0;
                layer.rotation = 0.0;
                layer.flip_h = Some(false);
                layer.flip_v = Some(false);
                layer.width = Some(final_w);
                layer.height = Some(final_h);
                layer.dirty_rect = Some(Rect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                });
                self.layers = self.layers.replaced(index, layer);
            }
        }
        if delete_cropped_pixels || background_fill.is_some() {
            let layers: Vec<crate::engine::crop_bake::CropBakeLayer> = if delete_cropped_pixels {
                self.layers
                    .0
                    .iter()
                    .filter(|l| l.locked != Some(true) && l.width.is_some() && l.height.is_some())
                    .map(|l| crate::engine::crop_bake::CropBakeLayer {
                        layer_id: l.id.clone(),
                        placement: crate::engine::crop_bake::CropLayerPlacement {
                            x: l.x,
                            y: l.y,
                            scale_x: l.scale_x,
                            scale_y: l.scale_y,
                            rotation: l.rotation,
                            flip_h: l.flip_h.unwrap_or(false),
                            flip_v: l.flip_v.unwrap_or(false),
                        },
                    })
                    .collect()
            } else {
                Vec::new()
            };
            if !layers.is_empty() || background_fill.is_some() {
                self.pending_crop_bake = Some(crate::engine::crop_bake::CropBakePlan {
                    entry_index: _e,
                    doc_width: final_w,
                    doc_height: final_h,
                    layers,
                    fill: background_fill,
                });
            }
        }
        self.finish_forward(_e);
        Ok(self
            .layers
            .0
            .iter()
            .map(|l| LayerChange::Upsert {
                layer: l.as_ref().clone(),
            })
            .collect())
    }

    /// Resize the canvas: only the document size changes. Non-finite dims are
    /// rejected and non-positive ones are a silent no-op. The layer delta is
    /// empty, so consumers re-read the snapshot; the entry restores it on undo.
    pub(crate) fn apply_resize_canvas(
        &mut self,
        width: f64,
        height: f64,
    ) -> Result<Vec<LayerChange>, ProtocolError> {
        if !width.is_finite() || !height.is_finite() {
            return Err(e_invalid("Resizing requires finite width and height"));
        }
        // Silent no-op on non-positive dims: no entry, snapshot unchanged, DV +1.
        if width <= 0.0 || height <= 0.0 {
            return Ok(Vec::new());
        }
        let _e = self.begin_forward("Resize Canvas", &[]);
        self.doc_size = Some((width, height));
        if let Some(sh) = &mut self.replica {
            sh.doc.width = width;
            sh.doc.height = height;
        }
        self.finish_forward(_e);
        // No layer changed: empty delta. Document size rides the snapshot.
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests;
