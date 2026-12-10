use super::error::next_action;
use super::error::{map_error, map_error_with_output};
use super::input::composite_subset;
use super::input::{blend_name, envelope, require_new_id, seed_pixels};
use photrez_core::document::content::{BlendMode, LayerType, PtzLayer, Transform2D};
use photrez_core::document::layer_params::{
    ShapeFill, ShapeFillKind, ShapeGradient, ShapeGradientKind, ShapeKind, ShapeParams,
    ShapeStroke, TextAlign, TextBoxMode, TextData, TextFontStyle, TextStroke, TextStrokeAlign,
};
use std::path::Path;

use photrez_core::protocol::{Command, RasterizePixels};
use serde_json::{Value, json};

use super::Agent;
use super::error::OperationError;
use super::input::{layer_by_id, load};
use super::result::{change, structural_success, success};
use photrez_core::ptz::file::PtzDocument;
use photrez_storage::document::LoadedDocument;
use photrez_storage::file_io::FileIo;
use photrez_storage::image_files::decode_import_authorized_with_budget;

/// Mirror the shape rasterizer color rule: a leading `#`, then 3, 4, 6, or 8
/// ASCII hex digits. Short and long alpha forms stay valid; bare hex does not.
fn valid_renderer_color(value: &str) -> bool {
    let Some(digits) = value.strip_prefix('#') else {
        return false;
    };
    matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Mirror the renderer's radial shader rule: the radius is cast to f32,
/// and the shader constructor rejects a zero or non-finite result. A tiny
/// positive f64 such as 1e-50 casts to f32 zero and must be refused here,
/// before a shape that cannot reopen is saved.
fn radial_radius_renderable(radius: f64) -> bool {
    // tiny-skia's radial shader constructor also rejects radii within
    // 1/4096 of zero (after the same f32 cast), not just exact zero.
    let converted = radius as f32;
    converted.is_finite() && converted > (1.0 / 4096.0)
}

/// Mirror the renderer's gradient endpoint rule: coordinates converted
/// to f32 must be finite and the axis must not collapse to zero length.
fn gradient_endpoints_renderable(gradient: &ShapeGradient) -> bool {
    let (sx, sy) = (gradient.start[0] as f32, gradient.start[1] as f32);
    let (ex, ey) = (gradient.end[0] as f32, gradient.end[1] as f32);
    if !(sx.is_finite() && sy.is_finite() && ex.is_finite() && ey.is_finite()) {
        return false;
    }
    // A radial gradient's start==end is its center, not a degenerate
    // axis; only a linear axis must keep nonzero length after conversion.
    if gradient.kind == ShapeGradientKind::Radial {
        return true;
    }
    let dx = ex - sx;
    let dy = ey - sy;
    let distance_squared = dx * dx + dy * dy;
    distance_squared.is_finite() && distance_squared > 0.0
}

/// The text rasterizer paints no glyph for whitespace-only content.
fn has_visible_ink(content: &str) -> bool {
    !content.trim().is_empty()
}

/// A line has no closed fill area, so the shape rasterizer cannot paint a
/// gradient into it. Closed shapes keep their gradient fills.
fn reject_unsupported_line_gradient(
    kind: &str,
    fill_gradient: Option<&Value>,
    operation: &str,
) -> Result<(), OperationError> {
    if kind == "line" && fill_gradient.is_some() {
        return Err(OperationError {
            code: "invalid_input",
            message: format!("{operation}: fill_gradient is not supported for line shapes"),
            next_action: next_action("invalid_input"),
        });
    }
    Ok(())
}

/// The loader checks every layer, including shape and text layers that add no
/// PNG entry to the archive budget. Refuse a count the loader would reject.
pub(super) fn validate_layer_count(
    document: &LoadedDocument,
    operation: &str,
) -> Result<(), OperationError> {
    let count = document
        .content_snapshot()
        .map_or(0, |content| content.layers.len());
    if count > photrez_storage::ptz_limits::MAX_LAYER_COUNT {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: document has {count} layers; the PTZ limit is {}",
                photrez_storage::ptz_limits::MAX_LAYER_COUNT
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// Refuse a new layer that would push the document past the loader's layer
/// budget, before any raster, decode, or render allocates pixels for it.
fn require_new_layer_capacity(
    document: &LoadedDocument,
    operation: &str,
) -> Result<(), OperationError> {
    let count = document
        .content_snapshot()
        .map_or(0, |content| content.layers.len());
    if count + 1 > photrez_storage::ptz_limits::MAX_LAYER_COUNT {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: adding a layer produces {} layers; the PTZ limit is {}",
                count + 1,
                photrez_storage::ptz_limits::MAX_LAYER_COUNT
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// Check the projected stack before cloning a raster buffer or applying the
/// duplicate command. A duplicate that lands exactly on the limit is valid.
fn require_duplicate_capacity(
    current: usize,
    additions: usize,
    operation: &str,
) -> Result<(), OperationError> {
    let count = current + additions;
    if count > photrez_storage::ptz_limits::MAX_LAYER_COUNT {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: duplicate produces {count} layers; the PTZ limit is {}",
                photrez_storage::ptz_limits::MAX_LAYER_COUNT
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// Saved raster layers carry validated integer dimensions. A 0x0 raster holds
/// no pixels and contributes nothing to the decoded budget.
fn raster_decoded_bytes(layer: &PtzLayer) -> u64 {
    photrez_storage::ptz_limits::decoded_rgba_bytes(layer.width as u64, layer.height as u64)
        .unwrap_or(0)
}

/// Raster bytes the document already holds. Shape and text layers carry no
/// decoded PNG entry, so they do not count toward the loader's decoded budget.
fn document_raster_decoded_bytes(document: &LoadedDocument) -> u64 {
    document.content_snapshot().map_or(0, |content| {
        content
            .layers
            .iter()
            .filter(|layer| layer.layer_type == LayerType::Raster)
            .map(raster_decoded_bytes)
            .sum()
    })
}

/// Refuse a new raster whose decoded bytes would push the document past the
/// loader's budget. A projection that lands exactly on the limit is valid.
fn require_new_decoded_capacity(
    document: &LoadedDocument,
    added_bytes: u64,
    operation: &str,
) -> Result<(), OperationError> {
    let total = document_raster_decoded_bytes(document).saturating_add(added_bytes);
    if total > photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: adding a layer decodes to {total} bytes; the per-document limit is {}",
                photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// Check the decoded budget before cloning a raster buffer. A duplicate that
/// lands exactly on the limit is valid; only a larger projection is not.
fn require_duplicate_decoded_bytes(
    current_bytes: u64,
    added_bytes: u64,
    operation: &str,
) -> Result<(), OperationError> {
    let total = current_bytes.saturating_add(added_bytes);
    if total > photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: duplicate decodes to {total} bytes; the per-document limit is {}",
                photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// Refuse a merge whose projected stack exceeds the loader's decoded budget.
/// The merged layer is one canvas-sized raster and the selected raster layers
/// leave the document, so only a total over the limit is refused.
fn require_merge_decoded_bytes(
    current_bytes: u64,
    removed_bytes: u64,
    canvas_bytes: u64,
    operation: &str,
) -> Result<(), OperationError> {
    let total = current_bytes
        .saturating_sub(removed_bytes)
        .saturating_add(canvas_bytes);
    if total > photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: the merged document decodes to {total} bytes; the per-document limit is {}",
                photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// Budget a merge before `composite_subset` allocates its canvas-sized buffer.
fn require_merge_decoded_capacity(
    document: &LoadedDocument,
    selected: &[PtzLayer],
    canvas: (f64, f64),
    operation: &str,
) -> Result<(), OperationError> {
    let removed = selected
        .iter()
        .filter(|layer| layer.layer_type == LayerType::Raster)
        .map(raster_decoded_bytes)
        .sum::<u64>();
    let canvas_bytes = photrez_storage::ptz_limits::decoded_rgba_bytes(
        canvas.0.round().max(0.0) as u64,
        canvas.1.round().max(0.0) as u64,
    )
    .map_err(|error| map_error(&error, operation, "resource_limit"))?;
    require_merge_decoded_bytes(
        document_raster_decoded_bytes(document),
        removed,
        canvas_bytes,
        operation,
    )
}

/// `require_new_id` checks emptiness and uniqueness only. The loader also
/// checks PTZ id syntax on every layer, including metadata-only layers.
pub(super) fn require_valid_new_id(
    document: &LoadedDocument,
    id: &str,
    operation: &str,
) -> Result<(), OperationError> {
    require_new_id(document, id, operation)?;
    photrez_storage::ptz_limits::validate_layer_id(id)
        .map_err(|error| map_error(&error, operation, "invalid_input"))
}

/// The text renderer casts a box size to f32 before checking it. Refuse a value
/// that underflows to zero or overflows to infinity on that conversion.
fn valid_renderer_f32_size(value: f64) -> bool {
    let converted = value as f32;
    converted.is_finite() && converted > 0.0
}

/// The renderer builds one RGBA bitmap from the text layout at scale 1. Keep
/// the derived width and height inside the layer-dimension limit: past it the
/// pixel dimensions saturate and the bitmap allocation overflows, which panics
/// the compositor after the layer has already been saved.
///
/// An area box is laid out differently: centered and right text get a scratch
/// bitmap as wide as the box, and both alignments read the box height. Budget
/// the renderer's scratch bitmap, which is the peak allocation, so a finite but
/// huge box cannot pass here and fail at load. The constants mirror
/// `render::text` (`PADDING` and the font margin it adds to the scratch width).
fn validate_text_render_budget(
    operation: &str,
    content: &str,
    font_size: f64,
    line_height: Option<f64>,
    letter_spacing: Option<f64>,
    stroke_width: Option<f64>,
    area_box: Option<(f64, f64, bool)>,
) -> Result<(), OperationError> {
    const RENDER_PADDING: f64 = 2.0;
    // The renderer casts font size and line height to f32 and refuses
    // metrics that round to zero or overflow there. A tiny positive f64
    // such as 1e-50 passes an f64 positivity check but becomes zero as
    // f32, so the saved layer would fail to reopen.
    let effective_line_height = line_height.unwrap_or(1.2);
    let font_px = font_size as f32;
    let line_height_px = (font_size * effective_line_height) as f32;
    if !font_px.is_finite()
        || font_px <= 0.0
        || font_px > photrez_core::render::MAX_GLYPH_FONT_PX
        || !line_height_px.is_finite()
        || line_height_px <= 0.0
    {
        return Err(OperationError {
            code: "invalid_input",
            message: format!(
                "{operation}: font_size and line_height must survive the renderer's f32 metrics"
            ),
            next_action: next_action("invalid_input"),
        });
    }
    let limit = photrez_storage::ptz_limits::MAX_LAYER_DIMENSION as f64;
    let spacing = letter_spacing.unwrap_or(0.0).abs();
    let stroke = stroke_width.unwrap_or(0.0);
    let widest = content
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(1)
        .max(1) as f64;
    let source_lines = content.lines().count().max(1) as f64;
    let width = (font_size + spacing) * widest + 2.0 * stroke;
    let height = font_size * line_height.unwrap_or(1.2) * source_lines + 2.0 * stroke;
    if let Some((box_width, box_height, uses_box_width)) = area_box {
        // The renderer casts both box sides to f32 and requires them positive,
        // so a zero or overflowing side is refused before publication.
        if !valid_renderer_f32_size(box_width) || !valid_renderer_f32_size(box_height) {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{operation}: area text box needs a positive box_width and box_height"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        let layout_width = if uses_box_width {
            box_width
        } else {
            width.min(box_width)
        };
        // Area mode wraps inside the box, so one source line can become many
        // laid-out lines. The character count is the largest possible count:
        // every visual line holds at least one character. Count the uppercased
        // form too, because the renderer uppercases before layout and that
        // expansion can only add characters.
        //
        // The renderer stops laying out runs once a line's top (adjusted by
        // half the line-height/glyph-height difference) passes the box
        // height, which it casts to f32 like the line height. Reproduce
        // those effective values: glyph height is at most the font's
        // ascent plus descent (1.21em for the bundled Inter, 1.43em in its
        // win metrics; 2em covers either with margin), and one extra run
        // covers f32 accumulation in the renderer's line tops. Cap the
        // count there too, so renderable long text stays accepted while a
        // wrapped layout the renderer refuses is refused here instead of
        // after the layer is saved.
        let char_bound = content
            .chars()
            .map(|ch| ch.to_uppercase().count())
            .sum::<usize>()
            .max(1) as f64;
        let line_height_px = (line_height.unwrap_or(1.2) * font_size) as f32 as f64;
        let box_height_px = box_height as f32 as f64;
        let glyph_extra = ((2.0 * (font_size as f32 as f64) - line_height_px) / 2.0).max(0.0);
        let box_line_bound = ((box_height_px + glyph_extra) / line_height_px).floor() + 2.0;
        let laid_out_lines = char_bound.min(box_line_bound).max(1.0);
        let wrapped_height = line_height_px * laid_out_lines + 2.0 * stroke;
        // The renderer rounds each scratch dimension up in f32 before
        // multiplying. Budget the rounded u64 dimensions (the larger of
        // the f32 and exact measures, so either rounding direction is
        // covered) instead of an unrounded f64 product.
        let scratch_width = layout_width + RENDER_PADDING * 2.0 + font_size.max(8.0);
        let scratch_height = wrapped_height + RENDER_PADDING * 2.0 + 8.0;
        if !scratch_width.is_finite() || !scratch_height.is_finite() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{operation}: area text box exceeds the renderable bitmap limit; reduce box_width, font_size, or content length"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        let width_px = ((scratch_width as f32).ceil().max(1.0) as u64)
            .max(scratch_width.ceil().max(1.0) as u64);
        let height_px = ((scratch_height as f32).ceil().max(1.0) as u64)
            .max(scratch_height.ceil().max(1.0) as u64);
        let bytes = width_px
            .checked_mul(height_px)
            .and_then(|pixels| pixels.checked_mul(4));
        let exceeds = match bytes {
            Some(bytes) => bytes > photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES,
            None => true,
        };
        if exceeds {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{operation}: area text box exceeds the renderable bitmap limit; reduce box_width, font_size, or content length"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        return Ok(());
    }
    if !width.is_finite() || !height.is_finite() || width > limit || height > limit {
        return Err(OperationError {
            code: "invalid_input",
            message: format!(
                "{operation}: text size exceeds the renderable bitmap limit; reduce font_size, letter_spacing, stroke_width, or content length"
            ),
            next_action: next_action("invalid_input"),
        });
    }
    Ok(())
}

/// A merge bakes a subset composite into a Normal layer. The bake only matches
/// the original rendering when the subset is contiguous and every selected
/// layer is Normal. A non-Normal layer anywhere in the subset can blend with a
/// backdrop that the subset composite omits, including through a transparent
/// layer below it.
fn require_mergeable_subset(
    selected: &[PtzLayer],
    all: &[PtzLayer],
    operation: &str,
) -> Result<(), OperationError> {
    let positions: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, layer)| selected.iter().any(|item| item.id == layer.id))
        .map(|(index, _)| index)
        .collect();
    if positions.len() != selected.len() || positions.windows(2).any(|pair| pair[1] != pair[0] + 1)
    {
        return Err(OperationError {
            code: "invalid_input",
            message: format!("{operation}: selected layers must be contiguous in the stack"),
            next_action: next_action("invalid_input"),
        });
    }
    if let Some(blended) = selected
        .iter()
        .find(|layer| layer.blend_mode != BlendMode::Normal)
    {
        return Err(OperationError {
            code: "invalid_input",
            message: format!(
                "{operation}: cannot merge a {} blend layer whose appearance depends on the layers outside the selection",
                blend_name(&blended.blend_mode)
            ),
            next_action: next_action("invalid_input"),
        });
    }
    Ok(())
}

impl Agent {
    pub fn create_document(
        &self,
        document_id: &str,
        name: &str,
        width: f64,
        height: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "create_document";
        if document_id.is_empty() || name.is_empty() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: document_id and name are required"),
                next_action: next_action("invalid_input"),
            });
        }
        // The editor validates the stored id before it opens the document, so
        // an id it rejects must not be published here.
        photrez_storage::ptz_limits::validate_layer_id(document_id)
            .map_err(|error| map_error(&error, OP, "invalid_input"))?;
        self.validated_layer_size(OP, width, height)?;
        let document_json = PtzDocument {
            id: document_id.to_owned(),
            name: name.to_owned(),
            width,
            height,
            layers: Vec::new(),
            active_layer_id: None,
            selection: None,
            viewport: Default::default(),
            dirty: false,
        }
        .to_json()
        .map_err(|error| OperationError {
            code: "internal",
            message: format!("{OP}: cannot serialize document.json: {error}"),
            next_action: next_action("internal"),
        })?;
        let target = self
            .files
            .authorize_save_target(output)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        // The authorized absolute path can be non-Unicode even when the
        // caller's relative path is not, for example under a non-Unicode working
        // directory. Refuse before publishing so the reply can name the file.
        if target.as_path().to_str().is_none() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{OP}: output path must be valid Unicode so the reply can name the created file"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        let saved = target.as_path().to_path_buf();
        let handle = self
            .save_stream
            .begin_no_replace(target, document_json.as_bytes())
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        if let Err(error) = self.save_stream.end(handle) {
            // A failed finalization leaves the session in CleanupOnly. Cancel
            // it so the target reservation and temp file are released.
            let _ = self.save_stream.cancel(handle);
            return Err(map_error_with_output(&error, OP, "write_failed", output));
        }
        Ok(success(
            OP,
            document_id,
            true,
            json!([{"layer_id": null, "field": "document", "from": null, "to": {"width": width, "height": height}}]),
            Some(0),
            &saved,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_image_layer(
        &self,
        path: &Path,
        image: &Path,
        layer_id: &str,
        name: &str,
        x: f64,
        y: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "add_image_layer";
        if layer_id.is_empty() || name.is_empty() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer_id and name are required"),
                next_action: next_action("invalid_input"),
            });
        }
        if !x.is_finite() || !y.is_finite() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: x and y must be finite"),
                next_action: next_action("invalid_input"),
            });
        }
        let image = self
            .files
            .authorize_input(image)
            .map_err(|error| map_error(&error, OP, "invalid_input"))?;
        let (_, mut document) = load(&self.files, path, OP)?;
        require_new_layer_capacity(&document, OP)?;
        require_new_id(&document, layer_id, OP)?;
        // The image probe runs before the decode allocates; the closure refuses
        // a projected total over the per-document decoded budget.
        let decoded = decode_import_authorized_with_budget(&self.files, &image, |added_bytes| {
            require_new_decoded_capacity(&document, added_bytes, OP)
                .map_err(|error| photrez_storage::error::ServiceError::ResourceLimit(error.message))
        })
        .map_err(|error| {
            let code = match error {
                photrez_storage::error::ServiceError::Validation(_) => "invalid_input",
                photrez_storage::error::ServiceError::ResourceLimit(_) => "resource_limit",
                _ => "internal",
            };
            OperationError {
                code,
                message: format!("{OP}: {error}"),
                next_action: next_action(code),
            }
        })?;
        let (decoded_width, decoded_height, rgba) = (decoded.width, decoded.height, decoded.rgba);
        seed_pixels(
            &mut document,
            layer_id,
            decoded_width,
            decoded_height,
            rgba,
            OP,
        )?;
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayerWithState {
                    id: layer_id.to_owned(),
                    name: name.to_owned(),
                    width: f64::from(decoded_width),
                    height: f64::from(decoded_height),
                    index: 0,
                    transform: Transform2D {
                        x,
                        y,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 1.0,
                    blend_mode: BlendMode::Normal,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(success(
            OP,
            &document_id,
            true,
            json!([{"layer_id": layer_id, "field": OP, "from": false, "to": true}]),
            version,
            &saved,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_gradient(
        &self,
        path: &Path,
        layer_id: &str,
        name: &str,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        gradient: &Value,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "paint_gradient";
        self.validated_layer_size(OP, width, height)?;
        if layer_id.is_empty() || name.is_empty() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer_id and name are required"),
                next_action: next_action("invalid_input"),
            });
        }
        if !x.is_finite() || !y.is_finite() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: x and y must be finite"),
                next_action: next_action("invalid_input"),
            });
        }
        let gradient =
            serde_json::from_value::<ShapeGradient>(gradient.clone()).map_err(|error| {
                OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: invalid gradient: {error}"),
                    next_action: next_action("invalid_input"),
                }
            })?;
        if !gradient.start.iter().all(|value| value.is_finite())
            || !gradient.end.iter().all(|value| value.is_finite())
            || !gradient_endpoints_renderable(&gradient)
            || !gradient.radius.is_finite()
            || (gradient.kind == ShapeGradientKind::Radial
                && !radial_radius_renderable(gradient.radius))
            || !gradient
                .stops
                .iter()
                .all(|stop| stop.position.is_finite() && (0.0..=1.0).contains(&stop.position))
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: gradient has non-finite or out-of-range values"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, mut document) = load(&self.files, path, OP)?;
        require_new_layer_capacity(&document, OP)?;
        require_new_id(&document, layer_id, OP)?;
        let projected =
            photrez_storage::ptz_limits::decoded_rgba_bytes(width as u64, height as u64)
                .map_err(|error| map_error(&error, OP, "resource_limit"))?;
        require_new_decoded_capacity(&document, projected, OP)?;
        let (bitmap_width, bitmap_height, rgba) = photrez_core::render::rasterize_gradient_preview(
            width, height, &gradient,
        )
        .ok_or(OperationError {
            code: "invalid_input",
            message: format!("{OP}: the gradient could not be rasterized"),
            next_action: next_action("invalid_input"),
        })?;
        seed_pixels(
            &mut document,
            layer_id,
            bitmap_width,
            bitmap_height,
            rgba,
            OP,
        )?;
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayerWithState {
                    id: layer_id.to_owned(),
                    name: name.to_owned(),
                    width: f64::from(bitmap_width),
                    height: f64::from(bitmap_height),
                    index: 0,
                    transform: Transform2D {
                        x,
                        y,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 1.0,
                    blend_mode: BlendMode::Normal,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(success(
            OP,
            &document_id,
            true,
            json!([{"layer_id": layer_id, "field": OP, "from": false, "to": true}]),
            version,
            &saved,
        ))
    }

    pub fn delete_layer(
        &self,
        path: &Path,
        layer_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "delete_layer";
        let (_, document) = load(&self.files, path, OP)?;
        if layer_by_id(&document, layer_id).is_none() {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        }
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::DeleteLayer {
                id: layer_id.to_owned(),
            },
            json!([{"layer_id": layer_id, "field": "deleted", "from": false, "to": true}]),
        )
    }

    pub fn add_layer(
        &self,
        path: &Path,
        layer_id: &str,
        name: &str,
        width: f64,
        height: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "add_layer";
        self.validated_layer_size(OP, width, height)?;
        let (_, mut document) = load(&self.files, path, OP)?;
        require_new_layer_capacity(&document, OP)?;
        require_valid_new_id(&document, layer_id, OP)?;
        let (w, h) = (width as u32, height as u32);
        // Budget the new raster before the command or the pixel buffer exists.
        let bytes = photrez_storage::ptz_limits::decoded_rgba_bytes(u64::from(w), u64::from(h))
            .map_err(|error| map_error(&error, OP, "resource_limit"))?;
        require_new_decoded_capacity(&document, bytes, OP)?;
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayer {
                    id: layer_id.to_owned(),
                    name: name.to_owned(),
                    width,
                    height,
                    index: 0,
                    x: None,
                    y: None,
                    layer_type: None,
                    shape_params: None,
                    text_data: None,
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let bytes = usize::try_from(bytes).map_err(|_| OperationError {
            code: "resource_limit",
            message: format!("{OP}: new layer is too large"),
            next_action: next_action("resource_limit"),
        })?;
        document
            .registry
            .add_layer(&document_id, layer_id, w, h, vec![0; bytes])
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: cannot seed new layer pixels: {error}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(success(
            OP,
            &document_id,
            true,
            json!([{"layer_id": layer_id, "field": "added", "from": false, "to": true}]),
            version,
            &saved,
        ))
    }

    fn validated_layer_size(
        &self,
        operation: &str,
        width: f64,
        height: f64,
    ) -> Result<(), OperationError> {
        let limit = photrez_storage::ptz_limits::MAX_LAYER_DIMENSION as f64;
        if !width.is_finite()
            || !height.is_finite()
            || width < 1.0
            || height < 1.0
            || width > limit
            || height > limit
            || width.fract() != 0.0
            || height.fract() != 0.0
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{operation}: width and height must be whole pixels within the layer limit"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_text_layer(
        &self,
        path: &Path,
        layer_id: &str,
        name: &str,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        content: &str,
        font_family: &str,
        font_size: f64,
        color: &str,
        font_weight: Option<f64>,
        font_style: Option<&str>,
        align: Option<&str>,
        line_height: Option<f64>,
        letter_spacing: Option<f64>,
        box_mode: Option<&str>,
        box_width: Option<f64>,
        box_height: Option<f64>,
        stroke_width: Option<f64>,
        stroke_color: Option<&str>,
        stroke_align: Option<&str>,
        underline: Option<bool>,
        strikethrough: Option<bool>,
        uppercase: Option<bool>,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "add_text_layer";
        self.validated_layer_size(OP, width, height)?;
        if layer_id.is_empty() || name.is_empty() || !has_visible_ink(content) || color.is_empty() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer_id, name, content, and color are required"),
                next_action: next_action("invalid_input"),
            });
        }
        if !valid_renderer_color(color) {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: invalid color: {color}"),
                next_action: next_action("invalid_input"),
            });
        }
        if font_family.is_empty()
            || !font_size.is_finite()
            || font_size <= 0.0
            || (font_size as f32) > photrez_core::render::MAX_GLYPH_FONT_PX
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: font_family is required and font_size must be positive"),
                next_action: next_action("invalid_input"),
            });
        }
        for value in [x, y] {
            if !value.is_finite() {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: x and y must be finite"),
                    next_action: next_action("invalid_input"),
                });
            }
        }
        let numeric = [
            ("font_weight", font_weight),
            ("line_height", line_height),
            ("letter_spacing", letter_spacing),
            ("box_width", box_width),
            ("box_height", box_height),
            ("stroke_width", stroke_width),
        ];
        for (field, value) in numeric {
            if value.is_some_and(|number| !number.is_finite()) {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: {field} must be finite"),
                    next_action: next_action("invalid_input"),
                });
            }
        }
        if line_height.is_some_and(|value| value <= 0.0) {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: line_height must be positive"),
                next_action: next_action("invalid_input"),
            });
        }
        let parse_enum =
            |field: &str, value: &str, allowed: &[&str]| -> Result<(), OperationError> {
                if !allowed.contains(&value) {
                    return Err(OperationError {
                        code: "invalid_input",
                        message: format!("{OP}: unsupported {field}: {value}"),
                        next_action: next_action("invalid_input"),
                    });
                }
                Ok(())
            };
        if let Some(style) = font_style {
            parse_enum("font_style", style, &["normal", "italic"])?;
        }
        if let Some(value) = align {
            parse_enum("align", value, &["left", "center", "right"])?;
        }
        if let Some(value) = stroke_align {
            parse_enum("stroke_align", value, &["outside", "center", "inside"])?;
        }
        if stroke_width.is_some_and(|width| width < 0.0) {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: stroke_width must not be negative"),
                next_action: next_action("invalid_input"),
            });
        }
        validate_text_render_budget(
            OP,
            content,
            font_size,
            line_height,
            letter_spacing,
            stroke_width,
            match (box_mode, box_width, box_height) {
                (Some("area"), Some(box_width), Some(box_height)) => Some((
                    box_width,
                    box_height,
                    matches!(align, Some("center") | Some("right")),
                )),
                _ => None,
            },
        )?;
        if let Some(value) = stroke_color
            && !valid_renderer_color(value)
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: invalid stroke_color: {value}"),
                next_action: next_action("invalid_input"),
            });
        }
        if let Some(value) = box_mode {
            parse_enum("box_mode", value, &["point", "area"])?;
            if value == "area"
                && (!box_width.is_some_and(valid_renderer_f32_size)
                    || !box_height.is_some_and(valid_renderer_f32_size))
            {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: area text boxes need positive box_width and box_height"
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
        }
        let (_, mut document) = load(&self.files, path, OP)?;
        require_valid_new_id(&document, layer_id, OP)?;
        // Capacity before the preview rasterization below: a document
        // already at the layer limit must refuse without allocating a
        // potentially huge text bitmap first.
        require_new_layer_capacity(&document, OP)?;
        let text_data = TextData {
            content: content.to_owned(),
            font_family: font_family.to_owned(),
            font_size,
            font_weight: font_weight.unwrap_or(400.0),
            font_style: match font_style {
                Some("italic") => TextFontStyle::Italic,
                _ => TextFontStyle::Normal,
            },
            color: color.to_owned(),
            align: match align {
                Some("center") => TextAlign::Center,
                Some("right") => TextAlign::Right,
                _ => TextAlign::Left,
            },
            line_height: line_height.unwrap_or(1.2),
            letter_spacing: letter_spacing.unwrap_or(0.0),
            box_mode: match box_mode {
                Some("area") => TextBoxMode::Area,
                _ => TextBoxMode::Point,
            },
            box_width: box_width.unwrap_or(0.0),
            box_height: box_height.unwrap_or(0.0),
            stroke: if stroke_width.is_some_and(|width| width > 0.0) {
                TextStroke {
                    width: stroke_width.unwrap_or_default(),
                    color: stroke_color.unwrap_or("#000000").to_owned(),
                    align: match stroke_align {
                        Some("center") => Some(TextStrokeAlign::Center),
                        Some("inside") => Some(TextStrokeAlign::Inside),
                        _ => Some(TextStrokeAlign::Outside),
                    },
                }
            } else {
                TextStroke::default()
            },
            underline: Some(underline.unwrap_or(false)),
            strikethrough: Some(strikethrough.unwrap_or(false)),
            uppercase: Some(uppercase.unwrap_or(false)),
        };
        // Content that shapes to no ink (for example only U+200B, which
        // the bundled font has no glyph for) passes the trim check but
        // fails the load composite with EmptyInk. Refuse it here through
        // the same production rasterizer the composite uses.
        if photrez_core::render::rasterize_text_preview(&text_data, Some(photrez_core::INTER))
            .is_none()
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: text produces no visible ink"),
                next_action: next_action("invalid_input"),
            });
        }
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayerWithState {
                    id: layer_id.to_owned(),
                    name: name.to_owned(),
                    width,
                    height,
                    index: 0,
                    transform: Transform2D {
                        x,
                        y,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 1.0,
                    blend_mode: BlendMode::Normal,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Text),
                    shape_params: None,
                    text_data: Some(text_data),
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(success(
            OP,
            &document_id,
            true,
            json!([{"layer_id": layer_id, "field": OP, "from": false, "to": true}]),
            version,
            &saved,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_shape_layer(
        &self,
        path: &Path,
        layer_id: &str,
        name: &str,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        kind: &str,
        radius: Option<f64>,
        fill_color: Option<&str>,
        fill_gradient: Option<&Value>,
        stroke_color: Option<&str>,
        stroke_width: Option<f64>,
        stroke_enabled: Option<bool>,
        arrow_head: Option<bool>,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "add_shape_layer";
        self.validated_layer_size(OP, width, height)?;
        if layer_id.is_empty() || name.is_empty() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer_id and name are required"),
                next_action: next_action("invalid_input"),
            });
        }
        let known_kind = matches!(
            kind,
            "rect"
                | "ellipse"
                | "line"
                | "triangle"
                | "star"
                | "block-arrow"
                | "heart"
                | "diamond"
                | "speech-bubble"
                | "hexagon"
        );
        if !known_kind {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: unsupported shape kind: {kind}"),
                next_action: next_action("invalid_input"),
            });
        }
        for value in [x, y, radius.unwrap_or(0.0), stroke_width.unwrap_or(0.0)] {
            if !value.is_finite() {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: x, y, radius, and stroke_width must be finite"),
                    next_action: next_action("invalid_input"),
                });
            }
        }
        reject_unsupported_line_gradient(kind, fill_gradient, OP)?;
        if fill_color.is_some() && fill_gradient.is_some() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: fill_color and fill_gradient are mutually exclusive"),
                next_action: next_action("invalid_input"),
            });
        }
        if let Some(value) = fill_color
            && !valid_renderer_color(value)
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: invalid fill_color: {value}"),
                next_action: next_action("invalid_input"),
            });
        }
        if let Some(value) = stroke_color
            && !valid_renderer_color(value)
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: invalid stroke_color: {value}"),
                next_action: next_action("invalid_input"),
            });
        }
        let gradient = fill_gradient
            .map(|value| {
                let parsed =
                    serde_json::from_value::<ShapeGradient>(value.clone()).map_err(|error| {
                        OperationError {
                            code: "invalid_input",
                            message: format!("{OP}: invalid fill_gradient: {error}"),
                            next_action: next_action("invalid_input"),
                        }
                    })?;
                if parsed.stops.len() < 2
                    || !gradient_endpoints_renderable(&parsed)
                    || (parsed.kind == ShapeGradientKind::Radial
                        && !radial_radius_renderable(parsed.radius))
                    || !parsed.start.iter().all(|value| value.is_finite())
                    || !parsed.end.iter().all(|value| value.is_finite())
                    || !parsed.radius.is_finite()
                    || !parsed.stops.iter().all(|stop| {
                        stop.position.is_finite()
                            && (0.0..=1.0).contains(&stop.position)
                            && valid_renderer_color(&stop.color)
                    })
                {
                    return Err(OperationError {
                        code: "invalid_input",
                        message: format!(
                            "{OP}: fill_gradient has non-finite, out-of-range, or unrenderable color values"
                        ),
                        next_action: next_action("invalid_input"),
                    });
                }
                Ok(parsed)
            })
            .transpose()?;
        let parsed_kind =
            serde_json::from_value::<ShapeKind>(json!(kind)).map_err(|_| OperationError {
                code: "invalid_input",
                message: format!("{OP}: unsupported shape kind: {kind}"),
                next_action: next_action("invalid_input"),
            })?;
        let (_, mut document) = load(&self.files, path, OP)?;
        require_valid_new_id(&document, layer_id, OP)?;
        let shape_params = ShapeParams {
            kind: parsed_kind,
            width,
            height,
            radius: radius.unwrap_or(0.0),
            fill: if let Some(gradient) = gradient {
                ShapeFill {
                    kind: ShapeFillKind::Gradient,
                    color: gradient
                        .stops
                        .first()
                        .map_or_else(|| "#000000".to_owned(), |stop| stop.color.clone()),
                    gradient: Some(gradient),
                }
            } else {
                ShapeFill {
                    gradient: None,
                    kind: if fill_color.is_some() {
                        ShapeFillKind::Solid
                    } else {
                        ShapeFillKind::None
                    },
                    color: fill_color.unwrap_or("#000000").to_owned(),
                }
            },
            stroke: ShapeStroke {
                enabled: stroke_enabled.unwrap_or(false),
                color: stroke_color.unwrap_or("#000000").to_owned(),
                width: stroke_width.unwrap_or(1.0),
            },
            arrow_head: arrow_head.unwrap_or(false),
        };
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayerWithState {
                    id: layer_id.to_owned(),
                    name: name.to_owned(),
                    width,
                    height,
                    index: 0,
                    transform: Transform2D {
                        x,
                        y,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 1.0,
                    blend_mode: BlendMode::Normal,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Shape),
                    shape_params: Some(shape_params),
                    text_data: None,
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(success(
            OP,
            &document_id,
            true,
            json!([{"layer_id": layer_id, "field": OP, "from": false, "to": true}]),
            version,
            &saved,
        ))
    }

    // The operation's fields are part of the MCP tool schema, so the method
    // mirrors that shape instead of packing arguments into a struct.
    pub fn duplicate_layer(
        &self,
        path: &Path,
        layer_id: &str,
        new_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "duplicate_layer";
        let (_, mut document) = load(&self.files, path, OP)?;
        require_valid_new_id(&document, new_id, OP)?;
        require_duplicate_capacity(
            document
                .content_snapshot()
                .map_or(0, |content| content.layers.len()),
            1,
            OP,
        )?;
        let source = layer_by_id(&document, layer_id)
            .cloned()
            .ok_or_else(|| OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            })?;
        let (current_bytes, added_bytes) = {
            let content = document.content_snapshot().ok_or_else(|| OperationError {
                code: "internal",
                message: format!("{OP}: canonical content is missing"),
                next_action: next_action("internal"),
            })?;
            let current = content
                .layers
                .iter()
                .filter(|layer| layer.layer_type == LayerType::Raster)
                .map(raster_decoded_bytes)
                .sum();
            let added = if source.layer_type == LayerType::Raster {
                raster_decoded_bytes(&source)
            } else {
                0
            };
            (current, added)
        };
        require_duplicate_decoded_bytes(current_bytes, added_bytes, OP)?;
        // Mirror the batch guard: payload combinations core's replica
        // cannot reconstruct (typed_layer skips them) would vanish from
        // the save while the reply reports the copy added. A raster's
        // unused shapeParams DO persist (typed_layer keeps them).
        if (matches!(source.layer_type, LayerType::Raster | LayerType::Shape)
            && source.text_data.is_some())
            || (source.layer_type == LayerType::Text && source.shape_params.is_some())
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{OP}: source layer carries a payload combination a duplicate cannot persist"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        if source.layer_type == LayerType::Raster {
            let canonical = document
                .registry
                .get_layer(document.document_id(), layer_id)
                .ok_or_else(|| OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: source layer has no raster buffer"),
                    next_action: next_action("invalid_input"),
                })?;
            let (width, height, pixels) =
                (canonical.width, canonical.height, canonical.pixels.clone());
            seed_pixels(&mut document, new_id, width, height, pixels, OP)?;
        }
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::DuplicateLayer {
                    id: layer_id.to_owned(),
                    new_id: new_id.to_owned(),
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        // The source survives a duplicate. Report the new layer as added and
        // keep the source id only as provenance.
        let changes = json!([{
            "layer_id": new_id,
            "field": OP,
            "from": false,
            "to": true,
            "source_id": source.id,
        }]);
        Ok(success(OP, &document_id, true, changes, version, &saved))
    }

    pub fn merge_down(
        &self,
        path: &Path,
        layer_id: &str,
        new_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "merge_down";
        let (_, mut document) = load(&self.files, path, OP)?;
        require_new_id(&document, new_id, OP)?;
        let (bottom_id, width, height, pixels) = {
            let content = document.content_snapshot().ok_or_else(|| OperationError {
                code: "internal",
                message: format!("{OP}: canonical content is missing"),
                next_action: next_action("internal"),
            })?;
            let index = content
                .layers
                .iter()
                .position(|layer| layer.id == layer_id)
                .ok_or_else(|| OperationError {
                    code: "unknown_layer",
                    message: format!("{OP}: no layer with id {layer_id}"),
                    next_action: next_action("unknown_layer"),
                })?;
            let bottom = content
                .layers
                .get(index + 1)
                .ok_or_else(|| OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: the topmost layer has nothing below it"),
                    next_action: next_action("invalid_input"),
                })?;
            // Core gives the merged layer the lower layer's blend mode. Baked
            // pixels composite that lower layer once; keeping its blend would
            // composite it again against the layers still below the pair. A
            // non-Normal top layer has the same problem: the pair composite
            // omits the backdrop its blend expects.
            if bottom.blend_mode != BlendMode::Normal {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: cannot merge down onto a {} blend layer",
                        blend_name(&bottom.blend_mode)
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            let top = &content.layers[index];
            if top.blend_mode != BlendMode::Normal {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: cannot merge down a {} blend layer whose appearance depends on layers outside the pair",
                        blend_name(&top.blend_mode)
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            let pair = vec![content.layers[index].clone(), bottom.clone()];
            require_merge_decoded_capacity(&document, &pair, (content.width, content.height), OP)?;
            let (width, height, pixels) = composite_subset(&document, pair, OP)?;
            (bottom.id.clone(), width, height, pixels)
        };
        seed_pixels(&mut document, new_id, width, height, pixels, OP)?;
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::MergeDown {
                    id: layer_id.to_owned(),
                    merged_id: new_id.to_owned(),
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(structural_success(
            OP,
            &document_id,
            &[layer_id.to_owned(), bottom_id],
            new_id,
            version,
            &saved,
        ))
    }

    pub fn merge_selected(
        &self,
        path: &Path,
        layer_ids: &[String],
        new_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "merge_selected";
        let (_, mut document) = load(&self.files, path, OP)?;
        require_new_id(&document, new_id, OP)?;
        if layer_ids.len() < 2 {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: at least two layer ids are required"),
                next_action: next_action("invalid_input"),
            });
        }
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: format!("{OP}: canonical content is missing"),
            next_action: next_action("internal"),
        })?;
        let selected: Vec<PtzLayer> = content
            .layers
            .iter()
            .filter(|layer| layer_ids.iter().any(|id| id == &layer.id))
            .cloned()
            .collect();
        if selected.len() != layer_ids.len() {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: at least one layer id is unknown"),
                next_action: next_action("unknown_layer"),
            });
        }
        require_mergeable_subset(&selected, &content.layers, OP)?;
        require_merge_decoded_capacity(&document, &selected, (content.width, content.height), OP)?;
        let sources: Vec<String> = selected.iter().map(|layer| layer.id.clone()).collect();
        let (width, height, pixels) = composite_subset(&document, selected, OP)?;
        seed_pixels(&mut document, new_id, width, height, pixels, OP)?;
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::MergeSelected {
                    ids: layer_ids.to_vec(),
                    merged_id: new_id.to_owned(),
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(structural_success(
            OP,
            &document_id,
            &sources,
            new_id,
            version,
            &saved,
        ))
    }

    pub fn flatten(
        &self,
        path: &Path,
        new_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "flatten";
        let (_, mut document) = load(&self.files, path, OP)?;
        require_new_id(&document, new_id, OP)?;
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: format!("{OP}: canonical content is missing"),
            next_action: next_action("internal"),
        })?;
        if content.layers.len() < 2 {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: there is nothing to flatten"),
                next_action: next_action("invalid_input"),
            });
        }
        let sources: Vec<String> = content
            .layers
            .iter()
            .map(|layer| layer.id.clone())
            .collect();
        let (width, height, pixels) = composite_subset(&document, content.layers.clone(), OP)?;
        seed_pixels(&mut document, new_id, width, height, pixels, OP)?;
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::Flatten {
                    merged_id: new_id.to_owned(),
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(structural_success(
            OP,
            &document_id,
            &sources,
            new_id,
            version,
            &saved,
        ))
    }

    pub fn rasterize_layer(
        &self,
        path: &Path,
        layer_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "rasterize_layer";
        let (_, document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id)
            .cloned()
            .ok_or_else(|| OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            })?;
        if !matches!(layer.layer_type, LayerType::Shape | LayerType::Text) {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let rendered = match layer.layer_type {
            LayerType::Text => match layer.text_data.as_ref() {
                // Core's text rasterizer rejects empty ink. An empty text layer
                // still materializes as the compositor's transparent 1x1 bitmap.
                Some(data) if data.content.is_empty() => Some((1, 1, vec![0, 0, 0, 0])),
                Some(data) => {
                    photrez_core::render::rasterize_text_preview(data, Some(photrez_core::INTER))
                }
                None => None,
            },
            LayerType::Shape => layer
                .shape_params
                .as_ref()
                .and_then(photrez_core::render::rasterize_shape_preview),
            _ => None,
        };
        let Some((width, height, rgba)) = rendered else {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: the layer's content cannot be rendered to pixels"),
                next_action: next_action("invalid_input"),
            });
        };
        // The shape or text being replaced carries no decoded raster entry, so
        // only the new bitmap counts against the loader's decoded budget.
        let added =
            photrez_storage::ptz_limits::decoded_rgba_bytes(u64::from(width), u64::from(height))
                .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        require_new_decoded_capacity(&document, added, OP)?;
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::RasterizeLayer {
                id: layer_id.to_owned(),
                pixels: Some(RasterizePixels {
                    width: f64::from(width),
                    height: f64::from(height),
                    rgba,
                }),
            },
            json!([change(
                "layer_type",
                layer_id,
                json!(layer.layer_type),
                json!("raster")
            )]),
        )
    }
}

