use super::*;
use crate::document::content::{LayerMaskMeta, LayerType, Transform2D};
use crate::engine::canvas::{e_invalid, identity_transform, normalize_rotation};

#[derive(Debug)]
pub(crate) enum PendingMaskOp {
    Create {
        entry_seq: u64,
        layer_id: String,
        width: u32,
        height: u32,
        default_value: u8,
    },
    Remove {
        entry_seq: u64,
        layer_id: String,
    },
    Clone {
        entry_seq: u64,
        src_id: String,
        dst_id: String,
    },
    ApplyToRaster {
        entry_seq: u64,
        layer_id: String,
        mask_meta: LayerMaskMeta,
        layer_transform: Transform2D,
        pixels: Option<RasterizePixels>,
    },
    Crop {
        entry_seq: u64,
        layer_id: String,
        crop_x: i64,
        crop_y: i64,
        width: u32,
        height: u32,
    },
    RemapCanvas {
        entry_seq: u64,
        layer_id: String,
        op: CanvasTransform,
    },
}

/// Apply a layer transform delta to a linked mask around the layer's pivot.
pub fn apply_linked_mask_transform_delta(
    old_layer: &Transform2D,
    new_layer: &Transform2D,
    frame_size: (f64, f64),
    mask: &mut LayerMaskMeta,
) {
    if !mask.linked {
        return;
    }
    let (lw, lh) = frame_size;
    let mw = f64::from(mask.width);
    let mh = f64::from(mask.height);
    let old_cx = old_layer.x + (lw * old_layer.scale_x.abs()) / 2.0;
    let old_cy = old_layer.y + (lh * old_layer.scale_y.abs()) / 2.0;
    let new_cx = new_layer.x + (lw * new_layer.scale_x.abs()) / 2.0;
    let new_cy = new_layer.y + (lh * new_layer.scale_y.abs()) / 2.0;
    let old_sx = old_layer.scale_x * if old_layer.flip_h { -1.0 } else { 1.0 };
    let old_sy = old_layer.scale_y * if old_layer.flip_v { -1.0 } else { 1.0 };
    let new_sx = new_layer.scale_x * if new_layer.flip_h { -1.0 } else { 1.0 };
    let new_sy = new_layer.scale_y * if new_layer.flip_v { -1.0 } else { 1.0 };
    let rel_sx = if old_sx != 0.0 && old_sx.is_finite() {
        new_sx / old_sx
    } else {
        1.0
    };
    let rel_sy = if old_sy != 0.0 && old_sy.is_finite() {
        new_sy / old_sy
    } else {
        1.0
    };
    let mask_cx = mask.transform.x + (mw * mask.transform.scale_x.abs()) / 2.0;
    let mask_cy = mask.transform.y + (mh * mask.transform.scale_y.abs()) / 2.0;
    let (old_sin, old_cos) = old_layer.rotation.to_radians().sin_cos();
    let (new_sin, new_cos) = new_layer.rotation.to_radians().sin_cos();
    let rx = mask_cx - old_cx;
    let ry = mask_cy - old_cy;
    let ux = (rx * old_cos + ry * old_sin) * rel_sx;
    let uy = (-rx * old_sin + ry * old_cos) * rel_sy;
    let next_mask_cx = new_cx + ux * new_cos - uy * new_sin;
    let next_mask_cy = new_cy + ux * new_sin + uy * new_cos;
    let next_scale_x = mask.transform.scale_x * rel_sx.abs();
    let next_scale_y = mask.transform.scale_y * rel_sy.abs();
    let next_x = next_mask_cx - (mw * next_scale_x.abs()) / 2.0;
    let next_y = next_mask_cy - (mh * next_scale_y.abs()) / 2.0;
    let next_rotation =
        normalize_rotation(mask.transform.rotation + (new_layer.rotation - old_layer.rotation));
    if ![next_x, next_y, next_scale_x, next_scale_y, next_rotation]
        .iter()
        .all(|value| value.is_finite())
    {
        return;
    }
    mask.transform.x = next_x;
    mask.transform.y = next_y;
    mask.transform.scale_x = next_scale_x;
    mask.transform.scale_y = next_scale_y;
    mask.transform.rotation = next_rotation;
    if rel_sx < 0.0 {
        mask.transform.flip_h = !mask.transform.flip_h;
    }
    if rel_sy < 0.0 {
        mask.transform.flip_v = !mask.transform.flip_v;
    }
}

