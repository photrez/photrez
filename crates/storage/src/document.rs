//! # document - the demo document and the loaded-document save path
//!
//! Owns: constructing the in-process demo document and writing a loaded
//! document back through the approved `FileIo` + `SaveStream` boundary. Pixels
//! are produced by `photrez-core` primitives - the same region snapshot the
//! display seam uses - never by this module or the views.
//!
//! Must not own: rendering (`display/`), UI state (`state.rs`), or direct file
//! access. Project bytes enter only through the approved `FileIo` boundary.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use photrez_core::document::content::{DocumentView, LayerType, PtzLayer};
use photrez_core::pixel::export::encode_image;
use photrez_core::ptz::file::PtzDocument;
use photrez_core::raster::PixelLayer;
use photrez_core::raster::state_node::StateNode;

use crate::error::ServiceError;
use crate::file_io::FileIo;
use crate::ptz_limits::{self, MAX_LAYER_DIMENSION};
use crate::save_stream::{PublishMode, SaveHandle, SaveStream};

mod loader;

pub use loader::{
    DocumentSessionMeta, LoadedDocument, load_document_candidate,
    load_document_candidate_with_progress,
};
use loader::{integer_dimension, resource_limit, validation};

#[cfg(test)]
mod tests;

/// The demo document size the app seeds at startup.
pub const DEFAULT_DOC_WIDTH: u32 = 800;
/// Height of that same document.
pub const DEFAULT_DOC_HEIGHT: u32 = 600;

/// The demo document `app::startup` seeds when the app opens with a document:
/// one opaque white layer at 800x600, the size
/// `blank_document_is_800x600_opaque_white` pins.
///
/// Returns `(width, height, rgba)` with `rgba.len() == width * height * 4`,
/// snapshotted through [`PixelLayer::snapshot_region`], the owned-region
/// primitive, so the core-to-display seam is exercised by the same API a
/// dirty-rect update will use.
pub fn blank_white_document() -> (u32, u32, Vec<u8>) {
    let (width, height) = (DEFAULT_DOC_WIDTH, DEFAULT_DOC_HEIGHT);
    let white = vec![255u8; width as usize * height as usize * 4];
    let layer = PixelLayer::new(width, height, white);
    let region = layer.snapshot_region(0, 0, width as usize, height as usize);
    (width, height, region)
}

impl LoadedDocument {
    pub fn save_to(
        &self,
        files: &dyn FileIo,
        path: &Path,
        save_stream: &SaveStream,
    ) -> Result<PathBuf, ServiceError> {
        self.save_to_with_mode(files, path, save_stream, PublishMode::Replace)
    }

    pub fn save_to_no_replace(
        &self,
        files: &dyn FileIo,
        path: &Path,
        save_stream: &SaveStream,
    ) -> Result<PathBuf, ServiceError> {
        // The agent reply names the saved file as JSON text. A lossy conversion
        // would point the caller at a different name, so refuse before
        // publishing instead of returning a path that does not open.
        if path.to_str().is_none() {
            return Err(ServiceError::Validation(
                "output path must be valid Unicode so the reply can name the saved file".into(),
            ));
        }
        self.validate_renderable_layers()?;
        self.save_to_with_mode(files, path, save_stream, PublishMode::NoReplace)
    }

