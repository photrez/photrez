// Canvas-size arms set undoable `doc_size`; crop arms also re-derive layer
// transforms. Resize Canvas changes only the document size.
use super::*;
use crate::document::content::{BlendMode, LayerType, Transform2D};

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
pub(super) fn e_invalid(msg: &str) -> ProtocolError {
    ProtocolError {
        code: "E_INVALID".to_string(),
        message: msg.to_string(),
    }
}

fn effective_crop_layer_size(layer: &PtzLayer) -> (f64, f64) {
    match layer.layer_type {
        LayerType::Shape => layer
            .shape_params
            .as_ref()
            .and_then(crate::render::shape_raster_dimensions)
            .map(|(width, height)| (f64::from(width), f64::from(height)))
            .unwrap_or((layer.width, layer.height)),
        LayerType::Text => layer
            .text_data
            .as_ref()
            .map(|data| match data.box_mode {
                crate::document::layer_params::TextBoxMode::Area => (layer.width, layer.height),
                crate::document::layer_params::TextBoxMode::Point => {
                    if data.content.is_empty() {
                        (layer.width, layer.height)
                    } else {
                        crate::render::rasterize_text_preview(data, Some(crate::INTER))
                            .map(|(width, height, _)| (f64::from(width), f64::from(height)))
                            .unwrap_or((layer.width, layer.height))
                    }
                }
            })
            .unwrap_or((layer.width, layer.height)),
        _ => (layer.width, layer.height),
    }
}

