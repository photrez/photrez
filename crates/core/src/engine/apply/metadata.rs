use super::*;
use crate::document::content::BasicAdjustment;

/// An unlock keeps an absent flag absent; an explicit value becomes `false`.
fn set_partial_lock(slot: &mut Option<bool>, locked: bool) {
    match (*slot, locked) {
        (Some(_), _) => *slot = Some(locked),
        (None, true) => *slot = Some(true),
        (None, false) => {}
    }
}

impl DocumentCore {
    pub(super) fn apply_metadata_arm(&mut self, command: Command) -> Result<(), ProtocolError> {
        match command {
            // Unknown id is ignored: no error, no history entry.
            Command::SetVisible { id, visible } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Visible");
                    layer.visible = visible;
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::SetLocked { id, kind, locked } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Lock");
                    match kind {
                        LockKind::Base => layer.locked = locked,
                        LockKind::Transparency => {
                            set_partial_lock(&mut layer.lock_transparency, locked)
                        }
                        LockKind::Position => set_partial_lock(&mut layer.lock_position, locked),
                        LockKind::Rotation => set_partial_lock(&mut layer.lock_rotation, locked),
                    }
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::Rename { id, name } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Rename");
                    layer.name = name;
                    if layer.is_background == Some(true) {
                        // Explicit false, not None: a background that is renamed
                        // stops being the pinned bottom layer.
                        layer.is_background = Some(false);
                        layer.lock_position = Some(false);
                        layer.lock_rotation = Some(false);
                    }
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::Reorder { id, to } => {
                // Reject an out-of-range target before mutation, history or a DV
                // bump; the index is host-supplied and absolute.
                if to >= self.layers.0.len() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: format!(
                            "reorder target index {} out of range [0, {})",
                            to,
                            self.layers.0.len()
                        ),
                    });
                }
                if let Some(pos) = self.layers.position_by_id(&id) {
                    // The Background is pinned to the bottom: a layer beneath it
                    // would be unreachable.
                    if self
                        .layers
                        .get(pos)
                        .map(|l| l.is_background == Some(true))
                        .unwrap_or(false)
                    {
                        return Ok(());
                    }
                    let Some(layer) = self.layers.get(pos).cloned() else {
                        return Ok(());
                    };
                    let _e = self.begin_forward("Reorder");
                    let removed = self.layers.removed(pos);
                    let clamped = to.min(removed.0.len());
                    self.layers = removed.insert_at(layer, clamped);
                    // Re-seat the Background at the bottom if the move pushed it off.
                    if let Some(bg_pos) = self
                        .layers
                        .0
                        .iter()
                        .position(|l| l.is_background == Some(true))
                        && bg_pos != self.layers.0.len() - 1
                        && let Some(bg) = self.layers.get(bg_pos).cloned()
                    {
                        let without = self.layers.removed(bg_pos);
                        self.layers = without.insert_at(bg, without.0.len());
                    }
                    self.finish_forward(_e);
                }
            }
            Command::SetBackgroundFlag { id } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    if layer.layer_type != LayerType::Raster {
                        return Err(ProtocolError {
                            code: "E_INVALID".to_string(),
                            message: "only a raster layer can be marked as Background".to_string(),
                        });
                    }
                    let _e = self.begin_forward("Set Background Flag");
                    for idx in 0..self.layers.0.len() {
                        if idx == pos {
                            continue;
                        }
                        if let Some(mut other) = self.layers.get(idx).cloned()
                            && other.is_background == Some(true)
                        {
                            other.is_background = Some(false);
                            other.lock_position = Some(false);
                            other.lock_rotation = Some(false);
                            self.layers = self.layers.replaced(idx, other);
                        }
                    }
                    // Marking a layer as Background sets the flag, locks position/rotation, and pins it to the bottom.
                    layer.is_background = Some(true);
                    layer.lock_position = Some(true);
                    layer.lock_rotation = Some(true);
                    let without = self.layers.removed(pos);
                    self.layers = without.insert_at(layer, without.0.len());
                    self.finish_forward(_e);
                }
            }
            Command::SetBlendMode { id, mode } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Blend Mode");
                    layer.blend_mode = mode;
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::SetLayerParams {
                id,
                shape_params,
                text_data,
                name,
            } => {
                // All None is an invalid no-op: reject before mutation so a
                // meaningless command produces no history entry or DV bump.
                if shape_params.is_none() && text_data.is_none() && name.is_none() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "setting layer parameters requires shapeParams, textData or name"
                            .to_string(),
                    });
                }
                // Above the glyph bound the compositor cannot rasterize it, and
                // the seed check would refuse the document on reopen.
                if let Some(data) = &text_data
                    && !data.content.is_empty()
                {
                    let font_px = data.font_size as f32;
                    if !data.font_size.is_finite()
                        || !font_px.is_finite()
                        || font_px <= 0.0
                        || font_px > crate::render::MAX_GLYPH_FONT_PX
                    {
                        return Err(ProtocolError {
                            code: "E_INVALID".to_string(),
                            message:
                                "text font_size must be finite and within the renderer glyph limit"
                                    .to_string(),
                        });
                    }
                }
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Layer Params");
                    if let Some(p) = shape_params {
                        if layer.layer_type == LayerType::Shape {
                            let old_margin = layer
                                .shape_params
                                .as_ref()
                                .map(crate::render::shape_render_margin);
                            let old_dims = layer
                                .shape_params
                                .as_ref()
                                .and_then(crate::render::shape_raster_dimensions);
                            let new_margin = crate::render::shape_render_margin(&p);
                            let new_dims = crate::render::shape_raster_dimensions(&p);
                            if let Some((new_w, new_h)) = new_dims {
                                layer.width = f64::from(new_w);
                                layer.height = f64::from(new_h);
                                if let (Some(old_m), Some((old_w, old_h))) = (old_margin, old_dims)
                                    && (new_margin - old_m).abs() > 1e-9
                                {
                                    layer.transform.x -= (f64::from(new_w) - f64::from(old_w))
                                        * layer.transform.scale_x.abs()
                                        / 2.0;
                                    layer.transform.y -= (f64::from(new_h) - f64::from(old_h))
                                        * layer.transform.scale_y.abs()
                                        / 2.0;
                                }
                            }
                        }
                        layer.shape_params = Some(p);
                    }
                    if let Some(t) = text_data {
                        if layer.layer_type == LayerType::Text {
                            match t.box_mode {
                                crate::document::layer_params::TextBoxMode::Area => {
                                    layer.width = t.box_width.max(1.0);
                                    layer.height = t.box_height.max(1.0);
                                }
                                crate::document::layer_params::TextBoxMode::Point => {
                                    if !t.content.is_empty()
                                        && let Some((width, height, _)) =
                                            crate::render::rasterize_text_preview(
                                                &t,
                                                Some(crate::INTER),
                                            )
                                    {
                                        layer.width = f64::from(width);
                                        layer.height = f64::from(height);
                                    }
                                }
                            }
                        }
                        layer.text_data = Some(t);
                    }
                    if let Some(name) = name {
                        layer.name = name;
                        // Same rule as Rename: a renamed Background is no longer pinned.
                        if layer.is_background == Some(true) {
                            layer.is_background = Some(false);
                            layer.lock_position = Some(false);
                            layer.lock_rotation = Some(false);
                        }
                    }
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::SetTextGeometry {
                id,
                text_data,
                transform,
            } => {
                if !transform.x.is_finite()
                    || !transform.y.is_finite()
                    || !transform.scale_x.is_finite()
                    || !transform.scale_y.is_finite()
                    || !transform.rotation.is_finite()
                {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "SetTextGeometry transform values must be finite".to_string(),
                    });
                }
                let font_px = text_data.font_size as f32;
                if !text_data.font_size.is_finite()
                    || !font_px.is_finite()
                    || font_px <= 0.0
                    || font_px > crate::render::MAX_GLYPH_FONT_PX
                {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message:
                            "text font_size must be finite and within the renderer glyph limit"
                                .to_string(),
                    });
                }
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    if let Some(reason) = super::batch::transform_lock_violation(&layer, &transform)
                    {
                        return Err(ProtocolError {
                            code: "E_INVALID".to_string(),
                            message: format!("SetTextGeometry on {id}: {reason}"),
                        });
                    }
                    let _e = self.begin_forward("Set Text Geometry");
                    let old_transform = layer.transform.clone();
                    let old_frame = crate::engine::mask::mask_pivot_frame_size(&layer);
                    layer.text_data = Some(text_data);
                    layer.transform.x = transform.x;
                    layer.transform.y = transform.y;
                    layer.transform.scale_x = transform.scale_x;
                    layer.transform.scale_y = transform.scale_y;
                    layer.transform.rotation = transform.rotation;
                    if let Some(flip_h) = transform.flip_h {
                        layer.transform.flip_h = flip_h;
                    }
                    if let Some(flip_v) = transform.flip_v {
                        layer.transform.flip_v = flip_v;
                    }
                    let new_frame = crate::engine::mask::mask_pivot_frame_size(&layer);
                    if old_frame.0 > 0.0
                        && old_frame.1 > 0.0
                        && old_frame.0.is_finite()
                        && old_frame.1.is_finite()
                        && new_frame.0 > 0.0
                        && new_frame.1 > 0.0
                        && let Some(mask) = layer.mask.as_mut()
                    {
                        let mut effective_new = layer.transform.clone();
                        effective_new.scale_x *= new_frame.0 / old_frame.0;
                        effective_new.scale_y *= new_frame.1 / old_frame.1;
                        crate::engine::mask::apply_linked_mask_transform_delta(
                            &old_transform,
                            &effective_new,
                            old_frame,
                            mask,
                        );
                    }
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::SetAdjustment { id, adjustment } => {
                if let Some(adj) = &adjustment
                    && (!adj.brightness.is_finite()
                        || !adj.contrast.is_finite()
                        || !adj.saturation.is_finite())
                {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "SetAdjustment values must be finite".to_string(),
                    });
                }
                // Some sets the adjustment and derives has_adjustments from the
                // channels; None clears it. Unknown id is a silent no-op.
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Adjustment");
                    match adjustment {
                        Some(adj) => {
                            // Normalise on write; has_adjustments is exact, not
                            // always true.
                            let b = adj.brightness.clamp(-100.0, 100.0);
                            let c = adj.contrast.clamp(-100.0, 100.0);
                            let s = adj.saturation.clamp(-100.0, 100.0);
                            layer.basic_adjustment = Some(BasicAdjustment {
                                brightness: b,
                                contrast: c,
                                saturation: s,
                            });
                            layer.has_adjustments = Some(b != 0.0 || c != 0.0 || s != 0.0);
                        }
                        None => {
                            // Preserve an absent flag when the layer never had
                            // an adjustment: a v3 file without the key must not
                            // gain `hasAdjustments: false` from a clear.
                            let had_opinion =
                                layer.basic_adjustment.is_some() || layer.has_adjustments.is_some();
                            layer.basic_adjustment = None;
                            if had_opinion {
                                layer.has_adjustments = Some(false);
                            }
                        }
                    }
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            _ => unreachable!("non-metadata command reached metadata arm"),
        }
        Ok(())
    }
}
