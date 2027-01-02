use std::path::PathBuf;

use clap::ArgMatches;

use photrez_agent::agent::Operation;
use serde_json::{Map, Value, json};

use crate::spec::{FieldKind, SPECS, Spec};
pub(super) fn fields_from_matches(spec: &Spec, matches: &ArgMatches) -> Map<String, Value> {
    let mut fields = Map::new();
    for field in spec.fields {
        let value = if field.name == "path" {
            matches
                .get_one::<String>("input")
                .cloned()
                .map(Value::String)
        } else if field.name == "output_path" {
            matches
                .get_one::<String>("output")
                .cloned()
                .map(Value::String)
        } else if matches!(field.kind, FieldKind::StrList) {
            matches
                .get_many::<String>(field.name)
                .map(|values| json!(values.collect::<Vec<_>>()))
        } else if matches!(field.kind, FieldKind::Json) {
            // Keep the raw string; f_opt_json reports a malformed payload as
            // invalid input instead of treating it as an omitted field.
            matches
                .get_one::<String>(field.name)
                .map(|text| Value::String(text.clone()))
        } else {
            matches
                .get_one::<String>(field.name)
                .cloned()
                .map(Value::String)
        };
        if let Some(value) = value {
            fields.insert(field.name.to_owned(), value);
        }
    }
    fields
}

pub(super) fn f_str(fields: &Map<String, Value>, key: &str) -> Result<String, String> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("missing or invalid field {key}"))
}

pub(super) fn f_num(fields: &Map<String, Value>, key: &str) -> Result<f64, String> {
    if let Some(value) = fields.get(key).and_then(Value::as_f64) {
        return Ok(value);
    }
    fields
        .get(key)
        .and_then(Value::as_str)
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| format!("missing or invalid number {key}"))
}

// Red: CLI numbers arrived as strings and were dropped, so apply-crop used the
// crop rectangle size. An explicit null also defaulted, hiding a bad payload.
// Green: only an absent key defaults; finite numbers and finite numeric strings
// parse, and null or other malformed values are input errors.
pub(super) fn f_opt_num(fields: &Map<String, Value>, key: &str) -> Result<Option<f64>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(value) => {
            let number = value
                .as_f64()
                .or_else(|| value.as_str().and_then(|text| text.parse::<f64>().ok()))
                .filter(|number| number.is_finite())
                .ok_or_else(|| format!("invalid number for field {key}"))?;
            Ok(Some(number))
        }
    }
}

// Only an absent key defaults. A supplied non-string value is a bad payload and
// must not silently fall back to the operation default.
pub(super) fn f_opt_str(fields: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_owned()))
            .ok_or_else(|| format!("field {key} must be a string")),
    }
}

// Red: a misspelled boolean value parsed as absent, so the agent applied the
// destructive default. An explicit null did the same, although null is not an
// omission in the live parser or the boolean schema. Green: only absence
// defaults; null and other malformed values are rejected and explicit `false`
// stays non-destructive.
pub(super) fn f_opt_bool(fields: &Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(Value::Null) => Err(format!("invalid boolean for field {key}")),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(Value::String(text)) => match text.as_str() {
            "true" => Ok(Some(true)),
            "false" => Ok(Some(false)),
            _ => Err(format!("invalid boolean for field {key}")),
        },
        Some(_) => Err(format!("invalid boolean for field {key}")),
    }
}

/// MCP supplies an object; the CLI supplies a JSON string parsed by
/// `fields_from_matches`. A malformed string surfaces as `invalid_input`
/// instead of a panic.
pub(super) fn f_opt_json(fields: &Map<String, Value>, key: &str) -> Result<Option<Value>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(Value::Object(_)) => Ok(Some(fields[key].clone())),
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)
            .map(Some)
            .map_err(|error| format!("invalid JSON for field {key}: {error}")),
        Some(_) => Err(format!("field {key} must be an object")),
    }
}

pub(super) fn f_bool(fields: &Map<String, Value>, key: &str) -> Result<bool, String> {
    if let Some(value) = fields.get(key).and_then(Value::as_bool) {
        return Ok(value);
    }
    match fields.get(key).and_then(Value::as_str) {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        _ => Err(format!("missing or invalid boolean {key}")),
    }
}

