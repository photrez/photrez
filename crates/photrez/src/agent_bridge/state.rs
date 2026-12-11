use gpui_kit::Context;
use photrez_core::document::content::{BasicAdjustment, LayerType, SelectionState};
use photrez_core::protocol::Command;
use serde_json::{Map, Value, json};

use crate::app::App as PhotrezApp;

use super::error::error;
use super::session::BridgeConsent;
pub(super) fn command_enablement(
    entries: &[(&str, bool, &'static str)],
) -> (Value, Vec<Value>, Vec<Value>) {
    let mut map = Map::new();
    let mut available = Vec::new();
    let mut unavailable = Vec::new();
    for (name, enabled, reason) in entries {
        map.insert(             (*name).to_owned(),             json!({                 "available": *enabled,                 "reason": if *enabled { Value::Null } else { json!(reason) },             }),         );
        if *enabled {
            available.push(json!(name));
        } else {
            unavailable.push(json!({"name": name, "reason": reason}));
        }
    }
    (Value::Object(map), available, unavailable)
}
pub(super) type ActiveCore = (
    String,
    u64,
    bool,
    Vec<Value>,
    Option<SelectionState>,
    (f64, f64),
    Vec<Value>,
);

// The client caps a state frame at 64 MiB. A JSON value per channel costs more
// than the byte itself, so bound previews before allocating the value array.
pub(super) const MAX_PREVIEW_PIXELS: f64 = 1_000_000.0;

pub(super) fn preview_within_budget(width: f64, height: f64) -> bool {
    width > 0.0 && height > 0.0 && width * height <= MAX_PREVIEW_PIXELS
}

/// Decoded bytes after rasterizing a layer onto the current document, or the
/// reason the result cannot be committed. The per-document limit is inclusive:
/// a total exactly at it is valid, the same rule the loader applies on open.
pub(super) fn rasterize_decoded_total(
    current_bytes: u64,
    width: u32,
    height: u32,
) -> Result<u64, String> {
    let added =
        crate::services::ptz_limits::decoded_rgba_bytes(u64::from(width), u64::from(height))
            .map_err(|error| format!("{error}"))?;
    let total = current_bytes.saturating_add(added);
    if total <= crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES {
        Ok(total)
    } else {
        Err(format!(
            "rasterizing decodes to {total} bytes; the per-document limit is {}",
            crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES
        ))
    }
}

pub(super) fn render_bytes(loaded: &crate::services::document::LoadedDocument) -> Vec<Value> {
    let Some(content) = loaded.content_snapshot() else {
        return Vec::new();
    };
    if !preview_within_budget(content.width, content.height) {
        return Vec::new();
    }
    let Ok(rendered) = photrez_core::render::compositor::composite_layers_with_font_data(
        content,
        &loaded.registry,
        Some(crate::INTER),
    ) else {
        return Vec::new();
    };
    rendered
        .pixels
        .iter()
        .map(|byte| Value::from(*byte))
        .collect()
}

pub(super) fn crop_params(params: &Value) -> Option<(f64, f64, f64, f64)> {
    let num = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
    };
    let (x, y, width, height) = (num("x"), num("y"), num("width"), num("height"));
    if width.is_some_and(|value| value < 1.0) || height.is_some_and(|value| value < 1.0) {
        return None;
    }
    Some((x?, y?, width?, height?))
}

pub(super) fn crop_size_within_limit(width: f64, height: f64) -> bool {
    let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
    width <= limit && height <= limit
}

pub(super) fn delete_cropped_pixels_param(params: &Value) -> Result<bool, Value> {
    match params.get("delete_cropped_pixels") {
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(error(
            "invalid_input",
            "delete_cropped_pixels must be a boolean",
        )),
        None => Ok(true),
    }
}

/// Optional arguments a live `apply_crop` accepts. An explicit value is
/// validated and forwarded; an absent key keeps the rectangle-only crop.
#[derive(Debug, Default)]
pub(super) struct LiveCropOptions {
    pub(super) rotation: Option<f64>,
    pub(super) target_width: Option<f64>,
    pub(super) target_height: Option<f64>,
    pub(super) fill_background: Option<[u8; 4]>,
}

pub(super) fn live_crop_options(params: &Value) -> Result<LiveCropOptions, Value> {
    let rotation = match params.get("rotation") {
        None => None,
        Some(value) => {
            let Some(radians) = value.as_f64().filter(|value| value.is_finite()) else {
                return Err(error("invalid_input", "rotation must be a finite number"));
            };
            let Some(degrees) = live_angle_degrees(radians) else {
                return Err(error(
                    "invalid_input",
                    "rotation must convert to a finite degree value",
                ));
            };
            Some(degrees)
        }
    };
    let target = |key: &str| -> Result<Option<f64>, Value> {
        let Some(value) = params.get(key) else {
            return Ok(None);
        };
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
        let Some(number) = value.as_f64().filter(|value| value.is_finite()) else {
            return Err(error(
                "invalid_input",
                &format!("{key} must be a finite number"),
            ));
        };
        if number <= 0.0 || number > limit || number.fract() != 0.0 {
            return Err(error(
                "invalid_input",
                &format!("{key} must be whole pixels within the layer limit"),
            ));
        }
        Ok(Some(number))
    };
    let target_width = target("target_width")?;
    let target_height = target("target_height")?;
    if target_width.is_some() != target_height.is_some() {
        return Err(error(
            "invalid_input",
            "target_width and target_height must be supplied together",
        ));
    }
    let fill_background = match params.get("fill_background") {
        None => None,
        Some(Value::String(text)) => {
            let Some(color) = photrez_core::protocol::parse_rgba_hex(text) else {
                return Err(error(
                    "invalid_input",
                    "fill_background must be #RGB, #RRGGBB, or #RRGGBBAA",
                ));
            };
            Some(color)
        }
        Some(_) => return Err(error("invalid_input", "fill_background must be a string")),
    };
    Ok(LiveCropOptions {
        rotation,
        target_width,
        target_height,
        fill_background,
    })
}

pub(super) fn document_binding_mismatch(bound: Option<&str>, doc_id: &str) -> bool {
    bound.is_some_and(|bound| bound != doc_id)
}

/// A write must name the document and state read it was prepared from.
/// `expected_version` alone cannot tell two documents apart when their
/// versions happen to match, so the prepared id, generation and version all
/// travel. Requiring the version from that same read forces a fresh `state`
/// after every edit, so a write never pairs new data with an old snapshot.
pub(super) fn write_binding_error(
    bound: Option<&str>,
    params: &Value,
    doc_id: &str,
    current_generation: u64,
    state_version: u64,
) -> Option<Value> {
    if bound.is_none() {
        return Some(error(
            "document_conflict",
            "Read state before writing to bind the request to a document",
        ));
    }
    if document_binding_mismatch(bound, doc_id) {
        return Some(error(
            "document_conflict",
            "The active document changed since the last state read",
        ));
    }
    let Some(prepared) = params.get("document_id").and_then(Value::as_str) else {
        return Some(error("invalid_input", "document_id is required for writes"));
    };
    if prepared != doc_id {
        return Some(error(
            "document_conflict",
            "The write was prepared for a different document",
        ));
    }
    let Some(generation) = params.get("session_generation").and_then(Value::as_u64) else {
        return Some(error(
            "invalid_input",
            "session_generation is required for writes",
        ));
    };
    if generation != current_generation {
        return Some(error(
            "document_conflict",
            "The write was prepared for an earlier session",
        ));
    }
    let Some(expected) = params.get("expected_version").and_then(Value::as_u64) else {
        return Some(error("invalid_input", "expected_version is required"));
    };
    if expected != state_version {
        return Some(error(
            "version_conflict",
            "The write must use the document_version from the state read it was prepared from",
        ));
    }
    None
}

/// Live tool specs document rotation and selection angles in radians. Core
/// stores degrees, so convert at the bridge boundary before geometry or a
/// no-op comparison sees the value. A large finite radian value can overflow to
/// infinity in degrees, which core rejects as invalid geometry; report that as
/// invalid input instead of an internal error.
pub(super) fn live_angle_degrees(radians: f64) -> Option<f64> {
    let degrees = radians.to_degrees();
    degrees.is_finite().then_some(degrees)
}

/// State replies speak the same radians as requests. Core stores degrees,
/// so convert only the serialized copy; internal no-op comparisons keep
/// using the stored degrees.
pub(super) fn state_layers_in_radians(layers: &[Value]) -> Vec<Value> {
    layers
        .iter()
        .map(|layer| {
            let mut layer = layer.clone();
            if let Some(slot) = layer.pointer_mut("/transform/rotation")
                && let Some(rotation) = slot.as_f64()
            {
                *slot = json!(rotation.to_radians());
            }
            layer
        })
        .collect()
}

/// True when renaming `layer_id` to `name` keeps the serialized document
/// metadata within the loader's budget. The content serialization is the
/// bulk of document.json; a small slack covers the file envelope fields
/// it does not include.
pub(super) fn rename_metadata_fits(
    content: &photrez_core::document::content::PtzDocumentContent,
    layer_id: &str,
    name: &str,
) -> bool {
    let mut draft = content.clone();
    let Some(layer) = draft.layers.iter_mut().find(|layer| layer.id == layer_id) else {
        return true;
    };
    layer.name = name.to_owned();
    serde_json::to_vec(&draft).is_ok_and(|bytes| {
        bytes.len() as u64 + 4096 <= crate::services::ptz_limits::MAX_DOCUMENT_JSON_BYTES
    })
}

pub(super) fn state_selection_in_radians(selection: &Option<SelectionState>) -> Value {
    let mut value = serde_json::to_value(selection).unwrap_or(Value::Null);
    if let Some(slot) = value.pointer_mut("/angle")
        && let Some(angle) = slot.as_f64()
    {
        *slot = json!(angle.to_radians());
    }
    value
}

/// Final pixel dimensions must be whole numbers. Fractional crop origins stay
/// valid, so only the size is checked here.
pub(super) fn integral_pixel_dimensions(width: f64, height: f64) -> bool {
    width.fract() == 0.0 && height.fract() == 0.0
}

/// A full-frame crop is a no-op only when no selection is present. With a
/// selection, the crop must reach core so the selection can be cleared.
pub(super) fn crop_canvas_is_unchanged(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    doc_w: f64,
    doc_h: f64,
    has_selection: bool,
) -> bool {
    !has_selection
        && x == 0.0
        && y == 0.0
        && (doc_w - width).abs() < f64::EPSILON
        && (doc_h - height).abs() < f64::EPSILON
}

/// A missing `aria.disabled` is unknown, not enabled. Only a boolean source
/// can decide the control's enabled state; command enablement is a different
/// concept and must not be substituted here.
pub(super) fn control_enabled(node: &Value) -> Value {
    node.get("aria")
        .and_then(|aria| aria.get("disabled"))
        .and_then(Value::as_bool)
        .map(|disabled| json!(!disabled))
        .unwrap_or(Value::Null)
}

/// serde_json may sort object keys or keep insertion order depending on the
/// features unified into the build. A first-sorting key carries the document
/// binding so an oversized state frame exposes it before the pixel array in
/// either case.
pub(super) fn ordered_state_binding(doc_id: &str, version: u64, generation: u64) -> Value {
    json!({
        "document_id": doc_id,
        "document_version": version,
        "session_generation": generation,
    })
}

pub(super) fn wants_render_bytes(method: &str) -> bool {
    matches!(method, "state")
}

pub(super) fn viewport_value(app: &PhotrezApp) -> Value {
    let Some(camera) = app.effective_camera() else {
        return Value::Null;
    };
    let viewport = app.viewport_size();
    json!({
        "camera": {"x": camera.x, "y": camera.y, "zoom": camera.zoom},
        "viewport": viewport.map(|(width, height)| json!({"width": width, "height": height}))
            .unwrap_or(Value::Null),
    })
}

pub(super) fn layer_by_id<'a>(layers: &'a [Value], id: &str) -> Option<&'a Value> {
    layers.iter().find(|layer| layer["layer_id"] == id)
}

