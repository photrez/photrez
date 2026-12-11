use super::*;
use crate::document::content::BasicAdjustment;

impl DocumentCore {
    pub(super) fn apply_metadata_arm(
        &mut self,
        command: Command,
    ) -> Result<Vec<LayerChange>, ProtocolError> {
        match command {
            // Unknown id is ignored: no error, no history entry.
            Command::SetVisible { id, visible } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Visible", std::slice::from_ref(&id));
                    layer.visible = visible;
                    layer.dirty_rect = Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    });
                    self.layers = self.layers.replaced(pos, layer.clone());
                    self.finish_forward(_e);
                    Ok(vec![LayerChange::Upsert { layer }])
                } else {
                    Ok(Vec::new())
                }
            }
            Command::SetLocked { id, kind, locked } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Lock", std::slice::from_ref(&id));
                    match kind {
                        LockKind::Base => layer.locked = Some(locked),
                        LockKind::Transparency => layer.lock_transparency = Some(locked),
                        LockKind::Position => layer.lock_position = Some(locked),
                        LockKind::Rotation => layer.lock_rotation = Some(locked),
                    }
                    layer.dirty_rect = Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    });
                    self.layers = self.layers.replaced(pos, layer.clone());
                    self.finish_forward(_e);
                    Ok(vec![LayerChange::Upsert { layer }])
                } else {
                    Ok(Vec::new())
                }
            }
            Command::Rename { id, name } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Rename", std::slice::from_ref(&id));
                    layer.name = name.clone();
                    if layer.is_background == Some(true) {
                        // Explicit false, not None: the replica merge treats
                        // None as "no opinion" and keeps the old flags.
                        layer.is_background = Some(false);
                        layer.lock_position = Some(false);
                        layer.lock_rotation = Some(false);
                    }
                    layer.dirty_rect = Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    });
                    self.layers = self.layers.replaced(pos, layer.clone());
                    self.finish_forward(_e);
                    Ok(vec![LayerChange::Upsert { layer }])
                } else {
                    Ok(Vec::new())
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
                        Ok(Vec::new())
                    } else {
                        let Some(layer) = self.layers.get(pos).cloned() else {
                            return Ok(Vec::new());
                        };
                        let _e = self.begin_forward("Reorder", std::slice::from_ref(&id));
                        let removed = self.layers.removed(pos);
                        let clamped = to.min(removed.0.len());
                        self.layers = removed.insert_at(layer.clone(), clamped);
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
                            self.layers = without.insert_at(bg.clone(), without.0.len());
                        }
                        self.finish_forward(_e);
                        // Engine order, so the host reconciles the new stacking
                        // from a single delta.
                        Ok(self
                            .layers
                            .0
                            .iter()
                            .map(|l| LayerChange::Upsert {
                                layer: l.as_ref().clone(),
                            })
                            .collect())
                    }
                } else {
                    Ok(Vec::new())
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
                    layer.dirty_rect = Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    });
                    self.layers = self.layers.replaced(pos, layer.clone());
                    self.finish_forward(_e);
                    Ok(vec![LayerChange::Upsert { layer }])
                } else {
                    Ok(Vec::new())
                }
            }
            Command::SetBlendMode { id, mode } => {
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Blend Mode", std::slice::from_ref(&id));
                    layer.blend_mode = Some(mode);
                    layer.dirty_rect = Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    });
                    self.layers = self.layers.replaced(pos, layer.clone());
                    self.finish_forward(_e);
                    Ok(vec![LayerChange::Upsert { layer }])
                } else {
                    Ok(Vec::new())
                }
            }
            Command::SetLayerParams {
                id,
                shape_params,
                text_data,
            } => {
                // Both None is an invalid no-op: reject before mutation so a
                // meaningless command produces no history entry or DV bump.
                if shape_params.is_none() && text_data.is_none() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "setting layer parameters requires shapeParams or textData"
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
                    if let Some(p) = shape_params.clone() {
                        layer.shape_params = Some(p);
                    }
                    if let Some(t) = text_data.clone() {
                        layer.text_data = Some(t);
                    }
                    layer.dirty_rect = Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    });
                    self.layers = self.layers.replaced(pos, layer.clone());
                    self.finish_forward(_e);
                    Ok(vec![LayerChange::Upsert { layer }])
                } else {
                    Ok(Vec::new())
                }
            }
            Command::SetAdjustment { id, adjustment } => {
                // Some sets the adjustment and derives has_adjustments from the
                // channels; None clears both. Unknown id is a silent no-op.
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
                            layer.basic_adjustment = None;
                            layer.has_adjustments = Some(false);
                        }
                    }
                    layer.dirty_rect = Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    });
                    self.layers = self.layers.replaced(pos, layer.clone());
                    self.finish_forward(_e);
                    Ok(vec![LayerChange::Upsert { layer }])
                } else {
                    Ok(Vec::new())
                }
            }
            _ => unreachable!("non-metadata command reached metadata arm"),
        }
    }
}
