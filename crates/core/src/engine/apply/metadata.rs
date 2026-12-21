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
                    let _e = self.begin_forward("Set Visible", std::slice::from_ref(&id));
                    layer.visible = visible;
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::SetLocked { id, kind, locked } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Lock", std::slice::from_ref(&id));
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
                    let _e = self.begin_forward("Rename", std::slice::from_ref(&id));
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
                    let _e = self.begin_forward("Reorder", std::slice::from_ref(&id));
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
                    let _e = self.begin_forward("Set Background Flag", std::slice::from_ref(&id));
                    // Marking a layer as Background sets the flag and locks position/rotation.
                    layer.is_background = Some(true);
                    layer.lock_position = Some(true);
                    layer.lock_rotation = Some(true);
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::SetBlendMode { id, mode } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Blend Mode", std::slice::from_ref(&id));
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
                    && (data.font_size as f32) > crate::render::MAX_GLYPH_FONT_PX
                {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "text font_size exceeds the renderer glyph limit".to_string(),
                    });
                }
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Layer Params", std::slice::from_ref(&id));
                    if let Some(p) = shape_params {
                        layer.shape_params = Some(p);
                    }
                    if let Some(t) = text_data {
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
                if (text_data.font_size as f32) > crate::render::MAX_GLYPH_FONT_PX {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "text font_size exceeds the renderer glyph limit".to_string(),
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
                    let _e = self.begin_forward("Set Text Geometry", std::slice::from_ref(&id));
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
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::SetAdjustment { id, adjustment } => {
                // Some sets the adjustment and derives has_adjustments from the
                // channels; None clears it. Unknown id is a silent no-op.
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Adjustment", std::slice::from_ref(&id));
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
