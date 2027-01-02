// Whole-canvas rotate/flip: one history step, with an exact Background remap.
use super::*;
use crate::document::layer_params::TextBoxMode;
use crate::engine::canvas::{e_invalid, identity_transform, normalize_rotation};

/// Pixel half of a canvas transform, drained by `Document` after the command.
#[derive(Debug)]
pub(crate) struct CanvasTransformPlan {
    /// History seq, not an index: trimming may shift indices before the bake.
    pub(crate) entry_seq: u64,
    pub(crate) layer_id: String,
    pub(crate) op: CanvasTransform,
}

impl DocumentCore {
    pub(crate) fn apply_transform_canvas(
        &mut self,
        op: CanvasTransform,
    ) -> Result<(), ProtocolError> {
        let Some((width, height)) = self.doc_size else {
            return Ok(());
        };
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let swaps_axes = matches!(
            op,
            CanvasTransform::Rotate90Cw | CanvasTransform::Rotate90Ccw
        );
        let (new_width, new_height) = if swaps_axes {
            (height, width)
        } else {
            (width, height)
        };
        let center = (width / 2.0, height / 2.0);
        let new_center = (new_width / 2.0, new_height / 2.0);
        let mut updates = Vec::new();
        let mut backgrounds = Vec::new();
        let mut remapped_masks = Vec::new();
        for (index, layer) in self.layers.0.iter().enumerate() {
            let mut changed = layer.as_ref().clone();
            if let Some(mask) = changed.mask.as_mut() {
                if f64::from(mask.width) == width
                    && f64::from(mask.height) == height
                    && mask.transform == identity_transform()
                {
                    mask.transform = identity_transform();
                    mask.width = new_width.round() as u32;
                    mask.height = new_height.round() as u32;
                    remapped_masks.push((layer.id.clone(), op));
                } else {
                    let mw = f64::from(mask.width);
                    let mh = f64::from(mask.height);
                    let mask_center = (
                        mask.transform.x + mw * mask.transform.scale_x.abs() / 2.0,
                        mask.transform.y + mh * mask.transform.scale_y.abs() / 2.0,
                    );
                    let offset = (mask_center.0 - center.0, mask_center.1 - center.1);
                    let moved = match op {
                        CanvasTransform::Rotate90Cw => (-offset.1, offset.0),
                        CanvasTransform::Rotate90Ccw => (offset.1, -offset.0),
                        CanvasTransform::Rotate180 => (-offset.0, -offset.1),
                        CanvasTransform::FlipHorizontal => (-offset.0, offset.1),
                        CanvasTransform::FlipVertical => (offset.0, -offset.1),
                    };
                    let target_center = (new_center.0 + moved.0, new_center.1 + moved.1);
                    mask.transform.x += target_center.0 - mask_center.0;
                    mask.transform.y += target_center.1 - mask_center.1;
                    mask.transform.rotation = match op {
                        CanvasTransform::Rotate90Cw => {
                            normalize_rotation(mask.transform.rotation + 90.0)
                        }
                        CanvasTransform::Rotate90Ccw => {
                            normalize_rotation(mask.transform.rotation - 90.0)
                        }
                        CanvasTransform::Rotate180 => {
                            normalize_rotation(mask.transform.rotation + 180.0)
                        }
                        CanvasTransform::FlipHorizontal => {
                            mask.transform.flip_h = !mask.transform.flip_h;
                            normalize_rotation(-mask.transform.rotation)
                        }
                        CanvasTransform::FlipVertical => {
                            mask.transform.flip_v = !mask.transform.flip_v;
                            normalize_rotation(-mask.transform.rotation)
                        }
                    };
                    if ![mask.transform.x, mask.transform.y, mask.transform.rotation]
                        .iter()
                        .all(|value| value.is_finite())
                    {
                        return Err(e_invalid(
                            "transformCanvas would place a layer mask at a non-finite coordinate",
                        ));
                    }
                }
            }
            // Only a Background that still spans the canvas is the canonical
            // identity buffer; a Resize Canvas may have left it smaller, and
            // then it orbits like any other layer.
            if layer.is_background == Some(true)
                && layer.layer_type == LayerType::Raster
                && layer.width == width
                && layer.height == height
                && layer.transform == identity_transform()
            {
                changed.transform = identity_transform();
                changed.width = new_width;
                changed.height = new_height;
                backgrounds.push((layer.id.clone(), op));
                updates.push((index, changed));
                continue;
            }
            let (frame_width, frame_height) = layer_frame_size(layer);
            let scale_x = layer.transform.scale_x;
            let scale_y = layer.transform.scale_y;
            let layer_center = (
                layer.transform.x + frame_width * scale_x.abs() / 2.0,
                layer.transform.y + frame_height * scale_y.abs() / 2.0,
            );
            let offset = (layer_center.0 - center.0, layer_center.1 - center.1);
            let moved = match op {
                CanvasTransform::Rotate90Cw => (-offset.1, offset.0),
                CanvasTransform::Rotate90Ccw => (offset.1, -offset.0),
                CanvasTransform::Rotate180 => (-offset.0, -offset.1),
                CanvasTransform::FlipHorizontal => (-offset.0, offset.1),
                CanvasTransform::FlipVertical => (offset.0, -offset.1),
            };
            let target_center = (new_center.0 + moved.0, new_center.1 + moved.1);
            changed.transform.x += target_center.0 - layer_center.0;
            changed.transform.y += target_center.1 - layer_center.1;
            changed.transform.rotation = match op {
                CanvasTransform::Rotate90Cw => normalize_rotation(layer.transform.rotation + 90.0),
                CanvasTransform::Rotate90Ccw => normalize_rotation(layer.transform.rotation - 90.0),
                CanvasTransform::Rotate180 => normalize_rotation(layer.transform.rotation + 180.0),
                CanvasTransform::FlipHorizontal => {
                    changed.transform.flip_h = !layer.transform.flip_h;
                    normalize_rotation(-layer.transform.rotation)
                }
                CanvasTransform::FlipVertical => {
                    changed.transform.flip_v = !layer.transform.flip_v;
                    normalize_rotation(-layer.transform.rotation)
                }
            };
            if ![
                changed.transform.x,
                changed.transform.y,
                changed.transform.rotation,
            ]
            .iter()
            .all(|value| value.is_finite())
            {
                return Err(e_invalid(
                    "transformCanvas would place a layer at a non-finite coordinate",
                ));
            }
            updates.push((index, changed));
        }
        let label = match op {
            CanvasTransform::FlipHorizontal | CanvasTransform::FlipVertical => "Flip Canvas",
            _ => "Rotate Canvas",
        };
        let entry = self.begin_forward(label);
        let entry_seq = self.entries[entry].seq;
        for (index, changed) in updates {
            self.layers = self.layers.replaced(index, changed);
        }
        self.doc_size = Some((new_width, new_height));
        self.set_engine_selection(None);
        for (layer_id, op) in backgrounds {
            self.pending_canvas_transform.push(CanvasTransformPlan {
                entry_seq,
                layer_id,
                op,
            });
        }
        for (layer_id, op) in remapped_masks {
            self.pending_mask_ops
                .push(crate::engine::mask::PendingMaskOp::RemapCanvas {
                    entry_seq,
                    layer_id,
                    op,
                });
        }
        self.finish_forward(entry);
        Ok(())
    }
}

