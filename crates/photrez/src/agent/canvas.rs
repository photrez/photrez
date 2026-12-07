use super::error::next_action;
use std::path::Path;

use photrez_core::document::content::{LayerType, PtzLayer};
use photrez_core::pixel::export::encode_image;
use photrez_core::protocol::Command;
use photrez_core::render::{rasterize_text_preview, shape_raster_dimensions};
use serde_json::{Value, json};

use crate::services::image_files::write_export_new_target;

use super::Agent;
use super::error::{OperationError, map_error, map_error_with_output};
use super::input::{load, parse_rgba_hex};
use super::result::display_path;

/// Core mints one Background when a fill is requested and none exists. Count it
/// before publication, because the loader rejects a saved stack above the limit.
pub(crate) fn validate_crop_layer_count(
    layers: &[PtzLayer],
    adds_background: bool,
    operation: &str,
) -> Result<(), OperationError> {
    let count = layers.len() + usize::from(adds_background);
    if count > crate::services::ptz_limits::MAX_LAYER_COUNT {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: crop produces {count} layers; the PTZ limit is {}",
                crate::services::ptz_limits::MAX_LAYER_COUNT
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

fn decoded_bytes(width: f64, height: f64) -> u64 {
    crate::services::ptz_limits::decoded_rgba_bytes(width as u64, height as u64).unwrap_or(0)
}

/// Core stores shape and text in document.json; only rasters and a baked
/// Background fill occupy the decoded RGBA budget. A crop keeps every raster
/// (destructive crops only shrink them). A fill bakes the Background at the
/// output size: core mints one when none exists, and replaces the first
/// Background with an output-sized raster. Every other Background keeps its
/// bytes, so only the first one gives up its old count.
pub(crate) fn validate_crop_decoded_bytes(
    layers: &[PtzLayer],
    fills_background: bool,
    width: f64,
    height: f64,
    operation: &str,
) -> Result<(), OperationError> {
    let mut replaces_background = false;
    let mut total: u64 = 0;
    for layer in layers
        .iter()
        .filter(|layer| layer.layer_type == LayerType::Raster)
    {
        let replaces =
            fills_background && !replaces_background && layer.is_background == Some(true);
        if replaces {
            replaces_background = true;
            total = total.saturating_add(decoded_bytes(width, height));
        } else {
            total = total.saturating_add(decoded_bytes(layer.width, layer.height));
        }
    }
    if fills_background && !replaces_background {
        total = total.saturating_add(decoded_bytes(width, height));
    }
    if total > crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: crop projects {total} decoded bytes; the per-document limit is {}",
                crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// Core refuses a crop whose final canvas exceeds the layer dimension. Check
/// the effective size before loading: an explicit target overrides the crop
/// rectangle, so validating the rectangle itself would reject valid targets.
pub(crate) fn validate_crop_output_size(
    width: f64,
    height: f64,
    target_width: Option<f64>,
    target_height: Option<f64>,
    operation: &str,
) -> Result<(), OperationError> {
    let final_width = target_width.unwrap_or(width);
    let final_height = target_height.unwrap_or(height);
    let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
    if final_width > limit || final_height > limit {
        return Err(OperationError {
            code: "invalid_input",
            message: format!("{operation}: crop output size must be within the layer limit"),
            next_action: next_action("invalid_input"),
        });
    }
    Ok(())
}

/// The compositor rasterizes shapes and text before placing them. Its bounds
/// come from that bitmap, not from the metadata box.
fn rendered_layer_size(layer: &PtzLayer) -> (f64, f64) {
    match layer.layer_type {
        LayerType::Shape => layer
            .shape_params
            .as_ref()
            .and_then(shape_raster_dimensions)
            .map(|(width, height)| (f64::from(width), f64::from(height)))
            .unwrap_or((layer.width, layer.height)),
        LayerType::Text => match layer.text_data.as_ref() {
            Some(data) if data.content.is_empty() => (1.0, 1.0),
            Some(data) => rasterize_text_preview(data, None)
                .map(|(width, height, _)| (f64::from(width), f64::from(height)))
                .unwrap_or((layer.width, layer.height)),
            None => (layer.width, layer.height),
        },
        _ => (layer.width, layer.height),
    }
}

/// Quarter turns must be exact. `cos(-90°)` is about 6.1e-17, which moves a
/// corner that sits exactly on the crop edge far enough to fail the bounds
/// check at large coordinates.
/// Normalize to (-180, 180], mirroring core's normalize_rotation.
fn normalize_degrees(mut degrees: f64) -> f64 {
    degrees %= 360.0;
    if degrees > 180.0 {
        degrees -= 360.0;
    }
    if degrees < -180.0 {
        degrees += 360.0;
    }
    degrees
}

fn cos_sin_degrees(degrees: f64) -> (f64, f64) {
    match degrees.rem_euclid(360.0) {
        0.0 => (1.0, 0.0),
        90.0 => (0.0, 1.0),
        180.0 => (-1.0, 0.0),
        270.0 => (0.0, -1.0),
        normalized => (normalized.to_radians().cos(), normalized.to_radians().sin()),
    }
}

/// Pixel baking cannot clip a shape or text layer: its parameters survive and
/// the artwork returns when the canvas grows. Refuse that destructive crop.
/// Corners and crop rotation follow the compositor and the core crop mapping:
/// `x`/`y` is the bitmap origin, and rotation happens about the crop center.
/// Core then scales the rotated crop coordinates onto the final canvas, so the
/// bounds test uses the final size, not the crop rectangle.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reject_destructive_parametric_crossings(
    layers: &[PtzLayer],
    destructive: bool,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rotation: f64,
    target_width: Option<f64>,
    target_height: Option<f64>,
    operation: &str,
) -> Result<(), OperationError> {
    if !destructive {
        return Ok(());
    }
    let final_width = target_width.unwrap_or(width);
    let final_height = target_height.unwrap_or(height);
    let resize_x = final_width / width;
    let resize_y = final_height / height;
    let crop_center_x = x + width / 2.0;
    let crop_center_y = y + height / 2.0;
    // Core reduces the crop rotation modulo 360 before it subtracts the value
    // from a layer angle. Use the same reduced value here, or a whole-turn crop
    // rounds a real layer rotation away in the subtraction below.
    let reduced_rotation = rotation % 360.0;
    // Share core's crop coefficients exactly (including quarter turns):
    // a locally recomputed variant drifts at huge coordinates and lets
    // the guard accept bounds core then saves elsewhere.
    let (crop_cos, crop_sin) = photrez_core::engine::crop_cos_sin(reduced_rotation);
    // A locked raster keeps its placement and pixels under a destructive
    // crop (the bake skips it), so pixels outside the output would
    // survive a crop that asked to discard them. Refuse those here.
    let locked_raster_outside = layers.iter().any(|layer| {
        if !layer.locked || layer.layer_type != LayerType::Raster {
            return false;
        }
        let (bitmap_width, bitmap_height) = rendered_layer_size(layer);
        // An empty raster has no pixels, so nothing can survive the crop.
        if bitmap_width == 0.0 || bitmap_height == 0.0 {
            return false;
        }
        let transform = &layer.transform;
        let signed_scale_x = transform.scale_x * if transform.flip_h { -1.0 } else { 1.0 };
        let signed_scale_y = transform.scale_y * if transform.flip_v { -1.0 } else { 1.0 };
        let center_x = transform.x + (bitmap_width * transform.scale_x.abs()) / 2.0;
        let center_y = transform.y + (bitmap_height * transform.scale_y.abs()) / 2.0;
        let theta = transform.rotation.to_radians();
        let (cos, sin) = (theta.cos(), theta.sin());
        [
            (0.0, 0.0),
            (bitmap_width, 0.0),
            (0.0, bitmap_height),
            (bitmap_width, bitmap_height),
        ]
        .into_iter()
        .any(|(corner_x, corner_y)| {
            let local_x = (corner_x - bitmap_width / 2.0) * signed_scale_x;
            let local_y = (corner_y - bitmap_height / 2.0) * signed_scale_y;
            let final_x = center_x + local_x * cos - local_y * sin;
            let final_y = center_y + local_x * sin + local_y * cos;
            final_x < -f64::EPSILON
                || final_y < -f64::EPSILON
                || final_x > final_width + f64::EPSILON
                || final_y > final_height + f64::EPSILON
        })
    });
    if locked_raster_outside {
        return Err(OperationError {
            code: "invalid_input",
            message: format!(
                "{operation}: a destructive crop cannot discard pixels from a locked raster layer outside the output; unlock it, crop around it, or set delete_cropped_pixels to false"
            ),
            next_action: next_action("invalid_input"),
        });
    }
    let crossing = layers.iter().any(|layer| {
        if !matches!(layer.layer_type, LayerType::Shape | LayerType::Text) {
            return false;
        }
        // The compositor paints nothing for blank text, so its placeholder
        // box must not count as artwork crossing the crop. Underline and
        // strikethrough still paint over blank runs, so those layers stay
        // checked.
        if layer.layer_type == LayerType::Text
            && layer.text_data.as_ref().is_some_and(|data| {
                data.content.trim().is_empty()
                    && data.underline != Some(true)
                    && data.strikethrough != Some(true)
            })
        {
            return false;
        }
        let (bitmap_width, bitmap_height) = rendered_layer_size(layer);
        let transform = &layer.transform;
        let signed_scale_x = transform.scale_x * if transform.flip_h { -1.0 } else { 1.0 };
        let signed_scale_y = transform.scale_y * if transform.flip_v { -1.0 } else { 1.0 };
        let slack = f64::EPSILON;
        // Core maps the metadata box through the crop, then the compositor
        // places the rendered bitmap around that mapped center. Locked layers
        // keep their transform unchanged.
        let (final_scale_x, final_scale_y, final_rotation, final_center_x, final_center_y) =
            if layer.locked {
                (
                    signed_scale_x,
                    signed_scale_y,
                    transform.rotation,
                    transform.x + (bitmap_width * transform.scale_x.abs()) / 2.0,
                    transform.y + (bitmap_height * transform.scale_y.abs()) / 2.0,
                )
            } else {
                let metadata_width = layer.width;
                let metadata_height = layer.height;
                let metadata_center_x =
                    transform.x + (metadata_width * transform.scale_x.abs()) / 2.0;
                let metadata_center_y =
                    transform.y + (metadata_height * transform.scale_y.abs()) / 2.0;
                let offset_x = metadata_center_x - crop_center_x;
                let offset_y = metadata_center_y - crop_center_y;
                let rotated_x = offset_x * crop_cos - offset_y * crop_sin;
                let rotated_y = offset_x * crop_sin + offset_y * crop_cos;
                let mapped_center_x = (width / 2.0 + rotated_x) * resize_x;
                let mapped_center_y = (height / 2.0 + rotated_y) * resize_y;
                let final_scale_x = transform.scale_x * resize_x;
                let final_scale_y = transform.scale_y * resize_y;
                (
                    final_scale_x * if transform.flip_h { -1.0 } else { 1.0 },
                    final_scale_y * if transform.flip_v { -1.0 } else { 1.0 },
                    // Normalize the layer angle first, as core does:
                    // subtracting from a huge finite angle rounds in
                    // binary64 and changes the placed angle.
                    normalize_degrees(transform.rotation) - reduced_rotation,
                    mapped_center_x + (bitmap_width - metadata_width) * final_scale_x.abs() / 2.0,
                    mapped_center_y + (bitmap_height - metadata_height) * final_scale_y.abs() / 2.0,
                )
            };
        // Locked layers keep their raw rotation, and the compositor
        // converts that raw value with to_radians. Reducing it modulo
        // 360 here would disagree for huge finite angles, whose radian
        // conversion loses the whole turns.
        let (final_cos, final_sin) = if layer.locked {
            let theta = transform.rotation.to_radians();
            (theta.cos(), theta.sin())
        } else {
            cos_sin_degrees(final_rotation)
        };
        [
            (0.0, 0.0),
            (bitmap_width, 0.0),
            (0.0, bitmap_height),
            (bitmap_width, bitmap_height),
        ]
        .into_iter()
        .any(|(corner_x, corner_y)| {
            let local_x = (corner_x - bitmap_width / 2.0) * final_scale_x;
            let local_y = (corner_y - bitmap_height / 2.0) * final_scale_y;
            let final_x = final_center_x + local_x * final_cos - local_y * final_sin;
            let final_y = final_center_y + local_x * final_sin + local_y * final_cos;
            final_x < -slack
                || final_y < -slack
                || final_x > final_width + slack
                || final_y > final_height + slack
        })
    });
    if crossing {
        return Err(OperationError {
            code: "invalid_input",
            message: format!(
                "{operation}: a destructive crop cannot clip a shape or text layer crossing the crop; rasterize it first or set delete_cropped_pixels to false"
            ),
            next_action: next_action("invalid_input"),
        });
    }
    Ok(())
}

impl Agent {
    pub fn render(&self, path: &Path, output: &Path) -> Result<Value, OperationError> {
        let (input, document) = load(&self.files, path, "render_document")?;
        let target = self
            .files
            .authorize_output_target(output)
            .map_err(|error| map_error(&error, "render_document", "write_failed"))?;
        let output_path = target.as_path();
        // The reply names the PNG as JSON text. A lossy conversion would point
        // the caller at a different name, so refuse before writing instead of
        // returning a path that does not open.
        if output_path.to_str().is_none() {
            return Err(OperationError {
                code: "invalid_input",
                message: "render_document: output path must be valid Unicode so the reply can name the saved file"
                    .to_owned(),
                next_action: next_action("invalid_input"),
            });
        }
        let (width, height, rgba) = document.canonical_rgba();
        let png =
            encode_image(width, height, rgba, "png", 100).map_err(|error| OperationError {
                code: "internal",
                message: format!("render_document: PNG encode failed: {error}"),
                next_action: next_action("internal"),
            })?;
        write_export_new_target(&target, &png).map_err(|error| {
            map_error_with_output(&error, "render_document", "write_failed", output_path)
        })?;
        let version = document
            .registry
            .get_history_version(document.document_id());
        Ok(json!({
            "operation": "render_document",
            "ok": true,
            "changed": false,
            "document_id": document.document_id(),
            "changes": [],
            "document_version": version,
            "source_path": display_path(&input),
            "output_path": display_path(output_path),
            "dimensions": {"width": width, "height": height},
            "error": null,
        }))
    }

    pub fn resize_canvas(
        &self,
        path: &Path,
        width: f64,
        height: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "resize_canvas";
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
        if !width.is_finite()
            || !height.is_finite()
            || width.fract() != 0.0
            || height.fract() != 0.0
            || width < 1.0
            || height < 1.0
            || width > limit
            || height > limit
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{OP}: dimensions must be whole pixels, finite, and within the layer limit"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, document) = load(&self.files, path, OP)?;
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: format!("{OP}: canonical content is missing"),
            next_action: next_action("internal"),
        })?;
        if (content.width - width).abs() < f64::EPSILON
            && (content.height - height).abs() < f64::EPSILON
        {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let changes = json!([{"layer_id": null, "field": "canvas", "from": {"width": content.width, "height": content.height}, "to": {"width": width, "height": height}}]);
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::ResizeCanvas { width, height },
            changes,
        )
    }

    pub fn crop_canvas(
        &self,
        path: &Path,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "crop_canvas";
        let values = [x, y, width, height];
        if values.iter().any(|value| !value.is_finite())
            || width.fract() != 0.0
            || height.fract() != 0.0
            || width < 1.0
            || height < 1.0
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{OP}: crop needs finite values, whole pixels, and a positive size"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
        if width > limit || height > limit {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: crop size must be within the layer limit"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, document) = load(&self.files, path, OP)?;
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: format!("{OP}: canonical content is missing"),
            next_action: next_action("internal"),
        })?;
        if x == 0.0
            && y == 0.0
            && (content.width - width).abs() < f64::EPSILON
            && (content.height - height).abs() < f64::EPSILON
            && content.selection.is_none()
        {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let mut changes = vec![
            json!({"layer_id": null, "field": "crop", "from": {"x": 0.0, "y": 0.0, "width": content.width, "height": content.height}, "to": {"x": x, "y": y, "width": width, "height": height}}),
        ];
        // Core clears the selection on crop; report it from the pre-crop state.
        if let Some(selection) = &content.selection {
            changes.push(json!({
                "layer_id": null,
                "field": "selection",
                "from": selection,
                "to": null
            }));
        }
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::CropCanvas {
                x,
                y,
                width,
                height,
            },
            json!(changes),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_crop(
        &self,
        path: &Path,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        rotation: Option<f64>,
        target_width: Option<f64>,
        target_height: Option<f64>,
        delete_cropped_pixels: Option<bool>,
        fill_background: Option<&str>,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "apply_crop";
        let values = [x, y, width, height];
        if values.iter().any(|value| !value.is_finite())
            || width.fract() != 0.0
            || height.fract() != 0.0
            || width < 1.0
            || height < 1.0
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{OP}: crop needs finite values, whole pixels, and a positive size"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        if target_width.is_some() != target_height.is_some() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: target_width and target_height must be supplied together"),
                next_action: next_action("invalid_input"),
            });
        }
        if rotation.is_some_and(|value| !value.is_finite())
            || target_width
                .is_some_and(|value| !value.is_finite() || value.fract() != 0.0 || value <= 0.0)
            || target_height
                .is_some_and(|value| !value.is_finite() || value.fract() != 0.0 || value <= 0.0)
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: rotation and target size must be finite whole pixels"),
                next_action: next_action("invalid_input"),
            });
        }
        validate_crop_output_size(width, height, target_width, target_height, OP)?;
        let fill = fill_background
            .map(|value| {
                parse_rgba_hex(value).ok_or_else(|| OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: invalid fill_background: {value}"),
                    next_action: next_action("invalid_input"),
                })
            })
            .transpose()?;
        // A full-canvas crop still discards pixels of layers that extend past
        // the canvas. Route every request through core, as the live bridge
        // does; only core can decide whether the document actually changes.
        let (_, document) = load(&self.files, path, OP)?;
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: format!("{OP}: canonical content is missing"),
            next_action: next_action("internal"),
        })?;
        let destructive = delete_cropped_pixels.unwrap_or(true);
        let adds_background = fill.is_some()
            && !content
                .layers
                .iter()
                .any(|layer| layer.is_background == Some(true));
        validate_crop_layer_count(&content.layers, adds_background, OP)?;
        validate_crop_decoded_bytes(
            &content.layers,
            fill.is_some(),
            target_width.unwrap_or(width),
            target_height.unwrap_or(height),
            OP,
        )?;
        reject_destructive_parametric_crossings(
            &content.layers,
            destructive,
            x,
            y,
            width,
            height,
            rotation.unwrap_or(0.0),
            target_width,
            target_height,
            OP,
        )?;
        // The fill pass replaces the Background bitmap even when pixel
        // deletion is off, so fill plus keep-pixels would silently discard
        // the existing Background. Refuse that combination here; a fill
        // with no existing Background still creates one, and a destructive
        // crop keeps the existing bake. A hidden or zero-opacity
        // Background cannot display the fill at all, so refuse that too.
        if fill.is_some()
            && let Some(background) = content
                .layers
                .iter()
                .find(|layer| layer.is_background == Some(true))
        {
            // The fill bakes an opaque bitmap into the Background's own
            // layer; anywhere but the bottom of the stack that would hide
            // every layer beneath it in the exported result. The stack is
            // top-first, so the bottom is the last index.
            if content
                .layers
                .iter()
                .position(|layer| layer.is_background == Some(true))
                .is_some_and(|position| position + 1 != content.layers.len())
            {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: fill_background requires the Background to be the bottom layer"
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            if background.layer_type != LayerType::Raster {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: fill_background requires a raster Background; this Background has no raster buffer to fill"
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            if background.opacity != 1.0 || background.has_adjustments == Some(true) {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: fill_background cannot be baked into a Background with opacity or adjustments; reset them to identity or omit fill_background"
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            if background.locked {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: fill_background cannot replace a locked Background; unlock it or omit fill_background"
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            if !background.visible || (background.opacity * 255.0).round() == 0.0 {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: fill_background cannot be displayed by the hidden or transparent Background; unhide it or omit fill_background"
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            if !destructive {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: fill_background with delete_cropped_pixels=false would replace the existing Background pixels; set delete_cropped_pixels=true or omit fill_background"
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
        }
        let mut changes = vec![
            json!({"layer_id": null, "field": "crop", "from": {"x": 0.0, "y": 0.0, "width": content.width, "height": content.height}, "to": {"x": x, "y": y, "width": width, "height": height, "canvas_width": target_width.unwrap_or(width), "canvas_height": target_height.unwrap_or(height)}}),
        ];
        if let Some(selection) = &content.selection {
            changes.push(json!({
                "layer_id": null,
                "field": "selection",
                "from": selection,
                "to": null
            }));
        }
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::ApplyCrop {
                x,
                y,
                width,
                height,
                rotation,
                target_width,
                target_height,
                delete_cropped_pixels: destructive,
                fill_background: fill,
            },
            json!(changes),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::document::LoadedDocument;
    use photrez_core::document::layer_params::ShapeParams;
    use std::fs;
    use std::io::{self, ErrorKind};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/bounded-raster.ptz");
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
                let path = base.join(format!("photrez-crop-noop-{}-{id}", std::process::id()));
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

    #[test]
    fn apply_crop_output_limit_uses_the_effective_target_size() {
        // RED before fix: a 16385x2 target passed the finite/positive guards,
        // core refused the oversized output and mutate_loaded returned internal.
        // GREEN: the effective target is checked against the limit before load.
        let err =
            validate_crop_output_size(100.0, 100.0, Some(16_385.0), Some(2.0), "test").unwrap_err();
        assert_eq!(err.code, "invalid_input");
        assert!(validate_crop_output_size(100.0, 100.0, Some(16_384.0), Some(2.0), "test").is_ok());
        assert!(validate_crop_output_size(100.0, 100.0, None, None, "test").is_ok());
        // An explicit valid target still overrides an oversized crop rectangle.
        assert!(
            validate_crop_output_size(20_000.0, 20_000.0, Some(100.0), Some(100.0), "test").is_ok()
        );
        // Without a target, the crop rectangle is the effective size.
        assert_eq!(
            validate_crop_output_size(20_000.0, 2.0, None, None, "test")
                .unwrap_err()
                .code,
            "invalid_input"
        );
    }

    // Red/green proof: the old `!extra && bounds match` branch returned
    // changed:false and saved the outside layer untouched. Green: the request
    // reaches core, which reports the destructive crop as a change.
    // Temp dir proof: exclusive create skips a stale id; Drop cleans up on panic.
    #[test]
    fn full_canvas_apply_crop_reaches_core_when_layer_is_outside() {
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let moved = root.0.join("moved.ptz");
        let output = root.0.join("output.ptz");
        fs::write(&input, FIXTURE).expect("write fixture");

        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let inspected = agent.inspect(&input).expect("inspect fixture");
        let width = inspected["dimensions"]["width"].as_f64().unwrap();
        let height = inspected["dimensions"]["height"].as_f64().unwrap();
        let layer_id = inspected["layers"][0]["layer_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let moved_result = agent
            .transform_layer(
                &input, &layer_id, 1.0, 0.0, 1.0, 1.0, 0.0, false, false, &moved,
            )
            .expect("move layer outside the canvas");
        assert_eq!(moved_result["changed"], true);

        let result = agent
            .apply_crop(
                &moved, 0.0, 0.0, width, height, None, None, None, None, None, &output,
            )
            .expect("apply full-canvas crop");
        assert_eq!(
            result["changed"], true,
            "a full-canvas destructive crop must not be skipped"
        );
    }

    #[test]
    fn fill_with_kept_pixels_refuses_an_existing_background() {
        // RED before fix: the fill pass replaced the Background bitmap even
        // with delete_cropped_pixels=false, discarding its kept pixels.
        // GREEN: the combination is refused before anything is saved.
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let marked = root.0.join("marked.ptz");
        let output = root.0.join("output.ptz");
        fs::write(&input, FIXTURE).expect("write fixture");

        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let inspected = agent.inspect(&input).expect("inspect fixture");
        let width = inspected["dimensions"]["width"].as_f64().unwrap();
        let height = inspected["dimensions"]["height"].as_f64().unwrap();
        let layers = inspected["layers"].as_array().expect("layers");
        let background_id = layers
            .iter()
            .find(|layer| layer["is_background"] == json!(true))
            .map(|layer| layer["layer_id"].as_str().unwrap().to_owned())
            .unwrap_or_else(|| layers[0]["layer_id"].as_str().unwrap().to_owned());
        let source = if layers
            .iter()
            .any(|layer| layer["is_background"] == json!(true))
        {
            &input
        } else {
            agent
                .set_background_flag(&input, &background_id, &marked)
                .expect("mark the fixture layer as Background");
            &marked
        };

        let error = agent
            .apply_crop(
                source,
                0.0,
                0.0,
                width,
                height,
                None,
                None,
                None,
                Some(false),
                Some("#FF0000"),
                &output,
            )
            .expect_err("fill with kept pixels must not replace the Background");
        assert_eq!(error.code, "invalid_input");
        assert!(!output.exists(), "no crop output is published");

        // A hidden Background cannot display the fill either, even for a
        // destructive crop.
        let hidden = root.0.join("hidden.ptz");
        agent
            .set_layer_visibility(source, &background_id, false, &hidden)
            .expect("hide the background");
        let error = agent
            .apply_crop(
                &hidden,
                0.0,
                0.0,
                width,
                height,
                None,
                None,
                None,
                Some(true),
                Some("#FF0000"),
                &output,
            )
            .expect_err("a hidden background cannot display the fill");
        assert_eq!(error.code, "invalid_input");
        assert!(!output.exists(), "no crop output is published");
    }

    /// RED: `render_document` published a PNG under a name that
    /// `display_path` rewrote with a replacement character, so the caller could
    /// not open the reported path. GREEN: a non-Unicode output path is refused
    /// before the PNG is written, matching the PTZ save path.
    #[cfg(unix)]
    #[test]
    fn render_refuses_a_non_unicode_output_path_before_writing() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let root = temp_root();
        let input = root.0.join("input.ptz");
        fs::write(&input, FIXTURE).expect("write fixture");
        let output = root.0.join(OsString::from_vec(b"output-\xff.png".to_vec()));

        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let error = agent
            .render(&input, &output)
            .expect_err("a lossy reply path is refused");

        assert_eq!(error.code, "invalid_input");
        assert!(
            !output.exists(),
            "no PNG is written under a name the reply cannot represent"
        );
    }

    /// RED: `create_dir_all` joined a stale directory from an earlier run, and
    /// an assertion panic skipped the manual cleanup.
    /// GREEN: `TempRoot::new` skips stale ids; the acquired path is refused on a
    /// deliberate collision and Drop removes it even during unwinding.
    #[test]
    fn temp_root_refuses_taken_path_and_removes_directory_on_drop() {
        let root = temp_root();
        let path = root.0.clone();

        let err = TempRoot::from_path(path.clone()).expect_err("taken path must be refused");
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);

        drop(root);
        assert!(!path.exists());
    }

    // Red/green proof: before the layer-limit guard an oversized crop passed
    // validation and reached document load (a filesystem error). With the guard
    // the method returns invalid_input before any document access.
    #[test]
    fn crop_canvas_rejects_oversized_size_without_document() {
        let agent = Agent::new(&[], &[]).expect("empty roots are valid");
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
        let path = Path::new("missing.ptz");
        let output = Path::new("out.png");

        let wide = agent
            .crop_canvas(path, 0.0, 0.0, limit + 1.0, 10.0, output)
            .expect_err("oversized width must be refused");
        assert_eq!(wide.code, "invalid_input");
        assert!(wide.message.contains("layer limit"));

        let tall = agent
            .crop_canvas(path, 0.0, 0.0, 10.0, limit + 1.0, output)
            .expect_err("oversized height must be refused");
        assert_eq!(tall.code, "invalid_input");
        assert!(tall.message.contains("layer limit"));
    }

    #[test]
    fn apply_crop_rejects_a_half_target_pair_before_load() {
        // RED before fix: a lone target_width reached core, which answered
        // E_INVALID only after the document had been loaded.
        // GREEN: the pair is refused as invalid_input before any document read.
        let agent = Agent::new(&[], &[]).expect("empty roots are valid");
        let error = agent
            .apply_crop(
                Path::new("missing.ptz"),
                0.0,
                0.0,
                2.0,
                1.0,
                None,
                Some(4.0),
                None,
                None,
                None,
                Path::new("out.ptz"),
            )
            .expect_err("a half pair must be refused");
        assert_eq!(error.code, "invalid_input");
        assert!(error.message.contains("together"));
    }

    #[test]
    fn crop_layer_count_counts_the_fill_background() {
        // RED before fix: a full 200-layer stack plus a fill saved 201 layers.
        // GREEN: the minted Background is counted, and an at-limit stack stays
        // valid when no layer is added.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let base = document.content_snapshot().unwrap().layers[0].clone();
        let at_limit: Vec<PtzLayer> = (0..200).map(|_| base.clone()).collect();
        assert!(validate_crop_layer_count(&at_limit, false, "test").is_ok());
        assert_eq!(
            validate_crop_layer_count(&at_limit, true, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
        let below: Vec<PtzLayer> = (0..199).map(|_| base.clone()).collect();
        assert!(validate_crop_layer_count(&below, true, "test").is_ok());
    }

    #[test]
    fn crop_replaces_a_baked_background_with_the_output_size() {
        // RED before fix: a fill only added a new raster when no Background
        // existed. An existing Background was counted at its old size, so a
        // 1x1 Background plus three 8192x8192 rasters passed a 8192x8193
        // target, while core bakes the Background at the output size.
        // GREEN: a fill replaces the Background byte count with the output
        // size; a projection exactly on the limit stays valid.
        const LIMIT: u64 = crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES;
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let background = document.content_snapshot().unwrap().layers[0].clone();
        let mut raster = background.clone();
        raster.is_background = Some(false);
        raster.width = 8_192.0;
        raster.height = 8_192.0; // 256 MiB each
        let with_background: Vec<PtzLayer> = std::iter::once(background.clone())
            .chain((0..3).map(|_| raster.clone()))
            .collect(); // 768 MiB plus the 1x1 Background
        let without_background: Vec<PtzLayer> = (0..3).map(|_| raster.clone()).collect();

        // No fill keeps the retained rasters under the limit.
        assert!(
            validate_crop_decoded_bytes(&with_background, false, 8_192.0, 8_192.0, "test").is_ok()
        );
        // A minted fill plus the retained rasters is exactly 1 GiB: allowed.
        assert!(
            validate_crop_decoded_bytes(&without_background, true, 8_192.0, 8_192.0, "test")
                .is_ok()
        );
        // A baked Background replaces the old 1x1 count with the output size,
        // so the same total applies and stays within the limit.
        assert!(
            validate_crop_decoded_bytes(&with_background, true, 8_192.0, 8_192.0, "test").is_ok()
        );
        assert_eq!(decoded_bytes(8_192.0, 8_192.0) * 4, LIMIT);
        // One extra row on the baked Background pushes the projection over.
        assert_eq!(
            validate_crop_decoded_bytes(&with_background, true, 8_192.0, 8_193.0, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
    }

    #[test]
    fn crop_budgets_only_the_first_background_replaced_by_the_fill() {
        // RED before fix: every Background was budgeted at the fill size, but
        // core replaces only the first one. A second Background kept its own
        // bytes, so a projection that fit the budget still ran out of memory in
        // the writer, and a projection that fit was rejected in the other
        // direction when the fill was larger than the Background it replaced.
        const LIMIT: u64 = crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES;
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let first = document.content_snapshot().unwrap().layers[0].clone();
        assert_eq!(first.is_background, Some(true));
        let mut second = first.clone();
        second.width = 8_192.0;
        second.height = 8_192.0; // 256 MiB
        let mut other = second.clone();
        other.is_background = Some(false);

        // A 1x1 first Background, a 256 MiB second Background, 768 MiB of other
        // rasters, and a 64 MiB fill need 1088 MiB. Budgeting both Backgrounds
        // at the fill size reported only 896 MiB.
        let two_backgrounds: Vec<PtzLayer> = std::iter::once(first.clone())
            .chain(std::iter::once(second.clone()))
            .chain((0..3).map(|_| other.clone()))
            .collect();
        assert!(
            decoded_bytes(4_096.0, 4_096.0) + decoded_bytes(8_192.0, 8_192.0) * 4 > LIMIT,
            "the projection must exceed the limit when only one Background is replaced"
        );
        assert_eq!(
            validate_crop_decoded_bytes(&two_backgrounds, true, 4_096.0, 4_096.0, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );

        // A 256 MiB fill, two 1x1 Backgrounds, and 640 MiB of other rasters need
        // 896 MiB. Budgeting both Backgrounds at the fill size reported 1152 MiB
        // and rejected an output that fits.
        let mut tiny_second = first.clone();
        tiny_second.width = 1.0;
        tiny_second.height = 1.0;
        let fitting: Vec<PtzLayer> = std::iter::once(first.clone())
            .chain(std::iter::once(tiny_second))
            .chain(std::iter::once(other.clone()))
            .chain(std::iter::once(other.clone()))
            .chain(std::iter::once({
                let mut half = other.clone();
                half.width = 4_096.0;
                half
            }))
            .collect();
        assert!(validate_crop_decoded_bytes(&fitting, true, 8_192.0, 8_192.0, "test").is_ok());
    }

    #[test]
    fn destructive_crop_refuses_crossing_parametric_layers() {
        // RED before fix: a crossing shape kept its parameters, so its artwork
        // returned when the canvas grew again.
        // GREEN: destructive crossings are refused; raster layers and the
        // non-destructive path remain available.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut layers = document.content_snapshot().unwrap().layers.clone();
        let mut shape = layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.width = 2.0;
        shape.height = 1.0;
        shape.transform.x = 0.5;
        layers.push(shape);
        assert!(
            reject_destructive_parametric_crossings(
                &layers, true, 0.0, 0.0, 1.0, 1.0, 0.0, None, None, "test"
            )
            .is_err()
        );
        assert!(
            reject_destructive_parametric_crossings(
                &layers, false, 0.0, 0.0, 1.0, 1.0, 0.0, None, None, "test"
            )
            .is_ok()
        );
        let raster = vec![layers[0].clone()];
        assert!(
            reject_destructive_parametric_crossings(
                &raster, true, 0.0, 0.0, 1.0, 1.0, 0.0, None, None, "test"
            )
            .is_ok()
        );
    }

    #[test]
    fn locked_crossing_uses_the_unchanged_position() {
        // RED before fix: every parametric layer was mapped through the crop,
        // so a locked shape left outside the smaller canvas was accepted.
        // GREEN: locked corners are checked where core leaves them. An unlocked
        // rectangle still uses its transformed position and stays acceptable.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.shape_params = Some(ShapeParams {
            width: 2.0,
            height: 2.0,
            ..Default::default()
        });
        shape.width = 2.0;
        shape.height = 2.0;
        shape.transform.x = 0.0;
        shape.transform.y = 0.0;
        shape.locked = true;

        assert_eq!(
            reject_destructive_parametric_crossings(
                &[shape.clone()],
                true,
                0.0,
                0.0,
                2.0,
                2.0,
                0.0,
                Some(1.0),
                Some(1.0),
                "test"
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );

        shape.locked = false;
        assert!(
            reject_destructive_parametric_crossings(
                &[shape.clone()],
                true,
                0.0,
                0.0,
                2.0,
                2.0,
                0.0,
                Some(1.0),
                Some(1.0),
                "test"
            )
            .is_ok()
        );

        shape.transform.x = 2.0;
        shape.transform.y = 2.0;
        assert!(
            reject_destructive_parametric_crossings(
                &[shape],
                true,
                2.0,
                2.0,
                2.0,
                2.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_ok()
        );
    }

    #[test]
    fn locked_crop_bounds_use_the_compositor_angle_conversion() {
        // RED before fix: the guard reduced the locked layer's huge angle
        // modulo 360 (to zero), while the compositor converts the raw
        // angle to radians, so the placement disagreed and a crossing
        // corner passed. GREEN: locked layers use the raw conversion.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.shape_params = Some(ShapeParams {
            width: 16.0,
            height: 8.0,
            ..Default::default()
        });
        shape.width = 16.0;
        shape.height = 8.0;
        shape.locked = true;

        shape.transform.rotation = 0.0;
        assert!(
            reject_destructive_parametric_crossings(
                &[shape.clone()],
                true,
                0.0,
                0.0,
                16.0,
                8.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_ok(),
            "a locked rectangle at zero rotation that fits still passes"
        );

        shape.transform.rotation = 360.0 * (1u64 << 50) as f64;
        assert!(
            reject_destructive_parametric_crossings(
                &[shape],
                true,
                0.0,
                0.0,
                16.0,
                8.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_err(),
            "the compositor-effective placement crosses the bottom edge"
        );
    }

    #[test]
    fn unlocked_crop_bounds_normalize_the_layer_rotation_first() {
        // RED before fix: subtracting the crop rotation from 2^60 rounded
        // to an 8-degree placement that fit; core normalizes first and
        // places the rectangle at 16 degrees, crossing the output.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.shape_params = Some(ShapeParams {
            width: 16.0,
            height: 8.0,
            ..Default::default()
        });
        shape.width = 16.0;
        shape.height = 8.0;
        shape.transform.x = 1.0;
        shape.transform.y = 1.5;
        shape.transform.rotation = (1u64 << 60) as f64;
        assert!(
            reject_destructive_parametric_crossings(
                &[shape],
                true,
                0.0,
                0.0,
                18.0,
                11.0,
                120.0,
                None,
                None,
                "test"
            )
            .is_err(),
            "the normalized 16-degree placement crosses the crop"
        );
    }

    #[test]
    fn destructive_crop_refuses_pixels_left_in_a_locked_raster() {
        // RED before fix: the bake skips locked rasters, so a destructive
        // crop reported success while keeping pixels it was asked to cut.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut raster = document.content_snapshot().unwrap().layers[0].clone();
        raster.width = 64.0;
        raster.height = 64.0;
        raster.locked = true;
        assert!(
            reject_destructive_parametric_crossings(
                &[raster.clone()],
                true,
                0.0,
                0.0,
                32.0,
                64.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_err(),
            "half the locked raster lies outside the output"
        );
        assert!(
            reject_destructive_parametric_crossings(
                &[raster],
                true,
                0.0,
                0.0,
                64.0,
                64.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_ok(),
            "a locked raster fully inside the output still passes"
        );
    }

    #[test]
    fn full_canvas_crop_clears_a_persisted_selection() {
        // RED before fix: a full-canvas crop returned unchanged and left the
        // selection in the saved document.
        // GREEN: a selection keeps the request on the CropCanvas path, which
        // clears it and reports the change.
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let selected = root.0.join("selected.ptz");
        let output = root.0.join("output.ptz");
        fs::write(&input, FIXTURE).expect("write fixture");
        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let inspected = agent.inspect(&input).expect("inspect fixture");
        let width = inspected["dimensions"]["width"].as_f64().unwrap();
        let height = inspected["dimensions"]["height"].as_f64().unwrap();

        let marked = agent
            .set_selection(&input, 0.0, 0.0, 1.0, 1.0, 0.0, &selected)
            .expect("set selection");
        assert_eq!(marked["changed"], true);

        let result = agent
            .crop_canvas(&selected, 0.0, 0.0, width, height, &output)
            .expect("crop full canvas");
        assert_eq!(result["changed"], true);
        let after = agent.inspect(&output).expect("inspect output");
        assert!(after["selection"].is_null());
    }

    #[test]
    fn crossing_check_uses_the_rendered_shape_bitmap() {
        // RED before fix: the crossing check used the metadata box, so a
        // stroked shape whose painted bitmap extended past the crop was kept.
        // GREEN: the compositor's rasterized bitmap size is used instead.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        let params = ShapeParams {
            width: 1.0,
            height: 1.0,
            stroke: photrez_core::document::layer_params::ShapeStroke {
                enabled: true,
                width: 2.0,
                ..Default::default()
            },
            ..Default::default()
        };
        shape.shape_params = Some(params);
        shape.transform.x = 0.0;
        shape.transform.y = 0.0;

        assert!(
            reject_destructive_parametric_crossings(
                &[shape],
                true,
                0.0,
                0.0,
                1.0,
                1.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_err()
        );
    }

    #[test]
    fn destructive_crop_checks_corners_after_crop_rotation() {
        // RED before fix: the guard ignored crop rotation, so a wide shape that
        // fits a short canvas was accepted even though core rotates it upright
        // and paints it outside the canvas.
        // GREEN: corners are mapped with the core crop rotation; at zero
        // rotation the same shape stays inside and is allowed.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        let params = ShapeParams {
            width: 8.0,
            height: 1.0,
            ..Default::default()
        };
        shape.shape_params = Some(params);
        shape.transform.x = 0.0;
        shape.transform.y = 0.5;

        assert!(
            reject_destructive_parametric_crossings(
                &[shape.clone()],
                true,
                0.0,
                0.0,
                10.0,
                2.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_ok()
        );
        assert_eq!(
            reject_destructive_parametric_crossings(
                &[shape],
                true,
                0.0,
                0.0,
                10.0,
                2.0,
                90.0,
                None,
                None,
                "test"
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );
    }

    #[test]
    fn whole_turn_crop_rotation_does_not_hide_a_layer_rotation() {
        // RED before fix: the layer-angle subtraction used the raw crop
        // rotation, so a crop of `360 * 2^50` degrees rounded a 15 degree
        // layer rotation away while core kept it.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.width = 16.0;
        shape.height = 8.0;
        shape.shape_params = Some(ShapeParams {
            width: 16.0,
            height: 8.0,
            ..Default::default()
        });
        shape.transform.x = 0.0;
        shape.transform.y = 0.0;
        shape.transform.rotation = 15.0;
        shape.locked = false;

        let whole_turn = 360.0 * 2f64.powi(50);
        for rotation in [0.0, whole_turn] {
            assert!(
                reject_destructive_parametric_crossings(
                    &[shape.clone()],
                    true,
                    0.0,
                    0.0,
                    16.0,
                    8.0,
                    rotation,
                    None,
                    None,
                    "test"
                )
                .is_err(),
                "crop rotation {rotation} must not hide the layer rotation"
            );
        }
        let mut flat = shape;
        flat.transform.rotation = 0.0;
        assert!(
            reject_destructive_parametric_crossings(
                &[flat],
                true,
                0.0,
                0.0,
                16.0,
                8.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_ok(),
            "an unrotated rectangle that fits stays accepted"
        );
    }

    #[test]
    fn rotated_crossing_uses_the_rendered_bitmap_center() {
        // RED before fix: the old extent used the metadata box, so a stroked
        // shape whose painted corners left the crop after its own rotation was
        // accepted and its parameters survived the destructive bake.
        // GREEN: the centre and corners come from the same rendered bitmap the
        // compositor places, for any layer rotation.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.shape_params = Some(ShapeParams {
            width: 1.0,
            height: 1.0,
            stroke: photrez_core::document::layer_params::ShapeStroke {
                enabled: true,
                width: 2.0,
                ..Default::default()
            },
            ..Default::default()
        });
        shape.transform.x = 2.0;
        shape.transform.y = 2.0;
        shape.transform.rotation = 45.0;

        assert_eq!(
            reject_destructive_parametric_crossings(
                &[shape],
                true,
                0.0,
                0.0,
                8.0,
                8.0,
                0.0,
                None,
                None,
                "test"
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );
    }

    #[test]
    fn destructive_crop_checks_bounds_after_target_resize() {
        // RED before fix: the guard had no target size and compared corners
        // only with the crop rectangle, so the resized canvas was absent from
        // the verdict.
        // GREEN: corners are mapped through the core resize/rotation chain and
        // checked on the final canvas. With no target the crop rectangle stays
        // the final canvas and the same request is still accepted.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.shape_params = Some(ShapeParams {
            width: 8.0,
            height: 1.0,
            ..Default::default()
        });
        shape.transform.x = 0.0;
        shape.transform.y = 0.5;

        // A half-width target shrinks the layer onto the final canvas; it still
        // fits, so the request must not be refused for the resize alone.
        assert!(
            reject_destructive_parametric_crossings(
                &[shape.clone()],
                true,
                0.0,
                0.0,
                10.0,
                2.0,
                0.0,
                Some(5.0),
                Some(2.0),
                "test"
            )
            .is_ok()
        );
        // The same target with a quarter turn stands the layer upright; its
        // painted corners leave the final canvas and the crop is refused.
        assert_eq!(
            reject_destructive_parametric_crossings(
                &[shape],
                true,
                0.0,
                0.0,
                10.0,
                2.0,
                90.0,
                Some(5.0),
                Some(2.0),
                "test"
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );
    }

    #[test]
    fn resized_bitmap_offset_is_not_rotated_by_the_crop_angle() {
        // RED before fix: the guard mapped the bitmap centre itself through the
        // crop rotation. Core maps the metadata centre and the compositor then
        // offsets by (bitmap - metadata) / 2 in final canvas space. With a
        // stroked bitmap that is larger than its metadata box, a rotated crop
        // placed the artwork outside while the guard still accepted it.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.shape_params = Some(ShapeParams {
            width: 1.0,
            height: 1.0,
            stroke: photrez_core::document::layer_params::ShapeStroke {
                enabled: true,
                width: 2.0,
                ..Default::default()
            },
            ..Default::default()
        });
        shape.width = 1.0;
        shape.height = 1.0;
        shape.transform.x = 1.5;
        shape.transform.y = 1.5;

        // Without a crop rotation the painted bitmap stays inside.
        assert!(
            reject_destructive_parametric_crossings(
                &[shape.clone()],
                true,
                0.0,
                0.0,
                10.0,
                10.0,
                0.0,
                None,
                None,
                "test"
            )
            .is_ok()
        );
        // A quarter turn moves the stored layer so the bitmap lands at
        // y = 7.5..12.5, past the 10px canvas.
        assert_eq!(
            reject_destructive_parametric_crossings(
                &[shape],
                true,
                0.0,
                0.0,
                10.0,
                10.0,
                90.0,
                None,
                None,
                "test"
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );
    }

    #[test]
    fn quarter_turn_corners_on_crop_edge_are_accepted() {
        // RED before fix: cos(-90 degrees) was about 6.1e-17 instead of zero.
        // With the shape on the top edge at y = 0, the corner at x = 4094
        // mapped to about -1.25e-13 and the epsilons-only guard refused a
        // corner exactly on the edge. GREEN: quarter turns use exact
        // coefficients; a corner one pixel beyond the edge is still refused.
        let document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let mut shape = document.content_snapshot().unwrap().layers[0].clone();
        shape.layer_type = LayerType::Shape;
        shape.shape_params = Some(ShapeParams {
            width: 2.0,
            height: 2.0,
            ..Default::default()
        });
        shape.transform.x = 4092.0;
        shape.transform.y = 0.0;
        // Keep the stored metadata box equal to the shape bitmap, so a one
        // pixel move is a one pixel move on the rendered corners too.
        shape.width = 2.0;
        shape.height = 2.0;

        assert!(
            reject_destructive_parametric_crossings(
                &[shape.clone()],
                true,
                0.0,
                0.0,
                4094.0,
                4094.0,
                90.0,
                None,
                None,
                "test"
            )
            .is_ok(),
            "a corner exactly on the rotated crop edge must be accepted"
        );

        let mut outside = shape;
        outside.transform.x += 1.0;
        assert_eq!(
            reject_destructive_parametric_crossings(
                &[outside],
                true,
                0.0,
                0.0,
                4094.0,
                4094.0,
                90.0,
                None,
                None,
                "test"
            )
            .unwrap_err()
            .code,
            "invalid_input",
            "a genuinely out-of-crop corner must still be refused"
        );
    }
}