pub(super) fn f_list(fields: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    if let Some(values) = fields.get(key).and_then(Value::as_array) {
        let result = values
            .iter()
            .map(|value| value.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>();
        return result.ok_or_else(|| format!("invalid list {key}"));
    }
    f_str(fields, key).map(|value| vec![value])
}

pub(super) fn paths_from(fields: &Map<String, Value>) -> Result<(PathBuf, PathBuf), String> {
    Ok((
        PathBuf::from(f_str(fields, "path")?),
        PathBuf::from(f_str(fields, "output_path")?),
    ))
}

/// Reject argument keys the selected tool does not declare. An unknown
/// key would otherwise be ignored while its intended effect silently
/// falls back to a default (for example a misspelled
/// `delete_cropped_pixel` discarding pixels the caller asked to keep).
pub(super) fn reject_unknown_fields(name: &str, fields: &Map<String, Value>) -> Result<(), String> {
    let Some(spec) = SPECS.iter().find(|spec| spec.tool == name) else {
        return Ok(());
    };
    let unknown: Vec<&str> = fields
        .keys()
        .map(String::as_str)
        .filter(|key| !spec.fields.iter().any(|field| field.name == *key))
        .collect();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unknown argument(s) for {name}: {}",
            unknown.join(", ")
        ))
    }
}

