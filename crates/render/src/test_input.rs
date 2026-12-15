//! Map-backed [`RenderInput`] for the compositing tests.
//!
//! The compositor reads pixels through the trait, so a test of blend modes or
//! transforms does not need a document store. The store-backed path keeps its own
//! proof in `photrez-core`:
//! `engine::tests::structural::rasterized_layers_composite_from_the_store`.

use crate::input::{RenderInput, RenderLayerPixels, RenderLayerTiles};
use photrez_raster::state_node::TileGrid;
use std::collections::HashMap;

/// One layer's committed buffer: width, height, then `width*height*4` RGBA bytes.
type LayerBuffer = (u32, u32, Vec<u8>);

/// The layers of one composited document, keyed by layer id.
type Layers = HashMap<String, LayerBuffer>;

#[derive(Default)]
pub(crate) struct MapInput {
    layers: Layers,
}

impl MapInput {
    /// Mirrors the store's rule that a buffer is exactly `width*height*4` RGBA
    /// bytes, so a test that seeds a wrong-sized buffer still fails here rather
    /// than silently compositing a short row.
    pub(crate) fn add_layer(
        &mut self,
        layer_id: &str,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let expected = width as usize * height as usize * 4;
        if bytes.len() != expected {
            return Err(format!(
                "layer {layer_id} buffer is {} bytes, expected {expected}",
                bytes.len()
            ));
        }
        self.layers
            .insert(layer_id.to_string(), (width, height, bytes));
        Ok(())
    }
}

impl RenderInput for MapInput {
    fn layer_pixels(&self, layer_id: &str) -> Option<RenderLayerPixels<'_>> {
        let (width, height, pixels) = self.layers.get(layer_id)?;
        Some(RenderLayerPixels {
            width: *width,
            height: *height,
            pixels: pixels.as_slice(),
        })
    }
}

/// The same layers stored as sparse tile grids, so a test can prove the
/// tile-native path produces the row-major path's exact bytes.
#[derive(Default)]
pub(crate) struct GridInput {
    layers: HashMap<String, (TileGrid, u32)>,
}

impl GridInput {
    pub(crate) fn add_layer(
        &mut self,
        layer_id: &str,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        self.add_layer_at_lod(layer_id, width, height, bytes, 0)
    }

    /// Store canonical `width x height` bytes and report the grid at `lod`.
    pub(crate) fn add_layer_at_lod(
        &mut self,
        layer_id: &str,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
        lod: u32,
    ) -> Result<(), String> {
        let expected = width as usize * height as usize * 4;
        if bytes.len() != expected {
            return Err(format!(
                "layer {layer_id} buffer is {} bytes, expected {expected}",
                bytes.len()
            ));
        }
        self.layers.insert(
            layer_id.to_string(),
            (TileGrid::from_row_major(width, height, &bytes), lod),
        );
        Ok(())
    }
}

impl RenderInput for GridInput {
    fn layer_pixels(&self, _layer_id: &str) -> Option<RenderLayerPixels<'_>> {
        None
    }

    fn layer_tiles(&self, layer_id: &str) -> Option<RenderLayerTiles<'_>> {
        let (grid, lod) = self.layers.get(layer_id)?;
        Some(RenderLayerTiles {
            width: grid.mip_width(*lod),
            height: grid.mip_height(*lod),
            grid,
            lod: *lod,
        })
    }
}
