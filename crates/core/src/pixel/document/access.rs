use super::Document;
use crate::document::content::{DocumentView, LayerType, PtzDocumentContent};
use crate::raster::layer::PixelLayer;
use crate::raster::state_node::StateNode;
use std::collections::HashSet;
use std::sync::Arc;

pub(super) fn validate_layer_pixels(
    width: u32,
    height: u32,
    byte_len: usize,
) -> Result<(), String> {
    if (width == 0) != (height == 0) {
        return Err("invalid pixel dimensions".to_string());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "pixel buffer size overflow".to_string())?;
    if byte_len != expected {
        return Err("pixel buffer size mismatch".to_string());
    }
    Ok(())
}

impl Document {
    /// Seed the engine from validated content.
    ///
    /// The document keeps the identity it already has: a second seed with a
    /// different id is refused, as is a layer set that does not match the
    /// canonical raster membership.
    pub fn seed(&mut self, content: PtzDocumentContent) -> Result<(), String> {
        self.validate_seed(&content)?;
        self.history.seed_ptz(content);
        Ok(())
    }

    fn validate_seed(&self, content: &PtzDocumentContent) -> Result<(), String> {
        let current_id = self.history.view().id;
        if content.id.is_empty() || (!current_id.is_empty() && content.id != current_id) {
            return Err("document id mismatch".to_string());
        }

        let mut layer_ids = HashSet::with_capacity(content.layers.len());
        let mut raster_ids = HashSet::with_capacity(content.layers.len());
        for layer in &content.layers {
            if layer.id.is_empty() || !layer_ids.insert(layer.id.as_str()) {
                return Err(format!("invalid or duplicate layer id: {}", layer.id));
            }
            // A font size above the renderer's glyph bound would fail composition
            // on reopen, so refuse it at seed.
            if matches!(&layer.layer_type, LayerType::Text)
                && let Some(data) = &layer.text_data
                && !data.content.is_empty()
            {
                let font_px = data.font_size as f32;
                if !data.font_size.is_finite()
                    || !font_px.is_finite()
                    || font_px <= 0.0
                    || font_px > crate::render::MAX_GLYPH_FONT_PX
                {
                    return Err(format!(
                        "text layer font size the renderer cannot rasterize: {}",
                        layer.id
                    ));
                }
            }
            if matches!(&layer.layer_type, LayerType::Raster) {
                let pixels = self
                    .layers
                    .get(&layer.id)
                    .ok_or_else(|| format!("pixel layer not initialized: {}", layer.id))?;
                if pixels.grid().width() != pixels.width || pixels.grid().height() != pixels.height
                {
                    return Err(format!("pixel dimensions mismatch: {}", layer.id));
                }
                if layer.width != f64::from(pixels.width)
                    || layer.height != f64::from(pixels.height)
                {
                    return Err(format!("pixel dimensions mismatch: {}", layer.id));
                }
                raster_ids.insert(layer.id.as_str());
            }
        }

        if self.layers.len() != raster_ids.len()
            || self
                .layers
                .keys()
                .any(|layer_id| !raster_ids.contains(layer_id.as_str()))
        {
            return Err("pixel layer membership mismatch".to_string());
        }
        Ok(())
    }