    /// The compositor skips hidden and zero-opacity layers before parsing
    /// their colors or measuring their metrics, so an unparsable color or
    /// a metric that rounds to zero as f32 can ride along in a save and
    /// only fail when the file is reopened visible. Refuse to publish
    /// such a document here, whatever the layer's visibility.
    fn validate_renderable_layers(&self) -> Result<(), ServiceError> {
        let content = self.document.view();
        for layer in content.layers {
            if layer.layer_type == LayerType::Shape {
                validate_shape_rasterizable(layer)?;
                continue;
            }
            if layer.layer_type != LayerType::Text {
                continue;
            }
            let Some(data) = &layer.text_data else {
                continue;
            };
            if !renderer_color_parses(&data.color) {
                return Err(validation(format!(
                    "text layer {} has a color the renderer cannot parse: {}",
                    layer.id, data.color
                )));
            }
            if data.stroke.width.is_finite()
                && data.stroke.width > 0.0
                && !renderer_color_parses(&data.stroke.color)
            {
                return Err(validation(format!(
                    "text layer {} has a stroke color the renderer cannot parse: {}",
                    layer.id, data.stroke.color
                )));
            }
            // Same reasoning for metrics: the renderer casts font size
            // and line height to f32 and refuses values that round to
            // zero or overflow there, so a hidden layer with tiny metrics
            // must not publish either.
            let font_px = data.font_size as f32;
            let line_height_px = (data.font_size * data.line_height) as f32;
            if !font_px.is_finite()
                || font_px <= 0.0
                || (!data.content.is_empty() && font_px > photrez_core::render::MAX_GLYPH_FONT_PX)
                || !line_height_px.is_finite()
                || line_height_px <= 0.0
                || !data.font_weight.is_finite()
            {
                return Err(validation(format!(
                    "text layer {} has metrics the renderer cannot rasterize",
                    layer.id
                )));
            }
            if data.box_mode == photrez_core::document::layer_params::TextBoxMode::Area
                && !(valid_renderer_f32_size(data.box_width)
                    && valid_renderer_f32_size(data.box_height))
            {
                return Err(validation(format!(
                    "text layer {} has an area box the renderer cannot rasterize",
                    layer.id
                )));
            }
            // The renderer refuses a scaled stroke pad above
            // MAX_TEXT_BITMAP_BYTES / 8 (its doubled extent must fit);
            // a non-finite or non-positive pad simply means no stroke.
            if data.stroke.width.is_finite() && data.stroke.width > 0.0 {
                let pad = data.stroke.width as f32;
                if pad.is_finite() && pad > (1_073_741_824.0f32 / 8.0) {
                    return Err(validation(format!(
                        "text layer {} has a stroke the renderer cannot rasterize",
                        layer.id
                    )));
                }
            }
            // Nonempty content that shapes to no ink (zero-width-only
            // runs the bundled font has no glyphs for) fails the load
            // composite. Empty content stays valid: the compositor
            // renders it as a transparent layer.
            if !data.content.is_empty()
                && photrez_core::render::rasterize_text_preview(data, Some(photrez_core::INTER))
                    .is_none()
            {
                return Err(validation(format!(
                    "text layer {} produces no visible ink the renderer can composite",
                    layer.id
                )));
            }
        }
        Ok(())
    }

    fn save_to_with_mode(
        &self,
        files: &dyn FileIo,
        path: &Path,
        save_stream: &SaveStream,
        mode: PublishMode,
    ) -> Result<PathBuf, ServiceError> {
        self.save_snapshot()?
            .write_to(files, path, save_stream, mode)
    }