/// A same-name rename still changes a Background layer: core clears the
/// Background flag and its position and rotation locks.
pub(super) fn rename_is_unchanged(layer: &Value, name: &str, is_background: bool) -> bool {
    layer["name"] == name && !is_background
}

/// A visibility request that matches the current state needs no command.
pub(super) fn visibility_is_unchanged(layer: &Value, visible: bool) -> bool {
    layer
        .get("visible")
        .and_then(Value::as_bool)
        .is_some_and(|current| current == visible)
}

/// Selection arms change engine-local state and commit no history entry.
/// The editor applies them through the shared command seam without a dirty
/// marker, so the bridge uses that seam for the same arms.
pub(super) fn is_selection_only_command(command: &Command) -> bool {
    matches!(
        command,
        Command::SelectAll
            | Command::ClearSelection
            | Command::SetSelection { .. }
            | Command::InvertSelection
    )
}

/// Core clamps every adjustment channel to [-100, 100] on write. Normalize
/// before comparing so a clamped request is never reported as a saved edit.
pub(super) fn normalized_adjustment(
    brightness: f64,
    contrast: f64,
    saturation: f64,
) -> BasicAdjustment {
    BasicAdjustment {
        brightness: brightness.clamp(-100.0, 100.0),
        contrast: contrast.clamp(-100.0, 100.0),
        saturation: saturation.clamp(-100.0, 100.0),
    }
}