    /// Borrow the live document content.
    pub fn view(&self) -> DocumentView<'_> {
        self.history.view()
    }

    /// Seed a layer's canonical buffer.
    pub fn add_layer(
        &mut self,
        layer_id: &str,
        w: u32,
        h: u32,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        validate_layer_pixels(w, h, bytes.len())?;
        self.init_layer(layer_id, w, h, bytes);
        Ok(())
    }

    /// Seed a blank layer: zero tiles, so a 6.9K layer allocates no pixel bytes.
    pub fn add_empty_layer(&mut self, layer_id: &str, w: u32, h: u32) {
        self.layers
            .insert(layer_id.to_string(), PixelLayer::new_sparse(w, h));
        self.history.invalidate_layer(layer_id);
    }

    /// Seed a layer by sharing an existing immutable state: O(1), no byte copy.
    pub fn add_layer_state(&mut self, layer_id: &str, w: u32, h: u32, state: Arc<StateNode>) {
        self.layers
            .insert(layer_id.to_string(), PixelLayer::from_state(w, h, state));
        self.history.invalidate_layer(layer_id);
    }

    pub fn get_layer(&self, layer_id: &str) -> Option<&PixelLayer> {
        self.layers.get(layer_id)
    }

    #[cfg(test)]
    pub fn get_layer_mut(&mut self, layer_id: &str) -> Option<&mut PixelLayer> {
        self.layers.get_mut(layer_id)
    }

    pub fn get_epoch(&self, layer_id: &str) -> Result<u64, String> {
        self.get_layer(layer_id)
            .map(|l| l.epoch())
            .ok_or_else(|| format!("layer not initialized: {layer_id}"))
    }

    pub fn add_mask_layer(&mut self, layer_id: &str, width: u32, height: u32, default_value: u8) {
        self.masks.insert(
            layer_id.to_owned(),
            crate::raster::MaskLayer::new(width, height, default_value),
        );
    }

    pub fn add_mask_from_row_major(
        &mut self,
        layer_id: &str,
        width: u32,
        height: u32,
        default_value: u8,
        bytes: &[u8],
    ) -> Result<(), String> {
        let layer = crate::raster::MaskLayer::from_row_major(width, height, default_value, bytes)
            .ok_or_else(|| "mask buffer size mismatch".to_owned())?;
        self.masks.insert(layer_id.to_owned(), layer);
        Ok(())
    }

    pub fn add_mask_state(
        &mut self,
        layer_id: &str,
        state: Arc<crate::raster::mask::MaskStateNode>,
    ) {
        self.masks.insert(
            layer_id.to_owned(),
            crate::raster::MaskLayer::from_state(state),
        );
    }

    pub fn get_mask(&self, layer_id: &str) -> Option<&crate::raster::MaskLayer> {
        self.masks.get(layer_id)
    }

    pub fn remove_mask(&mut self, layer_id: &str) {
        self.masks.remove(layer_id);
    }

    pub fn apply_mask_patch(
        &mut self,
        layer_id: &str,
        patch: crate::raster::mask::MaskPatch,
        label: &str,
    ) -> Result<crate::wire::command::DocumentVersion, crate::protocol::ProtocolError> {
        let err = |message: String| crate::protocol::ProtocolError {
            code: "E_INVALID".to_owned(),
            message,
        };
        let pos = self
            .history
            .layers
            .position_by_id(layer_id)
            .ok_or_else(|| err(format!("layer {layer_id} not found")))?;
        let Some(layer_meta) = self.history.layers.get(pos) else {
            return Err(err(format!("layer {layer_id} not found")));
        };
        if layer_meta.locked {
            return Err(err(format!("layer {layer_id} is locked")));
        }
        let Some(mask_meta) = &layer_meta.mask else {
            return Err(err(format!("layer {layer_id} has no mask")));
        };
        if !self.masks.contains_key(layer_id) {
            self.masks.insert(
                layer_id.to_owned(),
                crate::raster::MaskLayer::new(
                    mask_meta.width,
                    mask_meta.height,
                    mask_meta.default_value,
                ),
            );
        }
        let Some(mask_layer) = self.masks.get_mut(layer_id) else {
            return Err(err(format!("mask for layer {layer_id} not found")));
        };
        let next_epoch = mask_layer.epoch() + 1;
        let (before, after) = mask_layer
            .cow_patch(&patch, next_epoch)
            .ok_or_else(|| err("invalid or out-of-bounds mask patch".to_owned()))?;
        mask_layer.bump_epoch();
        let version = self
            .history
            .apply_mask_patch_entry(layer_id, before, after, label);
        self.gc_unreachable_layers();
        Ok(version)
    }

    pub fn write_mask_region(
        &mut self,
        layer_id: &str,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        data: Vec<u8>,
    ) -> Result<crate::wire::command::DocumentVersion, crate::protocol::ProtocolError> {
        self.apply_mask_patch(
            layer_id,
            crate::raster::mask::MaskPatch::new(x, y, w, h, data),
            "Edit Layer Mask",
        )
    }
}

impl crate::render::input::RenderInput for Document {
    /// The sparse canonical grid is the whole byte source; there is no
    /// row-major mirror to hand out.
    fn layer_pixels(&self, _layer_id: &str) -> Option<crate::render::input::RenderLayerPixels<'_>> {
        None
    }

    /// The committed tiles of one layer: the render path's whole view, with no
    /// access to the mutable store or history.
    fn layer_tiles(&self, layer_id: &str) -> Option<crate::render::input::RenderLayerTiles<'_>> {
        let layer = self.layers.get(layer_id)?;
        Some(crate::render::input::RenderLayerTiles {
            width: layer.width,
            height: layer.height,
            grid: layer.grid(),
            lod: 0,
        })
    }

    fn layer_mask(&self, layer_id: &str) -> Option<crate::render::input::RenderLayerMask<'_>> {
        let mask = self.masks.get(layer_id)?;
        Some(crate::render::input::RenderLayerMask { grid: mask.grid() })
    }
}
