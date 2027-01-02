use super::*;
use crate::document::content::SelectionState;

impl DocumentCore {
    pub(super) fn apply_selection_or_transform_arm(
        &mut self,
        command: Command,
    ) -> Result<(), ProtocolError> {
        match command {
            // Selection rides whole-document snapshots: no history entry, while
            // the apply() tail still bumps the version.
            Command::SetSelection { selection } => {
                // Trust boundary: reject non-finite or negative-dimension geometry
                // before mutation. Finite fields can still overflow when corners
                // rotate, and the mask would reject those later as "empty".
                let bad = !selection.x.is_finite()
                    || !selection.y.is_finite()
                    || !selection.width.is_finite()
                    || !selection.height.is_finite()
                    || !selection.angle.is_finite()
                    || selection.width < 0.0
                    || selection.height < 0.0
                    || !selection_corners_are_finite(&selection);
                if bad {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "setSelection requires finite x/y/width/height/angle, finite rotated corners, and width/height >= 0".to_string(),
                    });
                }
                self.set_engine_selection(Some(selection));
            }
            Command::ClearSelection => {
                self.set_engine_selection(None);
            }
            Command::SelectAll => {
                // Reject before mutation if the host has not seeded dimensions.
                let Some((w, h)) = self.doc_size else {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "selectAll requires a seeded document (host must seed before select-all)".to_string(),
                    });
                };
                self.set_engine_selection(Some(SelectionState {
                    x: 0.0,
                    y: 0.0,
                    width: w,
                    height: h,
                    angle: 0.0,
                    shape: None,
                    inverted: None,
                }));
            }
            Command::InvertSelection => {
                // Mirrors the host op: with no selection, build SelectAll's
                // full-canvas rect (and error); otherwise toggle the flag.
                if let Some(mut sel) = self.selection.clone() {
                    sel.inverted = Some(!sel.inverted.unwrap_or(false));
                    self.set_engine_selection(Some(sel));
                } else {
                    let Some((w, h)) = self.doc_size else {
                        return Err(ProtocolError {
                            code: "E_INVALID".to_string(),
                            message: "invertSelection with no selection falls back to select-all, which requires a seeded document (host must seed before select-all)".to_string(),
                        });
                    };
                    self.set_engine_selection(Some(SelectionState {
                        x: 0.0,
                        y: 0.0,
                        width: w,
                        height: h,
                        angle: 0.0,
                        shape: None,
                        inverted: None,
                    }));
                }
            }
            Command::TransformLayer { id, transform } => {
                if !transform.x.is_finite()
                    || !transform.y.is_finite()
                    || !transform.scale_x.is_finite()
                    || !transform.scale_y.is_finite()
                    || !transform.rotation.is_finite()
                {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "TransformLayer values must be finite".to_string(),
                    });
                }
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    if let Some(reason) = super::batch::transform_lock_violation(&layer, &transform)
                    {
                        return Err(ProtocolError {
                            code: "E_INVALID".to_string(),
                            message: format!("TransformLayer on {id}: {reason}"),
                        });
                    }
                    let _e = self.begin_forward("Transform Layer");
                    let old_transform = layer.transform.clone();
                    layer.transform.x = transform.x;
                    layer.transform.y = transform.y;
                    layer.transform.scale_x = transform.scale_x;
                    layer.transform.scale_y = transform.scale_y;
                    layer.transform.rotation = transform.rotation;
                    // Additive Option fields: None leaves the flip unchanged.
                    if let Some(fh) = transform.flip_h {
                        layer.transform.flip_h = fh;
                    }
                    if let Some(fv) = transform.flip_v {
                        layer.transform.flip_v = fv;
                    }
                    let frame_size = crate::engine::canvas_transform::layer_frame_size(&layer);
                    if let Some(mask) = layer.mask.as_mut() {
                        crate::engine::mask::apply_linked_mask_transform_delta(
                            &old_transform,
                            &layer.transform,
                            frame_size,
                            mask,
                        );
                    }
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            Command::SetOpacity { id, opacity } => {
                if !opacity.is_finite() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "SetOpacity value must be finite".to_string(),
                    });
                }
                let clamped = opacity.clamp(0.0, 1.0);
                if let Some(pos) = self.layers.position_by_id(&id)
                    && let Some(mut layer) = self.layers.get(pos).cloned()
                {
                    let _e = self.begin_forward("Set Opacity");
                    layer.opacity = clamped;
                    self.layers = self.layers.replaced(pos, layer);
                    self.finish_forward(_e);
                }
            }
            _ => unreachable!("non-selection/transform command reached selection arm"),
        }
        Ok(())
    }
}

/// Corners of a clockwise-rotated selection rectangle. Each field can be finite
/// while a rotated corner overflows, so the guard checks what the mask uses.
fn selection_corners_are_finite(selection: &SelectionState) -> bool {
    let (sin, cos) = selection.angle.to_radians().sin_cos();
    let center_x = selection.x + selection.width / 2.0;
    let center_y = selection.y + selection.height / 2.0;
    let half_width = selection.width / 2.0;
    let half_height = selection.height / 2.0;
    [
        (-half_width, -half_height),
        (half_width, -half_height),
        (half_width, half_height),
        (-half_width, half_height),
    ]
    .iter()
    .all(|(dx, dy)| {
        (center_x + dx * cos - dy * sin).is_finite() && (center_y + dx * sin + dy * cos).is_finite()
    })
}