    /// Captures metadata and shared layer states, without copying pixels.
    pub fn save_snapshot(&self) -> Result<DocumentSaveSnapshot, ServiceError> {
        let content = self.document.view();
        if content.layers.len() > ptz_limits::MAX_LAYER_COUNT {
            return Err(resource_limit("project layer limit exceeded"));
        }
        // A gradient fill without its definition would serialize as solid
        // and silently change kind on reload. The no-replace path refuses
        // it in validate_renderable_layers; refuse here too so both save
        // modes publish the same document.
        for layer in content.layers {
            if let Some(params) = &layer.shape_params
                && params.fill.kind == photrez_core::document::layer_params::ShapeFillKind::Gradient
                && params.fill.gradient.is_none()
            {
                return Err(validation(format!(
                    "shape layer {} has a gradient fill without a gradient definition",
                    layer.id
                )));
            }
        }
        let document = self.live_document(content)?;
        let document_json = document
            .to_json()
            .map_err(|error| validation(format!("cannot serialize document.json: {error}")))?
            .into_bytes();
        let mut rasters = Vec::new();
        let mut total_decoded_bytes: u64 = 0;
        for layer in content.layers {
            if !matches!(layer.layer_type, LayerType::Raster) {
                continue;
            }
            ptz_limits::validate_layer_id(&layer.id)?;
            let width = integer_dimension(layer.width, MAX_LAYER_DIMENSION, "raster width")?;
            let height = integer_dimension(layer.height, MAX_LAYER_DIMENSION, "raster height")?;
            if (width == 0) != (height == 0) {
                return Err(validation("raster dimensions must both be zero or nonzero"));
            }
            let canonical = self
                .document
                .get_layer(&layer.id)
                .ok_or_else(|| validation("canonical raster pixels are missing"))?;
            if (canonical.width, canonical.height) != (width, height) {
                return Err(validation(
                    "canonical pixel dimensions do not match raster metadata",
                ));
            }
            // A validated 0x0 raster carries no pixels and no archive entry.
            if width == 0 {
                if canonical.grid().tile_count() > 0 {
                    return Err(validation("an empty raster must not carry pixel bytes"));
                }
                continue;
            }
            // Refuse an over-limit raster or aggregate document RGBA budget before the background write starts.
            let layer_bytes = ptz_limits::decoded_rgba_bytes(u64::from(width), u64::from(height))?;
            total_decoded_bytes = total_decoded_bytes
                .checked_add(layer_bytes)
                .filter(|total| *total <= ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES)
                .ok_or_else(|| resource_limit("per-document decoded RGBA budget exceeded"))?;
            rasters.push(SnapshotRaster {
                layer_id: layer.id.clone(),
                width,
                height,
                state: canonical.current_state(),
            });
        }
        let mut masks = Vec::new();
        for layer in content.layers {
            let Some(mask_meta) = &layer.mask else {
                continue;
            };
            ptz_limits::validate_layer_id(&layer.id)?;
            let mask_bytes = ptz_limits::decoded_mask_bytes(
                u64::from(mask_meta.width),
                u64::from(mask_meta.height),
            )?;
            let Some(mask_layer) = self.document.get_mask(&layer.id) else {
                continue;
            };
            if mask_layer.grid().is_uniform() {
                continue;
            }
            if (mask_layer.width, mask_layer.height) != (mask_meta.width, mask_meta.height) {
                return Err(validation(
                    "canonical mask dimensions do not match mask metadata",
                ));
            }
            total_decoded_bytes = total_decoded_bytes
                .checked_add(mask_bytes)
                .filter(|total| *total <= ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES)
                .ok_or_else(|| resource_limit("per-document decoded byte budget exceeded"))?;
            masks.push(SnapshotMask {
                layer_id: layer.id.clone(),
                width: mask_meta.width,
                height: mask_meta.height,
                state: mask_layer.current_state(),
            });
        }
        Ok(DocumentSaveSnapshot {
            document_id: content.id.to_owned(),
            document_json,
            rasters,
            masks,
        })
    }