impl Agent {
    pub fn apply_basic_adjustment(
        &self,
        path: &Path,
        layer_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "apply_basic_adjustment";
        let (_, document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id)
            .cloned()
            .ok_or_else(|| OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            })?;
        let Some(adjustment) = layer.basic_adjustment.clone() else {
            return self.unchanged_loaded(OP, document, output, json!([]));
        };
        let all_zero = adjustment.brightness == 0.0
            && adjustment.contrast == 0.0
            && adjustment.saturation == 0.0;
        let pixels = if all_zero {
            None
        } else {
            let canonical = document
                .registry
                .get_layer(document.document_id(), layer_id)
                .ok_or_else(|| OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: layer has no raster buffer"),
                    next_action: next_action("invalid_input"),
                })?;
            Some(RasterizePixels {
                width: f64::from(canonical.width),
                height: f64::from(canonical.height),
                rgba: photrez_core::raster::kernel::apply_basic_adjustment(
                    &canonical.pixels,
                    adjustment.brightness,
                    adjustment.contrast,
                    adjustment.saturation,
                ),
            })
        };
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::ApplyBasicAdjustment {
                id: layer_id.to_owned(),
                pixels,
            },
            json!([change(
                "adjustment_baked",
                layer_id,
                json!(false),
                json!(true)
            )]),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{self, ErrorKind};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

    /// Owns one temp directory. Drop removes it, including on assertion panic.
    #[derive(Debug)]
    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let base = std::env::temp_dir();
            let base = fs::canonicalize(&base).unwrap_or(base);
            loop {
                let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
                let path = base.join(format!("photrez-duplicate-{}-{id}", std::process::id()));
                match Self::from_path(path) {
                    Ok(root) => return root,
                    // A stale directory from an earlier run is not our root.
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("create temp root: {err}"),
                }
            }
        }

        fn from_path(path: PathBuf) -> io::Result<Self> {
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    fn temp_root() -> TempRoot {
        TempRoot::new()
    }

    fn one_layer_document() -> LoadedDocument {
        LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap()
    }

    #[test]
    fn renderer_color_rule_matches_the_shape_rasterizer() {
        // RED before fix: parse_rgba_hex accepted "ff0000", so add_shape_layer
        // saved a color the rasterizer rejects on the next load.
        for accepted in ["#f00", "#f008", "#ff0000", "#11223344"] {
            assert!(valid_renderer_color(accepted), "{accepted} was refused");
        }
        for refused in ["ff0000", "11223344", "red", "#12", "#gggggg", ""] {
            assert!(!valid_renderer_color(refused), "{refused} was accepted");
        }
    }

    #[test]
    fn new_layer_id_check_enforces_ptz_syntax() {
        // RED before fix: "shape one" passed require_new_id and the saver
        // stored it; the loader rejects that id when the file is reopened.
        let document = one_layer_document();
        assert!(require_valid_new_id(&document, "shape_one", "test").is_ok());
        assert_eq!(
            require_valid_new_id(&document, "shape one", "test")
                .unwrap_err()
                .code,
            "invalid_input"
        );
        assert!(require_valid_new_id(&document, "background", "test").is_err());
    }

    #[test]
    fn add_layer_validates_the_new_id_before_applying() {
        // RED before fix: add_layer checked only uniqueness, so an empty id
        // reached core and the saver wrote a file the loader rejects.
        // GREEN: the shared preflight refuses empty ids; unused ids still work.
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let output = root.0.join("output.ptz");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        one_layer_document()
            .save_to_no_replace(&agent.files, &input, &agent.save_stream)
            .expect("save document");

        let error = agent
            .add_layer(&input, "", "Empty", 1.0, 1.0, &output)
            .expect_err("empty id must be refused");
        assert_eq!(error.code, "invalid_input");

        let result = agent
            .add_layer(&input, "fresh", "Fresh", 1.0, 1.0, &output)
            .expect("valid unused id");
        assert_eq!(result["changed"], true);
    }

    #[test]
    fn layer_count_guard_covers_metadata_only_layers() {
        // RED before fix: a 201st shape layer added no PNG entry, so the
        // archive budget passed and the loader refused the saved file.
        let mut document = one_layer_document();
        let document_id = document.document_id().to_owned();
        for n in 0..199 {
            document
                .registry
                .apply_command(
                    &document_id,
                    envelope(Command::AddLayer {
                        id: format!("shape-{n}"),
                        name: "Shape".to_owned(),
                        width: 1.0,
                        height: 1.0,
                        index: 0,
                        x: None,
                        y: None,
                        layer_type: Some(LayerType::Shape),
                        shape_params: Some(ShapeParams {
                            width: 1.0,
                            height: 1.0,
                            ..Default::default()
                        }),
                        text_data: None,
                    }),
                )
                .unwrap();
        }
        assert_eq!(document.content_snapshot().unwrap().layers.len(), 200);
        assert!(validate_layer_count(&document, "test").is_ok());
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayer {
                    id: "shape-199".to_owned(),
                    name: "Shape".to_owned(),
                    width: 1.0,
                    height: 1.0,
                    index: 0,
                    x: None,
                    y: None,
                    layer_type: Some(LayerType::Shape),
                    shape_params: Some(ShapeParams {
                        width: 1.0,
                        height: 1.0,
                        ..Default::default()
                    }),
                    text_data: None,
                }),
            )
            .unwrap();
        assert_eq!(
            validate_layer_count(&document, "test").unwrap_err().code,
            "resource_limit"
        );
    }

    #[test]
    fn duplicate_capacity_rejects_only_above_the_limit() {
        // RED before fix: no projected check existed, so the save-time count
        // guard was the only rejection and a duplicate command was applied first.
        // GREEN: a duplicate landing exactly on the limit passes.
        let limit = photrez_storage::ptz_limits::MAX_LAYER_COUNT;
        assert!(require_duplicate_capacity(limit - 1, 1, "test").is_ok());
        assert_eq!(
            require_duplicate_capacity(limit, 1, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
    }

    #[test]
    fn duplicate_decoded_budget_rejects_before_raster_copy() {
        // RED before fix: duplicate_layer cloned raster pixels before the
        // save-time archive budget refused a stack over 1 GiB.
        // GREEN: reject a projected over-budget duplicate before the pixel copy;
        // an exact-limit projection remains valid.
        const LIMIT: u64 = photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES;
        assert!(require_duplicate_decoded_bytes(LIMIT - 4, 4, "test").is_ok());
        assert_eq!(
            require_duplicate_decoded_bytes(LIMIT - 4, 8, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
        let source = include_str!("structural.rs");
        let duplicate = source
            .split("pub fn duplicate_layer(")
            .nth(1)
            .expect("duplicate_layer")
            .split("pub fn merge_down(")
            .next()
            .expect("duplicate body");
        let preflight = duplicate
            .find("require_duplicate_decoded_bytes(current_bytes, added_bytes, OP)?")
            .expect("decoded-size preflight");
        let clone = duplicate
            .find("pixels.clone()")
            .expect("raster pixel clone");
        assert!(
            preflight < clone,
            "preflight must run before the pixel copy"
        );
    }

    #[test]
    fn merge_decoded_budget_rejects_before_compositing() {
        // RED before fix: a merge kept every selected raster and added a
        // canvas-sized raster, so the saved stack exceeded 1 GiB and only the
        // loader refused it after the bake and raster encoding.
        // GREEN: the projected total is refused before the canvas-sized
        // composite exists; removing rasters frees their bytes.
        const LIMIT: u64 = photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES;
        assert!(require_merge_decoded_bytes(LIMIT - 4, 0, 4, "test").is_ok());
        assert_eq!(
            require_merge_decoded_bytes(LIMIT - 4, 0, 8, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
        assert!(
            require_merge_decoded_bytes(LIMIT, LIMIT, 4, "test").is_ok(),
            "raster bytes freed by the merge are subtracted"
        );
        let source = include_str!("structural.rs");
        for function in ["pub fn merge_down(", "pub fn merge_selected("] {
            let body = source
                .split(function)
                .nth(1)
                .expect("merge body")
                .split("pub fn ")
                .next()
                .expect("merge body end");
            let checked = body
                .find("require_merge_decoded_capacity(")
                .expect("merge budget preflight");
            let composite = body.find("composite_subset(").expect("merge composite");
            assert!(
                checked < composite,
                "{function} must budget before compositing"
            );
        }
    }

    #[test]
    fn new_raster_budget_is_checked_before_allocation() {
        // RED before fix: add_layer, paint_gradient and add_image_layer checked
        // only the layer count, so a stack over the decoded budget was built
        // and the loader refused the saved file afterwards.
        // GREEN: the projected total is refused before the raster exists, and a
        // total exactly on the limit stays valid.
        const LIMIT: u64 = photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES;
        let document = one_layer_document();
        let held = document_raster_decoded_bytes(&document);
        assert!(held <= LIMIT, "test fixture already over budget");
        assert!(
            require_new_decoded_capacity(&document, LIMIT - held, "test").is_ok(),
            "a total exactly on the limit is valid"
        );
        assert_eq!(
            require_new_decoded_capacity(&document, LIMIT - held + 4, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );

        let source = include_str!("structural.rs");
        let add_layer = source
            .split("pub fn add_layer(")
            .nth(1)
            .expect("add_layer")
            .split("pub fn ")
            .next()
            .expect("add_layer body");
        let checked = add_layer
            .find("require_new_decoded_capacity(&document, bytes, OP)?")
            .expect("add_layer projected check");
        let applied = add_layer
            .find("Command::AddLayer {")
            .expect("add_layer command");
        assert!(
            checked < applied,
            "add_layer must budget before the command allocates pixels"
        );

        let gradient = source
            .split("pub fn paint_gradient(")
            .nth(1)
            .expect("paint_gradient")
            .split("pub fn ")
            .next()
            .expect("paint_gradient body");
        let budgeted = gradient
            .find("require_new_decoded_capacity(&document, projected, OP)?")
            .expect("paint_gradient projected check");
        let rasterize = gradient
            .find("rasterize_gradient_preview(")
            .expect("gradient rasterizer");
        assert!(
            budgeted < rasterize,
            "paint_gradient must budget before rendering the raster"
        );

        let rasterize_layer = source
            .split("pub fn rasterize_layer(")
            .nth(1)
            .expect("rasterize_layer")
            .split("pub fn apply_basic_adjustment(")
            .next()
            .expect("rasterize_layer body");
        let raster_budget = rasterize_layer
            .find("require_new_decoded_capacity(&document, added, OP)?")
            .expect("rasterize_layer projected check");
        let raster_apply = rasterize_layer
            .find("self.mutate_loaded(")
            .expect("rasterize_layer command");
        assert!(
            raster_budget < raster_apply,
            "rasterize_layer must budget before the command encodes the bitmap"
        );

        // The image path has no in-source preflight: the budget closure runs
        // inside the probe-first decoder, so the unbounded decoder must not be
        // reachable from it.
        let image = source
            .split("pub fn add_image_layer(")
            .nth(1)
            .expect("add_image_layer")
            .split("pub fn ")
            .next()
            .expect("add_image_layer body");
        assert!(
            image.contains("decode_import_authorized_with_budget(&self.files, &image,"),
            "add_image_layer must budget between the probe and the decode"
        );
    }

    #[test]
    fn duplicate_layer_preflight_runs_before_raster_copy() {
        // RED before fix: an at-limit document with a raster source that has no
        // buffer reached the raster lookup and reported invalid_input from the
        // copy step, or applied DuplicateLayer before the save-time guard.
        // GREEN: the projected count is refused with resource_limit first.
        let root = temp_root();
        let input = root.0.join("at-limit.ptz");
        let output = root.0.join("copy.ptz");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let mut document = one_layer_document();
        let document_id = document.document_id().to_owned();
        for n in 0..198 {
            document
                .registry
                .apply_command(
                    &document_id,
                    envelope(Command::AddLayer {
                        id: format!("shape-{n}"),
                        name: "Shape".to_owned(),
                        width: 1.0,
                        height: 1.0,
                        index: 0,
                        x: None,
                        y: None,
                        layer_type: Some(LayerType::Shape),
                        shape_params: Some(ShapeParams {
                            width: 1.0,
                            height: 1.0,
                            ..Default::default()
                        }),
                        text_data: None,
                    }),
                )
                .unwrap();
        }
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayer {
                    id: "empty-raster".to_owned(),
                    name: "Empty".to_owned(),
                    width: 1.0,
                    height: 1.0,
                    index: 0,
                    x: None,
                    y: None,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                }),
            )
            .unwrap();
        seed_pixels(
            &mut document,
            "empty-raster",
            1,
            1,
            vec![255, 0, 0, 255],
            "test",
        )
        .expect("raster source has pixels");
        assert_eq!(document.content_snapshot().unwrap().layers.len(), 200);
        document
            .save_to_no_replace(&agent.files, &input, &agent.save_stream)
            .expect("save at-limit document");

        let error = agent
            .duplicate_layer(&input, "empty-raster", "copy", &output)
            .expect_err("one more layer must exceed the limit");
        assert_eq!(error.code, "resource_limit", "error: {}", error.message);
        assert!(
            error.message.contains("produces 201 layers"),
            "the preflight must reject before the raster copy: {}",
            error.message
        );
    }

    #[test]
    fn duplicate_layer_reports_the_new_layer_as_added() {
        // RED before fix: structural_success reported from:true/to:false for
        // the source, implying it was removed although the duplicate keeps it.
        // GREEN: the change names the new layer as added and retains the source
        // id only as provenance.
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let output = root.0.join("copy.ptz");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let document = one_layer_document();
        document
            .save_to_no_replace(&agent.files, &input, &agent.save_stream)
            .expect("save input");

        let result = agent
            .duplicate_layer(&input, "background", "copy", &output)
            .expect("duplicate layer");
        assert_eq!(result["changed"], true);
        let record = &result["changes"][0];
        assert_eq!(record["layer_id"], "copy");
        assert_eq!(record["from"], false);
        assert_eq!(record["to"], true);
        assert_eq!(record["source_id"], "background");

        let after = agent.inspect(&output).expect("inspect output");
        let ids: Vec<&str> = after["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|layer| layer["layer_id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"background"), "source survives: {ids:?}");
        assert!(ids.contains(&"copy"), "new layer is saved: {ids:?}");
    }

    #[test]
    fn apply_basic_adjustment_reports_the_baked_transition() {
        // RED before fix: clients saw a baked adjustment move from true to false.
        // GREEN: baking reports false to true.
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let output = root.0.join("baked.ptz");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let mut document = one_layer_document();
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::SetAdjustment {
                    id: "background".to_owned(),
                    adjustment: Some(photrez_core::document::content::BasicAdjustment {
                        brightness: 20.0,
                        contrast: 0.0,
                        saturation: 0.0,
                    }),
                }),
            )
            .expect("set adjustment");
        document
            .save_to_no_replace(&agent.files, &input, &agent.save_stream)
            .expect("save input");

        let result = agent
            .apply_basic_adjustment(&input, "background", &output)
            .expect("apply adjustment");
        let record = &result["changes"][0];
        assert_eq!(record["field"], "adjustment_baked");
        assert_eq!(record["from"], false);
        assert_eq!(record["to"], true);
    }

    #[test]
    fn add_layer_rejects_a_layer_beyond_the_limit_before_allocating() {
        // RED before fix: add_layer loaded the document and let the core build
        // the 201st layer before the post-save loader guard refused it. GREEN:
        // 199 -> 200 succeeds, and 200 -> 201 fails without writing an output.
        let root = temp_root();
        let input = root.0.join("full.ptz");
        let output = root.0.join("added.ptz");
        let rejected = root.0.join("rejected.ptz");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let mut document = one_layer_document();
        let document_id = document.document_id().to_owned();
        for n in 0..198 {
            document
                .registry
                .apply_command(
                    &document_id,
                    envelope(Command::AddLayer {
                        id: format!("shape-{n}"),
                        name: "Shape".to_owned(),
                        width: 1.0,
                        height: 1.0,
                        index: 0,
                        x: None,
                        y: None,
                        layer_type: Some(LayerType::Shape),
                        shape_params: Some(ShapeParams {
                            width: 1.0,
                            height: 1.0,
                            ..Default::default()
                        }),
                        text_data: None,
                    }),
                )
                .unwrap();
        }
        assert_eq!(document.content_snapshot().unwrap().layers.len(), 199);
        document
            .save_to_no_replace(&agent.files, &input, &agent.save_stream)
            .expect("save 199 layers");

        agent
            .add_layer(&input, "shape-198", "Shape", 1.0, 1.0, &output)
            .expect("199 to 200 is allowed");
        assert!(output.exists(), "the 200th layer is saved");

        let error = agent
            .add_layer(&output, "shape-199", "Shape", 1.0, 1.0, &rejected)
            .expect_err("200 to 201 is refused");
        assert_eq!(error.code, "resource_limit");
        assert!(!rejected.exists(), "the refused layer wrote no output");
    }

    #[test]
    fn add_text_layer_refuses_content_that_shapes_to_no_ink() {
        // RED before fix: U+200B passed the trim check, saved, and failed
        // the load composite with EmptyInk. GREEN: refused at add time
        // through the production rasterizer; ordinary text still adds.
        let root = temp_root();
        let input = root.0.join("seed.ptz");
        let output = root.0.join("zw.ptz");
        let accepted = root.0.join("accepted.ptz");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let document = one_layer_document();
        document
            .save_to_no_replace(&agent.files, &input, &agent.save_stream)
            .expect("seed saves");

        let error = agent
            .add_text_layer(
                &input, "zw", "ZW", 24.0, 24.0, 0.0, 0.0, "\u{200b}", "Inter", 16.0, "#000000",
                None, None, None, None, None, None, None, None, None, None, None, None, None, None,
                &output,
            )
            .expect_err("zero-width-only content shapes to no ink");
        assert_eq!(error.code, "invalid_input");
        assert!(!output.exists(), "no output is published");

        agent
            .add_text_layer(
                &input, "a", "A", 24.0, 24.0, 0.0, 0.0, "A", "Inter", 16.0, "#000000", None, None,
                None, None, None, None, None, None, None, None, None, None, None, None, &accepted,
            )
            .expect("ordinary text still adds");
        assert!(accepted.exists());
    }

    #[test]
    fn rasterize_layer_materializes_an_empty_text_layer() {
        // RED before fix: an empty text layer has no glyphs, so the preview
        // rasterizer returned None and the operation was refused. GREEN: it
        // materializes the compositor's transparent 1x1 bitmap.
        let root = temp_root();
        let input = root.0.join("empty-text.ptz");
        let output = root.0.join("rasterized.ptz");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let mut document = one_layer_document();
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayer {
                    id: "empty-text".to_owned(),
                    name: "Text".to_owned(),
                    width: 1.0,
                    height: 1.0,
                    index: 0,
                    x: None,
                    y: None,
                    layer_type: Some(LayerType::Text),
                    shape_params: None,
                    text_data: Some(TextData::default()),
                }),
            )
            .expect("core adds an empty text layer");
        document
            .save_to_no_replace(&agent.files, &input, &agent.save_stream)
            .expect("save input");

        agent
            .rasterize_layer(&input, "empty-text", &output)
            .expect("an empty text layer rasterizes to a transparent bitmap");
        let (_, rasterized) = load(&agent.files, &output, "test").expect("output loads");
        let layer = layer_by_id(&rasterized, "empty-text").expect("the layer survives");
        assert!(matches!(layer.layer_type, LayerType::Raster));
        assert_eq!((layer.width, layer.height), (1.0, 1.0));
    }

    #[test]
    fn delete_layer_reports_the_removed_layer_as_deleted() {
        // RED before fix: the record said from:true/to:false, so a deleted
        // layer was reported as still present, and the checked snapshot was
        // discarded by a second load. GREEN: the record shows deletion and
        // the checked document goes straight to mutate_loaded.
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let output = root.0.join("deleted.ptz");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        one_layer_document()
            .save_to_no_replace(&agent.files, &input, &agent.save_stream)
            .expect("save input");

        let result = agent
            .delete_layer(&input, "background", &output)
            .expect("delete layer");
        assert_eq!(result["changed"], true);
        let record = &result["changes"][0];
        assert_eq!(record["layer_id"], "background");
        assert_eq!(record["field"], "deleted");
        assert_eq!(record["from"], false);
        assert_eq!(record["to"], true);

        let after = agent.inspect(&output).expect("inspect output");
        let ids: Vec<&str> = after["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|layer| layer["layer_id"].as_str().unwrap())
            .collect();
        assert!(!ids.contains(&"background"), "layer was removed: {ids:?}");

        let body = include_str!("structural.rs")
            .split("pub fn delete_layer(")
            .nth(1)
            .expect("delete_layer")
            .split("pub fn add_layer(")
            .next()
            .expect("delete_layer body only");
        assert!(
            body.contains("mutate_loaded("),
            "reuses the checked document"
        );
        assert!(!body.contains("self.mutate("), "no second load by path");
    }

    #[test]
    fn area_text_box_uses_renderer_f32_limits() {
        // RED before fix: 1e300 passed the f64 check but became infinity as
        // f32, and 1e-300 became zero; the renderer then refused the box.
        // GREEN: both are refused before the layer is saved.
        assert!(valid_renderer_f32_size(120.0));
        assert!(!valid_renderer_f32_size(1e300));
        assert!(!valid_renderer_f32_size(1e-300));
        assert!(!valid_renderer_f32_size(f64::NAN));
    }

    #[test]
    fn extreme_text_sizes_exceed_the_renderable_bitmap() {
        // RED before fix: font_size and stroke_width only had to be finite, so
        // 1e10 was saved and the renderer overflowed its pixel allocation.
        assert!(validate_text_render_budget("test", "A", 24.0, None, None, None, None).is_ok());
        assert!(validate_text_render_budget("test", "A", 1e10, None, None, None, None).is_err());
        assert!(
            validate_text_render_budget("test", "A", 24.0, None, None, Some(1e10), None).is_err()
        );
        assert!(
            validate_text_render_budget("test", "A", 24.0, None, Some(1e10), None, None).is_err()
        );
        let long = "A".repeat(2048);
        assert!(validate_text_render_budget("test", &long, 24.0, None, None, None, None).is_err());
    }

    #[test]
    fn area_text_box_is_budgeted_by_the_renderer_bitmap() {
        // RED before fix: the area check only required a finite f32, so a
        // 1e20 x 80 centered box was saved and the renderer refused it at load.
        // GREEN: a centered box allocates a scratch bitmap as wide as the box,
        // so the 1 GiB per-bitmap budget refuses it; 120 x 80 stays valid.
        let centered = |width| Some((width, 80.0, true));
        assert!(
            validate_text_render_budget("test", "A", 24.0, None, None, None, centered(120.0))
                .is_ok()
        );
        assert!(
            validate_text_render_budget("test", "A", 24.0, None, None, None, centered(1e20))
                .is_err()
        );
        // A left-aligned box keeps the measured advance, so a huge width is
        // harmless and stays accepted.
        assert!(
            validate_text_render_budget(
                "test",
                "A",
                24.0,
                None,
                None,
                None,
                Some((1e20, 80.0, false))
            )
            .is_ok()
        );
        // The renderer refuses a zero, negative, or f32-overflowing side before
        // it allocates, so the same sides must be refused here.
        assert!(
            validate_text_render_budget(
                "test",
                "A",
                24.0,
                None,
                None,
                None,
                Some((120.0, 0.0, true))
            )
            .is_err()
        );
        assert!(
            validate_text_render_budget(
                "test",
                "A",
                24.0,
                None,
                None,
                None,
                Some((120.0, -1.0, true))
            )
            .is_err()
        );
        assert!(
            validate_text_render_budget(
                "test",
                "A",
                24.0,
                None,
                None,
                None,
                Some((120.0, 1e300, true))
            )
            .is_err()
        );
    }

    /// RED: the area budget counted source lines, so a wrapped layout passed
    /// here and the renderer refused the 1 GiB scratch allocation at load.
    /// GREEN: the character count bounds the laid-out lines, so the wrapped
    /// bitmap is budgeted before the layer is saved.
    #[test]
    fn area_text_budget_counts_wrapped_lines_not_source_lines() {
        let content = "A ".repeat(128);
        let area = Some((2048.0, 300000.0, true));
        assert!(
            validate_text_render_budget("test", &content, 24.0, Some(4166.67), None, None, area)
                .is_err(),
            "a wrapped scratch bitmap above the renderer budget must be refused"
        );
        assert!(
            validate_text_render_budget(
                "test",
                "Ag",
                24.0,
                Some(1.2),
                None,
                None,
                Some((2048.0, 300.0, true))
            )
            .is_ok(),
            "ordinary area text stays accepted"
        );
        // The renderer casts the box height to f32 (99.9999999 becomes
        // 100.0) and yields a third run at line top 100; budgeting with f64
        // values accepted a scratch bitmap above the limit.
        assert!(
            validate_text_render_budget(
                "test",
                "A\nA\nA",
                100.0,
                Some(0.5),
                None,
                None,
                Some((1_800_000.0, 99.999_999_9, true))
            )
            .is_err(),
            "the f32-rounded box height must budget the third run"
        );
        // Glyph height above the line height shifts visible runs past the
        // box: Inter glyphs at font size 10000 with line height 1000 still
        // yield seven runs in a 1000-high box, not two.
        assert!(
            validate_text_render_budget(
                "test",
                &"A ".repeat(128),
                10_000.0,
                Some(0.1),
                None,
                None,
                Some((30_000.0, 1_000.0, true))
            )
            .is_err(),
            "the glyph-height offset must budget the extra visible runs"
        );
        // Metrics that round to zero as f32 are refused before saving.
        assert!(
            validate_text_render_budget("test", "A", 1e-50, None, None, None, None).is_err(),
            "a font size rounding to zero as f32 must be refused"
        );
        assert!(
            validate_text_render_budget("test", "A", 24.0, Some(1e-50), None, None, None).is_err(),
            "a line height rounding to zero as f32 must be refused"
        );
        // The renderer rounds each scratch dimension up before multiplying:
        // a 6,560,000-wide box needs 6,560,024 x 41 x 4 bytes, over the cap,
        // while 6,500,000 stays under it.
        assert!(
            validate_text_render_budget(
                "test",
                "A",
                24.0,
                None,
                None,
                None,
                Some((6_560_000.0, 80.0, true))
            )
            .is_err(),
            "the rounded scratch dimensions exceed the byte budget"
        );
        assert!(
            validate_text_render_budget(
                "test",
                "A",
                24.0,
                None,
                None,
                None,
                Some((6_500_000.0, 80.0, true))
            )
            .is_ok(),
            "a nearby narrower box stays accepted"
        );
        // The renderer stops at the box height, so a long paragraph whose
        // character bound alone would exceed the byte budget stays accepted
        // when the box only holds a few lines.
        let paragraph = "A ".repeat(20_000);
        assert!(
            validate_text_render_budget(
                "test",
                &paragraph,
                16.0,
                Some(1.2),
                None,
                None,
                Some((800.0, 400.0, true))
            )
            .is_ok(),
            "a long paragraph in a short box stays accepted"
        );
    }

    /// RED: an id with a space was saved here and refused by the editor on
    /// open. GREEN: the editor's id rule refuses it before anything is
    /// written, and a hyphenated id still creates.
    #[test]
    fn create_document_refuses_an_id_the_editor_cannot_open() {
        let root = temp_root();
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let output = root.0.join("poster.ptz");
        let error = agent
            .create_document("poster draft", "Poster", 640.0, 360.0, &output)
            .expect_err("an id with a space is refused");
        assert_eq!(error.code, "invalid_input");
        assert!(!output.exists(), "no file is written for a refused id");
        agent
            .create_document("poster-draft", "Poster", 640.0, 360.0, &output)
            .expect("a hyphenated id still creates");
        assert!(output.exists(), "the valid create publishes its file");
    }

    /// RED: the authorized absolute path was published even when a non-Unicode
    /// component made the reply path lossy. GREEN: the create is refused before
    /// anything is written.
    #[cfg(unix)]
    #[test]
    fn create_document_refuses_a_non_unicode_output_path_before_writing() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let root = temp_root();
        let output = root
            .0
            .join(OsString::from_vec(b"created-\xff.ptz".to_vec()));
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let error = agent
            .create_document("doc", "Doc", 640.0, 360.0, &output)
            .expect_err("a lossy reply path is refused");
        assert_eq!(error.code, "invalid_input");
        assert!(!output.exists(), "no file is written under a lossy name");
    }

    #[test]
    fn merge_subset_guard_covers_backdrop_blends() {
        // RED before fix: a contiguous subset whose lowest layer used Multiply
        // baked the subset composite as Normal and changed the rendering, and a
        // Multiply upper layer blended against an omitted backdrop.
        // GREEN: any non-Normal selected layer is refused; an all-Normal
        // contiguous subset passes.
        let mut document = one_layer_document();
        let document_id = document.document_id().to_owned();
        for id in ["top", "bottom"] {
            document
                .registry
                .apply_command(
                    &document_id,
                    envelope(Command::AddLayer {
                        id: id.to_owned(),
                        name: id.to_owned(),
                        width: 1.0,
                        height: 1.0,
                        index: 0,
                        x: None,
                        y: None,
                        layer_type: None,
                        shape_params: None,
                        text_data: None,
                    }),
                )
                .unwrap();
        }
        let layers = document.content_snapshot().unwrap().layers.clone();
        let normal = vec![layers[0].clone(), layers[1].clone()];
        assert!(require_mergeable_subset(&normal, &layers, "test").is_ok());

        let mut blended = normal.clone();
        blended.last_mut().unwrap().blend_mode = BlendMode::Multiply;
        assert_eq!(
            require_mergeable_subset(&blended, &layers, "test")
                .unwrap_err()
                .code,
            "invalid_input"
        );

        // A non-Normal upper layer blends with the excluded backdrop too: the
        // subset composite below it is not the backdrop its blend expects.
        let mut upper_blended = normal.clone();
        upper_blended.first_mut().unwrap().blend_mode = BlendMode::Multiply;
        assert_eq!(
            require_mergeable_subset(&upper_blended, &layers, "test")
                .unwrap_err()
                .code,
            "invalid_input"
        );

        let sparse = vec![layers[0].clone(), layers[2].clone()];
        assert!(
            require_mergeable_subset(&sparse, &layers, "test")
                .unwrap_err()
                .message
                .contains("contiguous")
        );
    }

    #[test]
    fn whitespace_only_text_has_no_ink() {
        // RED before fix: whitespace-only content passed the empty check and
        // saved a text layer the rasterizer painted as nothing.
        // GREEN: whitespace is refused; a single glyph remains valid.
        for blank in ["", " ", "\t\n  ", "\u{00a0}"] {
            assert!(
                !has_visible_ink(blank),
                "whitespace was accepted: {blank:?}"
            );
        }
        assert!(has_visible_ink("A"));
        assert!(has_visible_ink(" A "));
    }

    #[test]
    fn line_shape_rejects_gradient_fill() {
        // RED before fix: a line accepted fill_gradient, which the shape
        // rasterizer cannot paint; closed shapes use the same data safely.
        // GREEN: only line gradients are refused, and the mutual-exclusion rule
        // still applies to closed shapes.
        let gradient =
            json!({"kind": "linear", "start": [0, 0], "end": [1, 1], "radius": 0, "stops": []});
        assert_eq!(
            reject_unsupported_line_gradient("line", Some(&gradient), "test")
                .unwrap_err()
                .code,
            "invalid_input"
        );
        assert!(reject_unsupported_line_gradient("line", None, "test").is_ok());
        assert!(reject_unsupported_line_gradient("rect", Some(&gradient), "test").is_ok());
        assert!(reject_unsupported_line_gradient("ellipse", Some(&gradient), "test").is_ok());
    }
}