/// Normalize degrees to (-180, 180]: `angle % 360`, then fold the excess.
/// -270 -> 90, 360 -> 0, 181 -> -179.
pub(super) fn normalize_rotation(angle_deg: f64) -> f64 {
    let mut a = angle_deg % 360.0;
    if a > 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

pub(super) fn identity_transform() -> Transform2D {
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
    /// Crop the canvas: shift every unlocked layer by (-x, -y) and set the
    /// document size. Non-finite inputs are rejected and a non-positive size is
    /// a silent no-op; layer pixels are untouched.
    pub(crate) fn apply_crop_canvas(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<(), ProtocolError> {
        if ![x, y, width, height].iter().all(|v| v.is_finite()) {
            return Err(e_invalid("cropCanvas requires finite x/y/width/height"));
        }
        // Silent no-op on non-positive dims: no entry, unchanged state, DV +1.
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        // Compute every position before touching any layer: a finite offset can
        // still overflow to infinity, which must reject the whole crop.
        let mut updates = Vec::new();
        for (i, layer) in self.layers.0.iter().enumerate() {
            if !layer.locked {
                let mut changed = layer.as_ref().clone();
                changed.transform.x -= x;
                changed.transform.y -= y;
                if let Some(mask) = changed.mask.as_mut() {
                    mask.transform.x -= x;
                    mask.transform.y -= y;
                    if !mask.transform.x.is_finite() || !mask.transform.y.is_finite() {
                        return Err(e_invalid(
                            "cropCanvas would place a layer mask at a non-finite coordinate",
                        ));
                    }
                }
                if !changed.transform.x.is_finite() || !changed.transform.y.is_finite() {
                    return Err(e_invalid(
                        "cropCanvas would place a layer at a non-finite coordinate",
                    ));
                }
                updates.push((i, changed));
            }
        }
        let _e = self.begin_forward("Crop Canvas");
        // Offset every unlocked layer. COW: only changed (unlocked) layers get a
        // fresh Arc; locked layers keep their shared Arc pointer.
        for (i, changed) in updates {
            self.layers = self.layers.replaced(i, changed);
        }
        self.doc_size = Some((width, height));
        // A crop clears the selection.
        self.set_engine_selection(None);
        self.finish_forward(_e);
        Ok(())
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
    ) -> Result<(), ProtocolError> {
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
            return Ok(());
        }
        let final_w = target_width.unwrap_or(width);
        let final_h = target_height.unwrap_or(height);
        // A target that collapses to zero or below is a silent no-op, so the
        // document size can never become 0x0.
        if final_w <= 0.0 || final_h <= 0.0 {
            return Ok(());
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
            if self.layers.0.len() >= crate::limits::MAX_LAYER_COUNT {
                return Err(ProtocolError {
                    code: "E_RESOURCE_LIMIT".to_string(),
                    message: format!(
                        "layer count limit ({}) exceeded",
                        crate::limits::MAX_LAYER_COUNT
                    ),
                });
            }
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
            && background.layer_type != LayerType::Raster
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
        // The fill replaces the Background's pixels and resets its placement,
        // which the locked-layer skip must not let through silently.
        if fill_background.is_some()
            && let Some(background) = background_id
                .as_ref()
                .and_then(|id| self.layers.0.iter().find(|layer| &layer.id == id))
            && background.locked
        {
            return Err(e_invalid(
                "applyCrop cannot fill a locked Background layer; unlock it or omit fill_background",
            ));
        }

        // Compute every moved layer before touching any: a non-finite placement
        // must reject the whole crop, not leave a half-updated document.
        let mut updates = Vec::new();
        for (i, layer) in self.layers.0.iter().enumerate() {
            if layer.locked {
                continue;
            }
            let transform = &layer.transform;
            let (lw, lh) = effective_crop_layer_size(layer);
            // The pixel bake needs a real layer box; the non-destructive path
            // keeps its finite-coordinate check below.
            let bakes_pixels = delete_cropped_pixels || fill_background.is_some();
            if bakes_pixels
                && (!layer.width.is_finite()
                    || !layer.height.is_finite()
                    || layer.width < 0.0
                    || layer.height < 0.0
                    || !lw.is_finite()
                    || !lh.is_finite()
                    || lw < 0.0
                    || lh < 0.0)
            {
                return Err(e_invalid(
                    "applyCrop requires finite non-negative layer dimensions",
                ));
            }
            let lsx = transform.scale_x;
            let lsy = transform.scale_y;
            let lcx = transform.x + (lw * lsx.abs()) / 2.0;
            let lcy = transform.y + (lh * lsy.abs()) / 2.0;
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
            let final_rotation = normalize_rotation(normalize_rotation(transform.rotation) - rot);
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
            let mut changed = layer.as_ref().clone();
            changed.transform.x = new_x;
            changed.transform.y = new_y;
            changed.transform.scale_x = final_scale_x;
            changed.transform.scale_y = final_scale_y;
            changed.transform.rotation = final_rotation;
            if let Some(mask) = changed.mask.as_mut() {
                if delete_cropped_pixels
                    && rot == 0.0
                    && export_scale_x == 1.0
                    && export_scale_y == 1.0
                    && x.fract() == 0.0
                    && y.fract() == 0.0
                    && mask.transform == identity_transform()
                {
                    mask.width = final_w.round().max(1.0) as u32;
                    mask.height = final_h.round().max(1.0) as u32;
                    mask.transform = identity_transform();
                } else {
                    let mw = f64::from(mask.width);
                    let mh = f64::from(mask.height);
                    let mcx = mask.transform.x + (mw * mask.transform.scale_x.abs()) / 2.0;
                    let mcy = mask.transform.y + (mh * mask.transform.scale_y.abs()) / 2.0;
                    let mvx = mcx - crop_center_x;
                    let mvy = mcy - crop_center_y;
                    let mrvx = mvx * cos - mvy * sin;
                    let mrvy = mvx * sin + mvy * cos;
                    let m_final_cx = (width / 2.0 + mrvx) * export_scale_x;
                    let m_final_cy = (height / 2.0 + mrvy) * export_scale_y;
                    let m_scale_x = mask.transform.scale_x * export_scale_x;
                    let m_scale_y = mask.transform.scale_y * export_scale_y;
                    let m_rot =
                        normalize_rotation(normalize_rotation(mask.transform.rotation) - rot);
                    let m_new_x = m_final_cx - (mw * m_scale_x.abs()) / 2.0;
                    let m_new_y = m_final_cy - (mh * m_scale_y.abs()) / 2.0;
                    if ![m_new_x, m_new_y, m_scale_x, m_scale_y, m_rot]
                        .iter()
                        .all(|value| value.is_finite())
                    {
                        return Err(e_invalid(
                            "applyCrop would place a layer mask at a non-finite coordinate",
                        ));
                    }
                    mask.transform.x = m_new_x;
                    mask.transform.y = m_new_y;
                    mask.transform.scale_x = m_scale_x;
                    mask.transform.scale_y = m_scale_y;
                    mask.transform.rotation = m_rot;
                }
            }
            updates.push((i, changed));
        }
        let _e = self.begin_forward("Crop Canvas");
        let entry_seq = self.entries[_e].seq;
        for (i, changed) in updates {
            let crop_mask = delete_cropped_pixels
                && rot == 0.0
                && export_scale_x == 1.0
                && export_scale_y == 1.0
                && x.fract() == 0.0
                && y.fract() == 0.0
                && self
                    .layers
                    .get(i)
                    .and_then(|orig| orig.mask.as_ref())
                    .is_some_and(|m| m.transform == identity_transform());
            if crop_mask {
                self.pending_mask_ops
                    .push(crate::engine::mask::PendingMaskOp::Crop {
                        entry_seq,
                        layer_id: changed.id.clone(),
                        crop_x: x as i64,
                        crop_y: y as i64,
                        width: final_w.round().max(1.0) as u32,
                        height: final_h.round().max(1.0) as u32,
                    });
            }
            self.layers = self.layers.replaced(i, changed);
        }
        self.doc_size = Some((final_w, final_h));
        self.set_engine_selection(None);
        if let Some(id) = &new_background_id {
            let used: HashSet<ResourceId> =
                self.layers.iter().filter_map(|l| l.resource_id).collect();
            let resource_id = self.mint_resource(&used);
            self.layers = self.layers.pushed(PtzLayer {
                id: id.clone(),
                name: "Background".to_string(),
                layer_type: LayerType::Raster,
                visible: true,
                opacity: 1.0,
                locked: false,
                is_background: Some(true),
                lock_transparency: None,
                lock_position: Some(true),
                lock_rotation: Some(true),
                has_adjustments: Some(false),
                basic_adjustment: None,
                resource_id: Some(resource_id),
                blend_mode: BlendMode::Normal,
                transform: identity_transform(),
                width: final_w,
                height: final_h,
                shape_params: None,
                text_data: None,
                mask: None,
                clipping_mask: None,
            });
        }
        // Sample the post-crop Background before metadata resets its placement.
        let background_fill = match (fill_background, background_id.as_ref()) {
            (Some(color), Some(layer_id)) => {
                self.layers
                    .0
                    .iter()
                    .find(|l| &l.id == layer_id)
                    .map(|layer| {
                        let transform = &layer.transform;
                        let create_background =
                            new_background_id.as_deref() == Some(layer_id.as_str());
                        crate::engine::crop_bake::FillBakePlan {
                            layer_id: layer_id.clone(),
                            create_background,
                            placement: crate::engine::crop_bake::CropLayerPlacement {
                                x: transform.x,
                                y: transform.y,
                                scale_x: transform.scale_x,
                                scale_y: transform.scale_y,
                                rotation: transform.rotation,
                                flip_h: transform.flip_h,
                                flip_v: transform.flip_v,
                            },
                            width: if create_background {
                                0
                            } else {
                                layer.width as u32
                            },
                            height: if create_background {
                                0
                            } else {
                                layer.height as u32
                            },
                            color,
                            opacity: if create_background {
                                1.0
                            } else {
                                layer.opacity
                            },
                            basic_adjustment: if create_background {
                                None
                            } else {
                                layer.basic_adjustment.clone()
                            },
                        }
                    })
            }
            _ => None,
        };
        if let Some(fill) = &background_fill {
            for index in 0..self.layers.0.len() {
                let Some(mut layer) = self.layers.get(index).cloned() else {
                    continue;
                };
                if layer.id != fill.layer_id {
                    continue;
                }
                layer.transform = identity_transform();
                layer.width = final_w;
                layer.height = final_h;
                layer.opacity = 1.0;
                layer.has_adjustments = Some(false);
                layer.basic_adjustment = None;
                self.layers = self.layers.replaced(index, layer);
            }
        }
        if delete_cropped_pixels || background_fill.is_some() {
            let filled_bg_id = background_fill.as_ref().map(|fill| fill.layer_id.as_str());
            let mut layers = Vec::new();
            if delete_cropped_pixels {
                for index in 0..self.layers.0.len() {
                    let Some(mut layer) = self.layers.get(index).cloned() else {
                        continue;
                    };
                    if layer.locked
                        || layer.layer_type != LayerType::Raster
                        || layer.width <= 0.0
                        || layer.height <= 0.0
                        || filled_bg_id == Some(layer.id.as_str())
                    {
                        continue;
                    }
                    let transform = &layer.transform;
                    layers.push(crate::engine::crop_bake::CropBakeLayer {
                        layer_id: layer.id.clone(),
                        placement: crate::engine::crop_bake::CropLayerPlacement {
                            x: transform.x,
                            y: transform.y,
                            scale_x: transform.scale_x,
                            scale_y: transform.scale_y,
                            rotation: transform.rotation,
                            flip_h: transform.flip_h,
                            flip_v: transform.flip_v,
                        },
                        basic_adjustment: layer.basic_adjustment.clone(),
                    });
                    layer.transform = identity_transform();
                    layer.width = final_w;
                    layer.height = final_h;
                    layer.has_adjustments = Some(false);
                    layer.basic_adjustment = None;
                    self.layers = self.layers.replaced(index, layer);
                }
            }
            if !layers.is_empty() || background_fill.is_some() {
                let entry_seq = self.entries[_e].seq;
                self.pending_crop_bake = Some(crate::engine::crop_bake::CropBakePlan {
                    entry_seq,
                    doc_width: final_w,
                    doc_height: final_h,
                    layers,
                    fill: background_fill,
                });
            }
        }
        self.finish_forward(_e);
        Ok(())
    }

    /// Resize the canvas: only the document size changes. Non-finite dims are
    /// rejected and non-positive ones are a silent no-op. The layer set is
    /// untouched; the entry restores the size on undo.
    pub(crate) fn apply_resize_canvas(
        &mut self,
        width: f64,
        height: f64,
    ) -> Result<(), ProtocolError> {
        if !width.is_finite() || !height.is_finite() {
            return Err(e_invalid("Resizing requires finite width and height"));
        }
        // Silent no-op on non-positive dims: no entry, unchanged state, DV +1.
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let _e = self.begin_forward("Resize Canvas");
        self.doc_size = Some((width, height));
        // A resize can strand the selection outside the new bounds.
        self.set_engine_selection(None);
        self.finish_forward(_e);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