/// The layer's true frame: shape rect, text Area box or Point ink, else the
/// stored bitmap size.
pub(crate) fn layer_frame_size(layer: &PtzLayer) -> (f64, f64) {
    match layer.layer_type {
        LayerType::Shape => layer
            .shape_params
            .as_ref()
            .map(|params| (params.width, params.height))
            .unwrap_or((layer.width, layer.height)),
        LayerType::Text => layer
            .text_data
            .as_ref()
            .map(|data| match data.box_mode {
                TextBoxMode::Area => (data.box_width.max(1.0), data.box_height.max(1.0)),
                TextBoxMode::Point => {
                    crate::render::rasterize_text_preview(data, Some(crate::INTER))
                        .map(|(width, height, _)| (f64::from(width), f64::from(height)))
                        .unwrap_or((layer.width, layer.height))
                }
            })
            .unwrap_or((layer.width, layer.height)),
        _ => (layer.width, layer.height),
    }
}

/// Exact integer remap of a row-major RGBA buffer, with the output dimensions.
pub(crate) fn remap_pixels(
    source: &[u8],
    width: u32,
    height: u32,
    op: CanvasTransform,
) -> (u32, u32, Vec<u8>) {
    let (new_width, new_height) = match op {
        CanvasTransform::Rotate90Cw | CanvasTransform::Rotate90Ccw => (height, width),
        _ => (width, height),
    };
    let mut out = vec![0u8; new_width as usize * new_height as usize * 4];
    let source_row_bytes = width as usize * 4;
    let row_bytes = new_width as usize * 4;
    // Gather by destination row: the map is a bijection, so the result matches
    // the old scatter byte for byte while each band owns disjoint output rows.
    crate::raster::parallel::map_row_bands(&mut out, row_bytes, |first_row, band| {
        for (row, row_data) in band.chunks_mut(row_bytes).enumerate() {
            let new_y = (first_row + row) as u32;
            for new_x in 0..new_width {
                let (x, y) = match op {
                    CanvasTransform::Rotate90Cw => (new_y, height - 1 - new_x),
                    CanvasTransform::Rotate90Ccw => (width - 1 - new_y, new_x),
                    CanvasTransform::Rotate180 => (width - 1 - new_x, height - 1 - new_y),
                    CanvasTransform::FlipHorizontal => (width - 1 - new_x, new_y),
                    CanvasTransform::FlipVertical => (new_x, height - 1 - new_y),
                };
                let from = y as usize * source_row_bytes + x as usize * 4;
                let to = new_x as usize * 4;
                if let (Some(src), Some(dst)) =
                    (source.get(from..from + 4), row_data.get_mut(to..to + 4))
                {
                    dst.copy_from_slice(src);
                }
            }
        }
    });
    (new_width, new_height, out)
}