/// Rendered frame size used as the layer's transform pivot for linked masks.
pub(crate) fn mask_pivot_frame_size(layer: &PtzLayer) -> (f64, f64) {
    if matches!(layer.layer_type, LayerType::Shape) {
        return layer
            .shape_params
            .as_ref()
            .and_then(crate::render::shape_raster_dimensions)
            .map(|(w, h)| (f64::from(w), f64::from(h)))
            .unwrap_or((layer.width, layer.height));
    }
    crate::engine::canvas_transform::layer_frame_size(layer)
}

impl DocumentCore {
    pub(crate) fn apply_add_layer_mask(
        &mut self,
        id: &str,
        default_value: u8,
    ) -> Result<(), ProtocolError> {
        let pos = self
            .layers
            .position_by_id(id)
            .ok_or_else(|| e_invalid(&format!("addLayerMask found no layer with id {id}")))?;
        let Some(mut layer) = self.layers.get(pos).cloned() else {
            return Err(e_invalid(&format!(
                "addLayerMask found no layer with id {id}"
            )));
        };
        if layer.locked {
            return Err(e_invalid(&format!("addLayerMask target {id} is locked")));
        }
        if layer.mask.is_some() {
            return Err(e_invalid(&format!("layer {id} already has a mask")));
        }
        let Some((doc_w, doc_h)) = self.doc_size else {
            return Err(e_invalid("addLayerMask requires a seeded document size"));
        };
        if !doc_w.is_finite()
            || !doc_h.is_finite()
            || doc_w < 1.0
            || doc_h < 1.0
            || doc_w > 16_384.0
            || doc_h > 16_384.0
        {
            return Err(e_invalid("addLayerMask document dimensions are invalid"));
        }
        let width = doc_w.round() as u32;
        let height = doc_h.round() as u32;
        layer.mask = Some(LayerMaskMeta {
            enabled: true,
            inverted: false,
            linked: true,
            default_value,
            width,
            height,
            transform: identity_transform(),
        });
        let entry = self.begin_forward("Add Layer Mask");
        let entry_seq = self.entries[entry].seq;
        self.layers = self.layers.replaced(pos, layer);
        self.pending_mask_ops.push(PendingMaskOp::Create {
            entry_seq,
            layer_id: id.to_owned(),
            width,
            height,
            default_value,
        });
        self.finish_forward(entry);
        Ok(())
    }

    pub(crate) fn apply_remove_layer_mask(&mut self, id: &str) -> Result<(), ProtocolError> {
        let pos = self
            .layers
            .position_by_id(id)
            .ok_or_else(|| e_invalid(&format!("removeLayerMask found no layer with id {id}")))?;
        let Some(mut layer) = self.layers.get(pos).cloned() else {
            return Err(e_invalid(&format!(
                "removeLayerMask found no layer with id {id}"
            )));
        };
        if layer.locked {
            return Err(e_invalid(&format!("removeLayerMask target {id} is locked")));
        }
        if layer.mask.is_none() {
            return Err(e_invalid(&format!("layer {id} has no mask")));
        }
        layer.mask = None;
        let entry = self.begin_forward("Remove Layer Mask");
        let entry_seq = self.entries[entry].seq;
        self.layers = self.layers.replaced(pos, layer);
        self.pending_mask_ops.push(PendingMaskOp::Remove {
            entry_seq,
            layer_id: id.to_owned(),
        });
        self.finish_forward(entry);
        Ok(())
    }

