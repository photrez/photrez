//! CPU compositing: the document-to-pixels entry point plus the shape and text
//! rasterizers behind it.
//!
//! `compositor` is the single entry point a host calls; shape and text stay
//! implementation details. The package reads pixels through [`RenderInput`] and
//! never names a document owner or a history type, so it holds
//! no document state: `photrez-core` owns that and implements the input for its
//! registry. It depends only on `photrez-document` and `photrez-raster`.

pub mod compositor;
pub mod input;
pub(crate) mod shape;
pub(crate) mod text;

// Map-backed input for the compositing tests.
#[cfg(test)]
mod test_input;

pub use input::{
    RenderInput, RenderLayerMask, RenderLayerPixels, RenderLayerRegion, RenderLayerTiles,
};
#[doc(hidden)]
pub use text::reset_font_cache_for_test;
pub use text::{
    MAX_GLYPH_FONT_PX, TextLineMetrics, available_font_families, layout_text, layout_text_scaled,
    measure_text_bounds,
};

/// Rasterize one text layer for the editor's live typing preview.
///
/// The text tool paints the session buffer through the same rasterizer the
/// committed layer uses, so the overlay is WYSIWYG and matches the document
/// raster while the buffer lives only in UI state. The host pushes the result
/// as a canvas preview patch; no history entry is recorded.
pub fn rasterize_text_preview(
    data: &photrez_document::layer_params::TextData,
    font_data: Option<&[u8]>,
) -> Option<(u32, u32, Vec<u8>)> {
    text::rasterize_text(data, font_data, 1.0)
        .ok()
        .map(|bitmap| (bitmap.width, bitmap.height, bitmap.pixels))
}

/// Rasterize one shape layer's params — the host-side half of
/// `RasterizeLayer`'s pixel materialization (the shape rasterizer stays an
/// implementation detail; the compositor is the normal document-to-pixels
/// entry point, but a rasterize command must carry the buffer itself).
pub fn rasterize_shape_preview(
    params: &photrez_document::layer_params::ShapeParams,
) -> Option<(u32, u32, Vec<u8>)> {
    shape::rasterize_shape(params)
        .ok()
        .map(|bitmap| (bitmap.width, bitmap.height, bitmap.pixels))
}

/// [`rasterize_shape_preview`] at a display scale, for drag previews: the
/// caller paints the smaller bitmap stretched over the document rectangle.
pub fn rasterize_shape_preview_scaled(
    params: &photrez_document::layer_params::ShapeParams,
    scale: f64,
) -> Option<(u32, u32, Vec<u8>)> {
    shape::rasterize_shape_scaled(params, scale)
        .ok()
        .map(|bitmap| (bitmap.width, bitmap.height, bitmap.pixels))
}

/// Rasterize a full-canvas gradient for the headless paint operation.
pub fn rasterize_gradient_preview(
    width: f64,
    height: f64,
    gradient: &photrez_document::layer_params::ShapeGradient,
) -> Option<(u32, u32, Vec<u8>)> {
    shape::rasterize_gradient(width, height, gradient)
        .ok()
        .map(|bitmap| (bitmap.width, bitmap.height, bitmap.pixels))
}

/// Return the pixel dimensions of a shape bitmap without allocating its pixels.
pub fn shape_raster_dimensions(
    params: &photrez_document::layer_params::ShapeParams,
) -> Option<(u32, u32)> {
    shape::shape_bitmap_dimensions(params).ok()
}

/// Return the outer render padding (in document pixels) around a shape's box.
pub fn shape_render_margin(params: &photrez_document::layer_params::ShapeParams) -> f64 {
    shape::shape_render_margin(params)
}
