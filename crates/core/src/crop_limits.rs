//! Crop preflight shared by the headless agent and the editor bridge.
//!
//! These checks consume the PTZ archive limits and the adapter refusal shape,
//! both owned by this crate, so they live beside their inputs rather than in
//! one of the two callers.

use crate::document::content::{LayerType, PtzLayer};
use crate::limits::{MAX_DOCUMENT_DECODED_RGBA_BYTES, MAX_LAYER_COUNT, MAX_LAYER_DIMENSION};
use crate::operation::{OperationError, next_action};
use crate::render::{rasterize_text_preview, shape_raster_dimensions};
use std::borrow::Borrow;

/// Core mints one Background when a fill is requested and none exists. Count it
/// before publication, because the loader rejects a saved stack above the limit.
pub fn validate_crop_layer_count<L: Borrow<PtzLayer>>(
    layers: &[L],
    adds_background: bool,
    operation: &str,
) -> Result<(), OperationError> {
    let count = layers.len() + usize::from(adds_background);
    if count > MAX_LAYER_COUNT {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: crop produces {count} layers; the PTZ limit is {}",
                MAX_LAYER_COUNT
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// The decoded bytes a layer of this size may occupy, or zero when the size is
/// outside the dimension or per-document budget. Mirrors the storage check the
/// save path applies.
pub fn decoded_bytes(width: f64, height: f64) -> u64 {
    let width = width as u64;
    let height = height as u64;
    let Some(bytes) = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return 0;
    };
    if width == 0
        || height == 0
        || width > MAX_LAYER_DIMENSION
        || height > MAX_LAYER_DIMENSION
        || bytes > MAX_DOCUMENT_DECODED_RGBA_BYTES
    {
        return 0;
    }
    bytes
}

/// Core stores shape and text in document.json; only rasters and a baked
/// Background fill occupy the decoded RGBA budget. A crop keeps every raster
/// (destructive crops only shrink them). A fill bakes the Background at the
/// output size: core mints one when none exists, and replaces the first
/// Background with an output-sized raster. Every other Background keeps its
/// bytes, so only the first one gives up its old count.
pub fn validate_crop_decoded_bytes<L: Borrow<PtzLayer>>(
    layers: &[L],
    fills_background: bool,
    width: f64,
    height: f64,
    operation: &str,
) -> Result<(), OperationError> {
    let mut replaces_background = false;
    let mut total: u64 = 0;
    for layer in layers
        .iter()
        .map(Borrow::borrow)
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
    if total > MAX_DOCUMENT_DECODED_RGBA_BYTES {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: crop projects {total} decoded bytes; the per-document limit is {}",
                MAX_DOCUMENT_DECODED_RGBA_BYTES
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// Core refuses a crop whose final canvas exceeds the layer dimension. Check
/// the effective size before loading: an explicit target overrides the crop
/// rectangle, so validating the rectangle itself would reject valid targets.
pub fn validate_crop_output_size(
    width: f64,
    height: f64,
    target_width: Option<f64>,
    target_height: Option<f64>,
    operation: &str,
) -> Result<(), OperationError> {
    let final_width = target_width.unwrap_or(width);
    let final_height = target_height.unwrap_or(height);
    let limit = MAX_LAYER_DIMENSION as f64;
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
            Some(data) => rasterize_text_preview(data, Some(crate::INTER))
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
pub fn reject_destructive_parametric_crossings<L: Borrow<PtzLayer>>(
    layers: &[L],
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
    let (crop_cos, crop_sin) = crate::engine::crop_cos_sin(reduced_rotation);
    // A locked raster keeps its placement and pixels under a destructive
    // crop (the bake skips it), so pixels outside the output would
    // survive a crop that asked to discard them. Refuse those here.
    let locked_raster_outside = layers.iter().map(Borrow::borrow).any(|layer| {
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
    let crossing = layers.iter().map(Borrow::borrow).any(|layer| {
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