    pub(crate) fn apply_set_layer_mask_flags(
        &mut self,
        id: &str,
        enabled: Option<bool>,
        inverted: Option<bool>,
        linked: Option<bool>,
    ) -> Result<(), ProtocolError> {
        if enabled.is_none() && inverted.is_none() && linked.is_none() {
            return Err(e_invalid(
                "setLayerMaskFlags requires at least one flag to update",
            ));
        }
        let pos = self
            .layers
            .position_by_id(id)
            .ok_or_else(|| e_invalid(&format!("setLayerMaskFlags found no layer with id {id}")))?;
        let Some(mut layer) = self.layers.get(pos).cloned() else {
            return Err(e_invalid(&format!(
                "setLayerMaskFlags found no layer with id {id}"
            )));
        };
        if layer.locked {
            return Err(e_invalid(&format!(
                "setLayerMaskFlags target {id} is locked"
            )));
        }
        let Some(mask) = layer.mask.as_mut() else {
            return Err(e_invalid(&format!("layer {id} has no mask")));
        };
        let next_enabled = enabled.unwrap_or(mask.enabled);
        let next_inverted = inverted.unwrap_or(mask.inverted);
        let next_linked = linked.unwrap_or(mask.linked);
        if next_enabled == mask.enabled
            && next_inverted == mask.inverted
            && next_linked == mask.linked
        {
            return Ok(());
        }
        mask.enabled = next_enabled;
        mask.inverted = next_inverted;
        mask.linked = next_linked;
        let entry = self.begin_forward("Update Layer Mask");
        self.layers = self.layers.replaced(pos, layer);
        self.finish_forward(entry);
        Ok(())
    }

    pub(crate) fn apply_set_clipping_mask(
        &mut self,
        id: &str,
        clipped: bool,
    ) -> Result<(), ProtocolError> {
        let pos = self
            .layers
            .position_by_id(id)
            .ok_or_else(|| e_invalid(&format!("setClippingMask found no layer with id {id}")))?;
        let Some(mut layer) = self.layers.get(pos).cloned() else {
            return Err(e_invalid(&format!(
                "setClippingMask found no layer with id {id}"
            )));
        };
        if layer.locked {
            return Err(e_invalid(&format!("setClippingMask target {id} is locked")));
        }
        if clipped && layer.is_background == Some(true) {
            return Err(e_invalid("background layer cannot be a clipping mask"));
        }
        let next = if clipped { Some(true) } else { None };
        if layer.clipping_mask == next {
            return Ok(());
        }
        layer.clipping_mask = next;
        let entry = self.begin_forward("Set Clipping Mask");
        self.layers = self.layers.replaced(pos, layer);
        self.finish_forward(entry);
        Ok(())
    }

    pub(crate) fn apply_apply_layer_mask(
        &mut self,
        id: &str,
        pixels: Option<RasterizePixels>,
    ) -> Result<(), ProtocolError> {
        let pos = self
            .layers
            .position_by_id(id)
            .ok_or_else(|| e_invalid(&format!("applyLayerMask found no layer with id {id}")))?;
        let Some(mut layer) = self.layers.get(pos).cloned() else {
            return Err(e_invalid(&format!(
                "applyLayerMask found no layer with id {id}"
            )));
        };
        if layer.locked {
            return Err(e_invalid(&format!("applyLayerMask target {id} is locked")));
        }
        if !matches!(layer.layer_type, LayerType::Raster) {
            return Err(e_invalid("applyLayerMask requires a raster layer"));
        }
        if let Some(px) = pixels.as_ref() {
            if !px.width.is_finite()
                || !px.height.is_finite()
                || px.width < 1.0
                || px.height < 1.0
                || px.width.fract() != 0.0
                || px.height.fract() != 0.0
                || px.width > 16_384.0
                || px.height > 16_384.0
            {
                return Err(e_invalid(
                    "applyLayerMask pixel dimensions must be integral within 1..=16384",
                ));
            }
            if px.width != layer.width || px.height != layer.height {
                return Err(e_invalid(
                    "applyLayerMask pixel dimensions do not match the target layer",
                ));
            }
            let expected_len = (px.width as usize)
                .checked_mul(px.height as usize)
                .and_then(|n| n.checked_mul(4));
            if expected_len != Some(px.rgba.len()) {
                return Err(e_invalid(
                    "applyLayerMask rgba length does not match layer dimensions",
                ));
            }
        }
        let Some(mask_meta) = layer.mask.take() else {
            return Err(e_invalid(&format!("layer {id} has no mask")));
        };
        let layer_transform = layer.transform.clone();
        let entry = self.begin_forward("Apply Layer Mask");
        let entry_seq = self.entries[entry].seq;
        self.layers = self.layers.replaced(pos, layer);
        self.pending_mask_ops.push(PendingMaskOp::ApplyToRaster {
            entry_seq,
            layer_id: id.to_owned(),
            mask_meta,
            layer_transform,
            pixels,
        });
        self.finish_forward(entry);
        Ok(())
    }
}