/// Mirror core's Reorder arm: remove and reinsert, then pin the Background at
/// the bottom. Returns `None` when core refuses a move of the Background.
pub(super) fn projected_reorder_order<'a>(
    layers: &'a [Value],
    from: usize,
    to: usize,
    background_id: Option<&str>,
) -> Option<Vec<&'a str>> {
    let moved_id = layers.get(from)?["layer_id"].as_str()?;
    if background_id == Some(moved_id) {
        return None;
    }
    let mut ids: Vec<&'a str> = layers
        .iter()
        .map(|layer| layer["layer_id"].as_str())
        .collect::<Option<Vec<_>>>()?;
    let moved_id = ids.remove(from);
    ids.insert(to.min(ids.len()), moved_id);
    if let Some(background_id) = background_id
        && let Some(pos) = ids.iter().position(|id| *id == background_id)
        && pos + 1 != ids.len()
    {
        let id = ids.remove(pos);
        ids.push(id);
    }
    Some(ids)
}
impl PhotrezApp {
    pub(super) fn ui_snapshot(&self, cx: &Context<Self>) -> Result<Value, Value> {
        if !self.a11y_active {
            return Err(error(
                "ui_unavailable",
                "No assistive technology is connected to the editor window",
            ));
        }
        let (captured_doc, raw) = self.a11y_snapshot.as_ref().ok_or_else(|| {
            error(
                "ui_unavailable",
                "The accessibility tree has not been captured for this frame",
            )
        })?;
        let tree: Value = serde_json::from_str(raw).map_err(|_| {
            error(
                "ui_unavailable",
                "The captured accessibility tree is not valid JSON",
            )
        })?;
        let nodes = tree
            .get("nodes")
            .and_then(Value::as_object)
            .ok_or_else(|| error("ui_unavailable", "The accessibility tree has no nodes"))?;
        let focus = tree.get("gpui_focus").cloned();
        let mut controls = Vec::new();
        for (id, node) in nodes.iter() {
            let aria = node.get("aria");
            let role = aria
                .and_then(|value| value.get("role"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let label = aria
                .and_then(|value| value.get("label"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let enabled = control_enabled(node);
            controls.push(json!({
                "id": id,
                "role": role,
                "label": label,
                "enabled": enabled,
                "bounds": Value::Null,
            }));
        }
        if controls.is_empty() {
            return Err(error(
                "ui_unavailable",
                "The accessibility tree contains no controls",
            ));
        }
        let (doc_id, active_layer_id, selection_key) = {
            let state = self.state.read(cx);
            let doc_id = self
                .active_document
                .as_ref()
                .map(|document| document.doc_id.clone());
            let layer_ids: Vec<String> = doc_id
                .as_ref()
                .and_then(|id| self.sessions.get(id))
                .and_then(|session| session.loaded_document().content_snapshot())
                .map(|content| {
                    content
                        .layers
                        .iter()
                        .map(|layer| layer.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            let active_layer_id = state
                .paint_target_core_id
                .clone()
                .or_else(|| {
                    state
                        .layers
                        .iter()
                        .find(|row| row.id == state.selected_layer)
                        .and_then(|row| row.core_id.clone())
                })
                .filter(|id| layer_ids.contains(id));
            let selection_key = (state.selected_layer, state.paint_target_core_id.clone());
            (doc_id, active_layer_id, selection_key)
        };
        // The snapshot must match the active id, its loaded-instance
        // generation, and the selection it was painted with. A same-id
        // replacement is not the same document instance, and a tree
        // painted for another layer must not be served beside this id.
        let instance_generation = self
            .bridge
            .as_ref()
            .map_or(0, |bridge| bridge.document_instance_generation);
        let current_instance = doc_id
            .as_ref()
            .map(|id| (id.clone(), instance_generation, selection_key.clone()));
        if captured_doc.as_ref() != current_instance.as_ref() {
            return Err(error(
                "ui_unavailable",
                "The captured accessibility tree belongs to another document instance",
            ));
        }
        let text_edit_open = self.state.read(cx).text_edit.is_some();
        let history = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.bridge_consent() != BridgeConsent::ReadWrite {
            (false, "Write consent was not granted")
        } else {
            (true, "")
        };
        let core_cursor = doc_id.as_ref().and_then(|id| {
            self.sessions
                .get(id)
                .and_then(|session| session.loaded_document().registry.history_query(id))
                .map(|query| (query.cursor, query.entries.len()))
        });
        let (can_undo, can_redo) =
            Self::ui_history_availability(history.0, text_edit_open, core_cursor);
        let visibility = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.bridge_consent() != BridgeConsent::ReadWrite {
            (false, "Write consent was not granted")
        } else if active_layer_id.is_none() {
            (false, "No layer is selected")
        } else {
            (true, "")
        };
        let undo_reason = if !history.0 {
            history.1
        } else if text_edit_open {
            "Undo and redo are unavailable while a text edit is open"
        } else if can_undo {
            ""
        } else {
            "Nothing to undo"
        };
        let redo_reason = if !history.0 {
            history.1
        } else if text_edit_open {
            "Undo and redo are unavailable while a text edit is open"
        } else if can_redo {
            ""
        } else {
            "Nothing to redo"
        };
        let selection = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.bridge_consent() != BridgeConsent::ReadWrite {
            (false, "Write consent was not granted")
        } else {
            (true, "")
        };
        // Request handling refuses rasterization for the layer a text edit has
        // open, so the advertised enablement must refuse it too.
        let text_edit_layer = self
            .state
            .read(cx)
            .text_edit
            .as_ref()
            .map(|session| session.layer_id.clone());
        // Dispatch accepts only a shape or text layer, so advertising it for a
        // raster layer would promise a request that always reports no change.
        let active_layer_type = doc_id.as_ref().and_then(|id| {
            self.sessions
                .get(id)
                .and_then(|session| session.loaded_document().content_snapshot())
                .and_then(|content| {
                    content
                        .layers
                        .iter()
                        .find(|layer| Some(layer.id.as_str()) == active_layer_id.as_deref())
                        .map(|layer| layer.layer_type.clone())
                })
        });
        let rasterize = if !visibility.0 {
            visibility
        } else if !matches!(active_layer_type, Some(LayerType::Shape | LayerType::Text)) {
            (false, "Only a shape or text layer can be rasterized")
        } else if text_edit_layer
            .as_deref()
            .is_some_and(|editing| active_layer_id.as_deref() == Some(editing))
        {
            (false, "Finish or cancel the text edit, then retry.")
        } else {
            (true, "")
        };
        let viewport_state = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.effective_camera().is_none() || self.viewport_size().is_none() {
            (false, "Viewport is unavailable")
        } else {
            (true, "")
        };
        let viewport_write = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.bridge_consent() != BridgeConsent::ReadWrite {
            (false, "Write consent was not granted")
        } else {
            viewport_state
        };
        let (enablement, available, unavailable) = command_enablement(&[
            ("set_layer_visibility", visibility.0, visibility.1),
            ("set_layer_opacity", visibility.0, visibility.1),
            ("rename_layer", visibility.0, visibility.1),
            ("set_layer_locked", visibility.0, visibility.1),
            ("set_layer_blend_mode", visibility.0, visibility.1),
            ("reorder_layer", visibility.0, visibility.1),
            ("transform_layer", visibility.0, visibility.1),
            ("set_layer_adjustment", visibility.0, visibility.1),
            ("clear_layer_adjustment", visibility.0, visibility.1),
            ("rasterize_layer", rasterize.0, rasterize.1),
            ("resize_canvas", selection.0, selection.1),
            ("crop_canvas", selection.0, selection.1),
            ("apply_crop", selection.0, selection.1),
            ("viewport_state", viewport_state.0, viewport_state.1),
            ("set_zoom", viewport_write.0, viewport_write.1),
            ("fit_to_screen", viewport_write.0, viewport_write.1),
            ("select_all", selection.0, selection.1),
            ("clear_selection", selection.0, selection.1),
            ("set_selection", selection.0, selection.1),
            ("invert_selection", selection.0, selection.1),
            ("undo", can_undo, undo_reason),
            ("redo", can_redo, redo_reason),
        ]);
        Ok(json!({
            "ok": true,
            "result": {
                "controls": controls,
                "focus": focus,
                "command_availability": json!({"undo": can_undo, "redo": can_redo}),
                "command_enablement": enablement,
                "available_commands": available,
                "unavailable_commands": unavailable,
                "active_document_id": doc_id.map(Value::String).unwrap_or(Value::Null),
                "active_layer_id": active_layer_id.map(Value::String).unwrap_or(Value::Null),
                "a11y_active": self.a11y_active,
                "bounds_available": false,
                "bounds_note": "The debug accessibility tree does not serialize control rectangles; bounds stay null until a bounds-bearing source exists.",
            },
        }))
    }

    pub(super) fn active_core(&self, include_pixels: bool) -> Result<ActiveCore, Value> {
        let doc_id = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
            .ok_or_else(|| error("no_document", "No document is open"))?;
        let session = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| error("session_unknown", "The active session is missing"))?;
        let loaded = session.loaded_document();
        let version = loaded.registry.get_history_version(&doc_id).unwrap_or(0);
        let content = loaded.content_snapshot().ok_or_else(|| {
            error(
                "internal_error",
                "The canonical document content is missing",
            )
        })?;
        let layers: Vec<Value> = content
            .layers
            .iter()
            .map(|layer| {
                json!({
                    "layer_id": layer.id,
                    "name": layer.name,
                    "visible": layer.visible,
                    "opacity": layer.opacity,
                    "locked": layer.locked,
                    "blend_mode": layer.blend_mode,
                    "transform": layer.transform,
                    "layer_type": layer.layer_type,
                    "basic_adjustment": layer.basic_adjustment,
                    "has_adjustments": layer.has_adjustments,
                })
            })
            .collect();
        Ok((
            doc_id,
            version,
            session.is_dirty(),
            layers,
            content.selection.clone(),
            (content.width, content.height),
            if include_pixels {
                render_bytes(loaded)
            } else {
                Vec::new()
            },
        ))
    }
}