    /// The file envelope for the live canonical content.
    ///
    /// Session fields (`activeLayerId`, `viewport`, `dirty`) are not document
    /// content: preserve the active layer when it still exists, keep the
    /// loaded viewport until the native viewport owns one, and write
    /// `dirty: false` because a successful save is the clean state.
    fn live_document(&self, content: DocumentView<'_>) -> Result<PtzDocument, ServiceError> {
        // `content` is this document's own view, so comparing its id with
        // `document_id()` can never fail. Check the id the file would carry.
        if content.id.is_empty() {
            return Err(validation("canonical content id must not be empty"));
        }
        ptz_limits::validate_layer_id(content.id)?;
        // The loader accepts a 0x0 canvas (both dimensions zero) and
        // rejects mixed-zero; mirror that rule so a document the loader
        // accepted can be copied back out.
        let both_zero = content.width == 0.0 && content.height == 0.0;
        let both_positive = content.width > 0.0 && content.height > 0.0;
        if !content.width.is_finite()
            || !content.height.is_finite()
            || !(both_zero || both_positive)
        {
            return Err(validation("canonical document dimensions are invalid"));
        }
        let mut seen = std::collections::HashSet::with_capacity(content.layers.len());
        for layer in content.layers {
            if layer.id.is_empty() || !seen.insert(layer.id.as_str()) {
                return Err(validation(
                    "canonical layer ids must be non-empty and unique",
                ));
            }
            // JSON writes a non-finite number as `null`, and the loader reads
            // `x`/`y` as f64. Publishing one would produce a file that cannot
            // be reopened, so refuse it before the write.
            if !layer_placement_is_finite(layer) {
                return Err(validation("canonical layer placement must be finite"));
            }
        }
        let original = self.session_meta();
        let mut layers = content.to_ptz_content().layers;
        // `resourceId` is a live store token, not file metadata: the file
        // envelope has no such field, and writing it would change every
        // unmodified round-trip.
        for layer in &mut layers {
            layer.resource_id = None;
        }
        let active_layer_id = original
            .active_layer_id
            .as_ref()
            .filter(|id| layers.iter().any(|layer| &layer.id == *id))
            .cloned();
        Ok(PtzDocument {
            id: content.id.to_string(),
            name: content.name.to_string(),
            width: content.width,
            height: content.height,
            layers,
            active_layer_id,
            selection: content.selection.cloned(),
            viewport: original.viewport.clone(),
            dirty: false,
        })
    }
}

/// One raster layer: identity, dimensions, and the state captured for the save.
struct SnapshotRaster {
    layer_id: String,
    width: u32,
    height: u32,
    state: Arc<StateNode>,
}

struct SnapshotMask {
    layer_id: String,
    width: u32,
    height: u32,
    state: Arc<photrez_core::raster::mask::MaskStateNode>,
}

/// An O(1) save capture: metadata bytes plus shared layer states, no pixel copies.
pub struct DocumentSaveSnapshot {
    document_id: String,
    document_json: Vec<u8>,
    rasters: Vec<SnapshotRaster>,
    masks: Vec<SnapshotMask>,
}

impl DocumentSaveSnapshot {
    pub fn document_id(&self) -> &str {
        &self.document_id
    }

    /// Writes the capture, streaming one raster at a time to bound peak RAM.
    pub fn write_to(
        &self,
        files: &dyn FileIo,
        path: &Path,
        save_stream: &SaveStream,
        mode: PublishMode,
    ) -> Result<PathBuf, ServiceError> {
        self.write_to_with_hooks(files, path, save_stream, mode, None, None)
    }

    pub fn raster_count(&self) -> usize {
        self.rasters.len()
    }