pub(super) fn operation_from_fields(
    name: &str,
    fields: &Map<String, Value>,
) -> Result<Operation, String> {
    reject_unknown_fields(name, fields)?;
    if name == "inspect_document" {
        return Ok(Operation::Inspect {
            path: PathBuf::from(f_str(fields, "path")?),
        });
    }
    if name == "create_document" {
        return Ok(Operation::CreateDocument {
            document_id: f_str(fields, "document_id")?,
            name: f_str(fields, "name")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            output: PathBuf::from(f_str(fields, "output_path")?),
        });
    }
    let (path, output) = paths_from(fields)?;
    let layer = || f_str(fields, "layer_id");
    let ids = || f_list(fields, "layer_ids");
    Ok(match name {
        "inspect_document" => Operation::Inspect { path },
        "save_document" => Operation::Save { path, output },
        "set_layer_visibility" => Operation::SetLayerVisibility {
            path,
            layer_id: layer()?,
            visible: f_bool(fields, "visible")?,
            output,
        },
        "set_layer_opacity" => Operation::SetLayerOpacity {
            path,
            layer_id: layer()?,
            opacity: f_num(fields, "opacity")?,
            output,
        },
        "rename_layer" => Operation::RenameLayer {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            output,
        },
        "reorder_layer" => Operation::ReorderLayer {
            path,
            layer_id: layer()?,
            to: {
                let value = f_num(fields, "to")?;
                if !value.is_finite()
                    || value < 0.0
                    || value.fract() != 0.0
                    || value > usize::MAX as f64
                {
                    return Err("to must be a non-negative integer".to_owned());
                }
                value as usize
            },
            output,
        },
        "set_layer_locked" => Operation::SetLayerLocked {
            path,
            layer_id: layer()?,
            lock: f_str(fields, "lock")?,
            locked: f_bool(fields, "locked")?,
            output,
        },
        "set_layer_blend_mode" => Operation::SetLayerBlendMode {
            path,
            layer_id: layer()?,
            mode: f_str(fields, "mode")?,
            output,
        },
        "set_background_flag" => Operation::SetBackgroundFlag {
            path,
            layer_id: layer()?,
            output,
        },
        "delete_layer" => Operation::DeleteLayer {
            path,
            layer_id: layer()?,
            output,
        },
        "add_layer" => Operation::AddLayer {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            output,
        },
        "transform_layer" => Operation::TransformLayer {
            path,
            layer_id: layer()?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            scale_x: f_num(fields, "scale_x")?,
            scale_y: f_num(fields, "scale_y")?,
            rotation: f_num(fields, "rotation")?,
            flip_h: f_bool(fields, "flip_h")?,
            flip_v: f_bool(fields, "flip_v")?,
            output,
        },
        "set_layer_adjustment" => Operation::SetLayerAdjustment {
            path,
            layer_id: layer()?,
            brightness: f_num(fields, "brightness")?,
            contrast: f_num(fields, "contrast")?,
            saturation: f_num(fields, "saturation")?,
            output,
        },
        "clear_layer_adjustment" => Operation::ClearLayerAdjustment {
            path,
            layer_id: layer()?,
            output,
        },
        "resize_canvas" => Operation::ResizeCanvas {
            path,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            output,
        },
        "crop_canvas" => Operation::CropCanvas {
            path,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            output,
        },
        "select_all" => Operation::SelectAll { path, output },
        "clear_selection" => Operation::ClearSelection { path, output },
        "set_selection" => Operation::SetSelection {
            path,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            angle: f_num(fields, "angle")?,
            output,
        },
        "set_layers_visibility" => Operation::SetLayersVisibility {
            path,
            layer_ids: ids()?,
            visible: f_bool(fields, "visible")?,
            output,
        },
        "set_layers_opacity" => Operation::SetLayersOpacity {
            path,
            layer_ids: ids()?,
            opacity: f_num(fields, "opacity")?,
            output,
        },
        "set_layers_locked" => Operation::SetLayersLocked {
            path,
            layer_ids: ids()?,
            locked: f_bool(fields, "locked")?,
            output,
        },
        "set_layers_blend_mode" => Operation::SetLayersBlendMode {
            path,
            layer_ids: ids()?,
            mode: f_str(fields, "mode")?,
            output,
        },
        "duplicate_layer" => Operation::DuplicateLayer {
            path,
            layer_id: layer()?,
            new_id: f_str(fields, "new_id")?,
            output,
        },
        "merge_down" => Operation::MergeDown {
            path,
            layer_id: layer()?,
            new_id: f_str(fields, "new_id")?,
            output,
        },
        "merge_selected" => Operation::MergeSelected {
            path,
            layer_ids: ids()?,
            new_id: f_str(fields, "new_id")?,
            output,
        },
        "flatten" => Operation::Flatten {
            path,
            new_id: f_str(fields, "new_id")?,
            output,
        },
        "rasterize_layer" => Operation::RasterizeLayer {
            path,
            layer_id: layer()?,
            output,
        },
        "apply_basic_adjustment" => Operation::ApplyBasicAdjustment {
            path,
            layer_id: layer()?,
            output,
        },
        "apply_crop" => Operation::ApplyCrop {
            path,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            rotation: f_opt_num(fields, "rotation")?,
            target_width: f_opt_num(fields, "target_width")?,
            target_height: f_opt_num(fields, "target_height")?,
            delete_cropped_pixels: f_opt_bool(fields, "delete_cropped_pixels")?,
            fill_background: f_opt_str(fields, "fill_background")?,
            output,
        },
        "render_document" => Operation::Render { path, output },
        "duplicate_layers" => Operation::DuplicateLayers {
            path,
            layer_ids: ids()?,
            new_layer_ids: f_list(fields, "new_layer_ids")?,
            output,
        },
        "delete_layers" => Operation::DeleteLayers {
            path,
            layer_ids: ids()?,
            output,
        },
        "invert_selection" => Operation::InvertSelection { path, output },
        "add_text_layer" => Operation::AddTextLayer {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            content: f_str(fields, "content")?,
            font_family: f_str(fields, "font_family")?,
            font_size: f_num(fields, "font_size")?,
            color: f_str(fields, "color")?,
            font_weight: f_opt_num(fields, "font_weight")?,
            font_style: f_opt_str(fields, "font_style")?,
            align: f_opt_str(fields, "align")?,
            line_height: f_opt_num(fields, "line_height")?,
            letter_spacing: f_opt_num(fields, "letter_spacing")?,
            box_mode: f_opt_str(fields, "box_mode")?,
            box_width: f_opt_num(fields, "box_width")?,
            box_height: f_opt_num(fields, "box_height")?,
            stroke_width: f_opt_num(fields, "stroke_width")?,
            stroke_color: f_opt_str(fields, "stroke_color")?,
            stroke_align: f_opt_str(fields, "stroke_align")?,
            underline: f_opt_bool(fields, "underline")?,
            strikethrough: f_opt_bool(fields, "strikethrough")?,
            uppercase: f_opt_bool(fields, "uppercase")?,
            output,
        },
        "add_shape_layer" => Operation::AddShapeLayer {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            kind: f_str(fields, "kind")?,
            radius: f_opt_num(fields, "radius")?,
            fill_color: f_opt_str(fields, "fill_color")?,
            fill_gradient: f_opt_json(fields, "fill_gradient")?,
            stroke_color: f_opt_str(fields, "stroke_color")?,
            stroke_width: f_opt_num(fields, "stroke_width")?,
            stroke_enabled: f_opt_bool(fields, "stroke_enabled")?,
            arrow_head: f_opt_bool(fields, "arrow_head")?,
            output,
        },
        "add_image_layer" => Operation::AddImageLayer {
            path,
            image: PathBuf::from(f_str(fields, "image")?),
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            output,
        },
        "paint_gradient" => Operation::PaintGradient {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            gradient: f_opt_json(fields, "gradient")?
                .ok_or_else(|| "missing or invalid field gradient".to_owned())?,
            output,
        },
        "add_layer_mask" => Operation::AddLayerMask {
            path,
            layer_id: layer()?,
            mode: f_opt_str(fields, "mode")?,
            mask_image: f_opt_str(fields, "mask_image")?.map(PathBuf::from),
            output,
        },
        "remove_layer_mask" => Operation::RemoveLayerMask {
            path,
            layer_id: layer()?,
            output,
        },
        "set_layer_mask_options" => Operation::SetLayerMaskOptions {
            path,
            layer_id: layer()?,
            enabled: f_opt_bool(fields, "enabled")?,
            inverted: f_opt_bool(fields, "inverted")?,
            linked: f_opt_bool(fields, "linked")?,
            output,
        },
        "set_clipping_mask" => Operation::SetClippingMask {
            path,
            layer_id: layer()?,
            clipped: f_bool(fields, "clipped")?,
            output,
        },
        other => return Err(format!("unknown operation {other}")),
    })
}
