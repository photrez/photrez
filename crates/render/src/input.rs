//! The read-only pixel source the compositor draws from.
//!
//! `photrez-core` implements [`RenderInput`] for its document owner. Compositing
//! takes this instead of the owner so the render path holds no document store,
//! no history, and no way to mutate a canonical buffer.

use photrez_raster::state_node::TileGrid;

/// One layer's canonical pixels, as the compositor reads them.
pub struct RenderLayerPixels<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

/// One layer's canonical pixels as a sparse 256 px tile grid. A `None` tile is
/// all-zero transparent, so the compositor skips it without reading bytes.
pub struct RenderLayerTiles<'a> {
    pub width: u32,
    pub height: u32,
    pub grid: &'a TileGrid,
}

/// A document-space region of one layer supplied by a live edit. The
/// compositor uses it in place of the canonical buffer inside the region, so
/// an in-progress stroke can composite with every other layer.
pub struct RenderLayerRegion<'a> {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

/// Where compositing gets its layer bytes. The borrow lives as long as the
/// input, so a composite reads the committed buffer without copying it.
pub trait RenderInput {
    /// The committed pixels of one layer as a contiguous buffer, or `None` when
    /// that layer has no row-major buffer.
    fn layer_pixels(&self, layer_id: &str) -> Option<RenderLayerPixels<'_>>;

    /// The committed pixels of one layer as sparse tiles. The default returns
    /// `None`, so every existing input keeps the row-major path.
    fn layer_tiles(&self, layer_id: &str) -> Option<RenderLayerTiles<'_>> {
        let _ = layer_id;
        None
    }

    /// Optional document-space region override for one layer. The default
    /// returns `None`, so every existing input keeps the whole-layer path.
    fn layer_region(
        &self,
        layer_id: &str,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Option<RenderLayerRegion<'_>> {
        let _ = (layer_id, x, y, width, height);
        None
    }
}