    pub fn write_to_with_hooks(
        &self,
        files: &dyn FileIo,
        path: &Path,
        save_stream: &SaveStream,
        mode: PublishMode,
        cancel: Option<&std::sync::atomic::AtomicBool>,
        mut on_progress: Option<&mut dyn FnMut(usize, usize)>,
    ) -> Result<PathBuf, ServiceError> {
        let is_cancelled =
            || cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed));
        if is_cancelled() {
            return Err(ServiceError::Cancelled("save cancelled".into()));
        }
        let target = files.authorize_save_target(path)?;
        if matches!(mode, PublishMode::NoReplace) && target.as_path().to_str().is_none() {
            return Err(ServiceError::Validation(
                "output path must be valid Unicode so the reply can name the saved file".into(),
            ));
        }
        let authorized_path = target.as_path().to_path_buf();
        let handle = match mode {
            PublishMode::Replace => save_stream.begin(target, &self.document_json)?,
            PublishMode::NoReplace => save_stream.begin_no_replace(target, &self.document_json)?,
        };
        let total = self.rasters.len();
        for (index, raster) in self.rasters.iter().enumerate() {
            if is_cancelled() {
                return Err(cleanup_failed_save(
                    save_stream,
                    handle,
                    ServiceError::Cancelled("save cancelled".into()),
                ));
            }
            let expected_size =
                ptz_limits::decoded_rgba_bytes(u64::from(raster.width), u64::from(raster.height))?;
            let expected_size = usize::try_from(expected_size)
                .map_err(|_| resource_limit("canonical raster size does not fit in memory"))?;
            let row_major = raster.state.to_row_major();
            if row_major.len() != expected_size {
                return Err(cleanup_failed_save(
                    save_stream,
                    handle,
                    validation("canonical raster byte count does not match its dimensions"),
                ));
            }
            let png = match encode_image(raster.width, raster.height, &row_major, "png", 100) {
                Ok(png) => png,
                Err(error) => {
                    return Err(cleanup_failed_save(
                        save_stream,
                        handle,
                        validation(format!("cannot encode raster PNG: {error}")),
                    ));
                }
            };
            let write = save_stream.write_layer(handle, &raster.layer_id, &png);
            drop(png);
            drop(row_major);
            if let Err(error) = write {
                return Err(cleanup_failed_save(save_stream, handle, error));
            }
            if let Some(callback) = on_progress.as_deref_mut() {
                callback(index + 1, total);
            }
        }
        for mask in &self.masks {
            if is_cancelled() {
                return Err(cleanup_failed_save(
                    save_stream,
                    handle,
                    ServiceError::Cancelled("save cancelled".into()),
                ));
            }
            let row_major = mask.state.to_row_major();
            let png = match photrez_core::pixel::export::encode_grayscale_png(
                mask.width,
                mask.height,
                &row_major,
            ) {
                Ok(png) => png,
                Err(error) => {
                    return Err(cleanup_failed_save(
                        save_stream,
                        handle,
                        validation(format!("cannot encode mask PNG: {error}")),
                    ));
                }
            };
            let write = save_stream.write_mask(handle, &mask.layer_id, &png);
            drop(png);
            drop(row_major);
            if let Err(error) = write {
                return Err(cleanup_failed_save(save_stream, handle, error));
            }
        }
        if is_cancelled() {
            return Err(cleanup_failed_save(
                save_stream,
                handle,
                ServiceError::Cancelled("save cancelled".into()),
            ));
        }
        if let Err(error) = save_stream.end(handle) {
            return Err(cleanup_failed_save(save_stream, handle, error));
        }
        Ok(authorized_path)
    }
}

/// A saved placement must round-trip through JSON, which cannot represent a
/// non-finite number and writes it as `null`.
fn layer_placement_is_finite(layer: &PtzLayer) -> bool {
    let mask_ok = layer.mask.as_ref().is_none_or(|mask| {
        mask.transform.x.is_finite()
            && mask.transform.y.is_finite()
            && mask.transform.scale_x.is_finite()
            && mask.transform.scale_y.is_finite()
            && mask.transform.rotation.is_finite()
    });
    mask_ok
        && layer.transform.x.is_finite()
        && layer.transform.y.is_finite()
        && layer.transform.scale_x.is_finite()
        && layer.transform.scale_y.is_finite()
        && layer.transform.rotation.is_finite()
        && layer.width.is_finite()
        && layer.height.is_finite()
}

