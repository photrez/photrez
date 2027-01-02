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

pub(crate) fn apply_linked_mask_transform_delta(
    old_layer: &Transform2D,
    new_layer: &Transform2D,
    mask: &mut LayerMaskMeta,
) {
    if !mask.linked {
        return;
    }
    mask.transform.x += new_layer.x - old_layer.x;
    mask.transform.y += new_layer.y - old_layer.y;
    if old_layer.scale_x != 0.0 && old_layer.scale_x.is_finite() {
        mask.transform.scale_x *= new_layer.scale_x / old_layer.scale_x;
    }
    if old_layer.scale_y != 0.0 && old_layer.scale_y.is_finite() {
        mask.transform.scale_y *= new_layer.scale_y / old_layer.scale_y;
    }
    mask.transform.rotation =
        normalize_rotation(mask.transform.rotation + (new_layer.rotation - old_layer.rotation));
    if new_layer.flip_h != old_layer.flip_h {
        mask.transform.flip_h = !mask.transform.flip_h;
    }
    if new_layer.flip_v != old_layer.flip_v {
        mask.transform.flip_v = !mask.transform.flip_v;
    }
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