/// Mirror the shape rasterizer's refusal conditions without allocating
/// its bitmap: finite positive dimensions, parseable fill/stroke/gradient
/// colors, and a usable gradient definition.
fn validate_shape_rasterizable(layer: &PtzLayer) -> Result<(), ServiceError> {
    use photrez_core::document::layer_params::{ShapeFillKind, ShapeGradientKind, ShapeKind};

    let Some(params) = &layer.shape_params else {
        return Ok(());
    };
    let refuse = |reason: &str| {
        Err(validation(format!(
            "shape layer {} has {reason} the renderer cannot rasterize",
            layer.id
        )))
    };
    let is_line = params.kind == ShapeKind::Line;
    let dims_valid = params.width.is_finite()
        && params.height.is_finite()
        && (params.width as f32).is_finite()
        && (params.height as f32).is_finite()
        && params.radius.is_finite()
        && (params.radius as f32).is_finite()
        && params.stroke.width.is_finite()
        && (params.stroke.width as f32).is_finite()
        && if is_line {
            params.width > 0.0 || params.height > 0.0
        } else {
            params.width > 0.0 && params.height > 0.0
        };
    if !dims_valid {
        return refuse("dimensions");
    }
    // The rasterizer parses the stroke color unconditionally, except for
    // a solid-filled line, which strokes with its fill color instead.
    let stroke_color_ok =
        if is_line && !params.stroke.enabled && params.fill.kind == ShapeFillKind::Solid {
            renderer_color_parses(&params.fill.color)
        } else {
            renderer_color_parses(&params.stroke.color)
        };
    if !stroke_color_ok {
        return refuse("a stroke color");
    }
    if params.fill.kind == ShapeFillKind::Solid
        && (!is_line || params.arrow_head)
        && !renderer_color_parses(&params.fill.color)
    {
        return refuse("a fill color");
    }
    if !is_line && params.fill.kind == ShapeFillKind::Gradient {
        let Some(gradient) = &params.fill.gradient else {
            return refuse("a missing gradient");
        };
        let gradient_ok = gradient.stops.len() >= 2
            && gradient.start.iter().all(|value| value.is_finite())
            && gradient.end.iter().all(|value| value.is_finite())
            && gradient_endpoints_renderable(gradient)
            && gradient.radius.is_finite()
            && (gradient.kind != ShapeGradientKind::Radial
                || (gradient.radius as f32).is_finite()
                    && (gradient.radius as f32) > (1.0 / 4096.0))
            && gradient.stops.iter().all(|stop| {
                stop.position.is_finite()
                    && (0.0..=1.0).contains(&stop.position)
                    && renderer_color_parses(&stop.color)
            });
        if !gradient_ok {
            return refuse("an unusable gradient");
        }
    }
    Ok(())
}

/// The renderer converts gradient endpoints to f32 and its shader
/// constructor rejects non-finite coordinates and a zero-length axis
/// (including lengths that underflow to zero as f32).
fn gradient_endpoints_renderable(
    gradient: &photrez_core::document::layer_params::ShapeGradient,
) -> bool {
    let (sx, sy) = (gradient.start[0] as f32, gradient.start[1] as f32);
    let (ex, ey) = (gradient.end[0] as f32, gradient.end[1] as f32);
    if !(sx.is_finite() && sy.is_finite() && ex.is_finite() && ey.is_finite()) {
        return false;
    }
    // A radial gradient's start==end is its center, not a degenerate
    // axis; only a linear axis must keep nonzero length after conversion.
    if gradient.kind == photrez_core::document::layer_params::ShapeGradientKind::Radial {
        return true;
    }
    let dx = ex - sx;
    let dy = ey - sy;
    let distance_squared = dx * dx + dy * dy;
    distance_squared.is_finite() && distance_squared > 0.0
}

/// The renderer's f32 size rule: the cast must stay finite and positive.
fn valid_renderer_f32_size(value: f64) -> bool {
    let converted = value as f32;
    converted.is_finite() && converted > 0.0
}

/// The renderer's color grammar (`render::text` / `render::shape` share
/// `parse_hex_color`): a leading `#`, then 3, 4, 6, or 8 ASCII hex digits.
fn renderer_color_parses(value: &str) -> bool {
    let Some(digits) = value.strip_prefix('#') else {
        return false;
    };
    matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn cleanup_failed_save(
    save_stream: &SaveStream,
    handle: SaveHandle,
    save_error: ServiceError,
) -> ServiceError {
    // The output is already visible. A cleanup failure must not replace that
    // result, or the caller is told the write never landed and retries.
    if matches!(
        save_error,
        ServiceError::Published(_) | ServiceError::PublishedUnconfirmed(_)
    ) {
        let _ = save_stream.cancel(handle);
        return save_error;
    }
    match save_stream.cancel(handle) {
        Ok(()) => save_error,
        Err(ServiceError::Conflict(_)) => save_error,
        Err(cleanup_error) => cleanup_error,
    }
}
