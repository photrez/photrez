use gpui_kit::Context;
use photrez_core::document::content::{BlendMode, LayerType, SelectionState};
use photrez_core::protocol::{
    CONTRACT_VERSION, Command, CommandEnvelope, LockKind, TransformPatch,
};
use serde_json::{Value, json};

use crate::app::App as PhotrezApp;

use super::error::{error, operation_error, respond};
use super::session::BridgeRequest;
use super::state::*;

impl PhotrezApp {
    /// Core has already accepted the edit; a failed visual refresh must not
    /// rewrite the bridge result or the document version.
    fn refresh_bridge_ui(&mut self, cx: &mut Context<Self>) {
        self.project_layers(cx);
        if let Err(error) = self.refresh_after_edit(cx) {
            self.set_status_error(Some(format!("Live edit refresh failed: {error}")), cx);
        }
        cx.notify();
    }

    fn check_version(&self, expected: Option<u64>, actual: u64) -> Result<(), Value> {
        let Some(expected) = expected else {
            return Err(error("invalid_input", "expected_version is required"));
        };
        if expected != actual {
            return Err(error(
                "version_conflict",
                "The document changed since it was read",
            ));
        }
        Ok(())
    }

    fn apply_layer_command(
        &mut self,
        doc_id: &str,
        version: u64,
        unchanged: bool,
        command: Command,
        cx: &mut Context<Self>,
    ) -> Value {
        if unchanged {
            return json!({"ok": true, "result": {"changed": false, "document_version": version}});
        }
        if is_selection_only_command(&command) {
            // Selection is engine-local UI state. The shared seam applies it
            // without a history marker, matching the editor's selection path.
            if let Err(message) = self.apply_core_command(doc_id, command, false, cx) {
                return error(
                    "internal_error",
                    &format!("The core refused the command: {message}"),
                );
            }
            cx.notify();
            return json!({"ok": true, "result": {"changed": true, "document_version": version + 1}});
        }
        let envelope = CommandEnvelope {
            contract_version: CONTRACT_VERSION,
            expected_version: Some(version),
            command,
        };
        let applied = self
            .sessions
            .get_mut(doc_id)
            .and_then(|session| {
                session
                    .loaded_document_mut()
                    .registry
                    .apply_command(doc_id, envelope)
                    .ok()
            })
            .is_some();
        if !applied {
            return error("internal_error", "The core refused the command");
        }
        let _ = self.sessions.mark_history_dirty(doc_id);
        self.refresh_bridge_ui(cx);
        json!({"ok": true, "result": {"changed": true, "document_version": version + 1}})
    }

    pub(crate) fn handle_bridge_request(
        &mut self,
        request: BridgeRequest,
        cx: &mut Context<Self>,
    ) -> Value {
        let method = request.method.clone();
        let params = request.params.clone();
        let write = matches!(
            method.as_str(),
            "set_layer_visibility"
                | "set-layer-visibility"
                | "undo"
                | "redo"
                | "set_layer_opacity"
                | "set-layer-opacity"
                | "rename_layer"
                | "rename-layer"
                | "set_layer_locked"
                | "set-layer-locked"
                | "set_layer_blend_mode"
                | "set-layer-blend-mode"
                | "reorder_layer"
                | "reorder-layer"
                | "transform_layer"
                | "transform-layer"
                | "set_layer_adjustment"
                | "set-layer-adjustment"
                | "clear_layer_adjustment"
                | "clear-layer-adjustment"
                | "rasterize_layer"
                | "rasterize-layer"
                | "resize_canvas"
                | "resize-canvas"
                | "crop_canvas"
                | "crop-canvas"
                | "apply_crop"
                | "apply-crop"
                | "select_all"
                | "select-all"
                | "clear_selection"
                | "clear-selection"
                | "set_selection"
                | "set-selection"
                | "invert_selection"
                | "invert-selection"
                | "set_zoom"
                | "set-zoom"
                | "fit_to_screen"
                | "fit-to-screen"
        );
        let outcome = match self.authorize(&request, write) {
            Ok(()) => self.execute_bridge_request(&method, &params, write, cx),
            Err(value) => value,
        };
        respond(request.reply, outcome.clone());
        outcome
    }

    fn execute_bridge_request(
        &mut self,
        method: &str,
        params: &Value,
        write: bool,
        cx: &mut Context<Self>,
    ) -> Value {
        if matches!(method, "ui_snapshot" | "ui-snapshot") {
            return match self.ui_snapshot(cx) {
                Ok(value) => value,
                Err(value) => value,
            };
        }
        let (doc_id, version, dirty, layers, selection, (doc_w, doc_h), render_bytes) =
            match self.active_core(wants_render_bytes(method)) {
                Ok(value) => value,
                Err(value) => return value,
            };
        if write {
            let (bound, generation) = self
                .bridge
                .as_ref()
                .map(|bridge| (bridge.state_doc_id.as_deref(), bridge.state_generation))
                .unwrap_or((None, 0));
            let state_version = self
                .bridge
                .as_ref()
                .map(|bridge| bridge.state_version)
                .unwrap_or(0);
            if let Some(value) =
                write_binding_error(bound, params, &doc_id, generation, state_version)
            {
                return value;
            }
        }
        let expected = params.get("expected_version").and_then(Value::as_u64);
        match method {
            "state" => {
                let generation = if let Some(bridge) = self.bridge.as_mut() {
                    bridge.state_generation = bridge.state_generation.wrapping_add(1);
                    bridge.state_doc_id = Some(doc_id.clone());
                    bridge.state_version = version;
                    bridge.state_generation
                } else {
                    0
                };
                let layers = state_layers_in_radians(&layers);
                let selection = state_selection_in_radians(&selection);
                json!({
                    "ok": true,
                    "result": {
                        "binding": ordered_state_binding(&doc_id, version, generation),
                        "document_id": doc_id,
                        "document_version": version,
                        "dirty": dirty,
                        "layers": layers,
                        "selection": selection,
                        "dimensions": {"width": doc_w, "height": doc_h},
                        "render_bytes": render_bytes,
                        "session_generation": generation,
                        "viewport": viewport_value(self),
                    },
                })
            }
            "set_layer_visibility" | "set-layer-visibility" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(visible) = params.get("visible").and_then(Value::as_bool) else {
                    return error("invalid_input", "visible must be a boolean");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                self.apply_layer_command(
                    &doc_id,
                    version,
                    visibility_is_unchanged(layer, visible),
                    Command::SetLayersVisible {
                        ids: vec![layer_id.to_owned()],
                        visible,
                    },
                    cx,
                )
            }
            "set_layer_opacity" | "set-layer-opacity" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(opacity) = params.get("opacity").and_then(Value::as_f64) else {
                    return error("invalid_input", "opacity must be a number");
                };
                if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                    return error("invalid_input", "opacity must be between 0 and 1");
                }
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let unchanged = layer["opacity"]
                    .as_f64()
                    .is_some_and(|current| (current - opacity).abs() < f64::EPSILON);
                if !unchanged {
                    // An open opacity drag still holds the pre-write value;
                    // cancelling it keeps the live edit on release.
                    self.cancel_opacity_drag_for(layer_id, cx);
                    // A brightness preview captured the pre-write stack, so
                    // its composite is stale even though that drag stays.
                    self.invalidate_slider_preview_for(layer_id, cx);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetOpacity {
                        id: layer_id.to_owned(),
                        opacity,
                    },
                    cx,
                )
            }
            "rename_layer" | "rename-layer" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return error("invalid_input", "name is required");
                };
                if name.is_empty() {
                    return error("invalid_input", "name must not be empty");
                }
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                // Core's Rename clears the Background flag and its position and
                // rotation locks even when the name matches, so a same-name
                // rename is only a no-op for an ordinary layer.
                let is_background = self
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().content_snapshot())
                    .and_then(|content| {
                        content
                            .layers
                            .iter()
                            .find(|candidate| candidate.id == layer_id)
                            .map(|candidate| candidate.is_background == Some(true))
                    })
                    .unwrap_or(false);
                let unchanged = rename_is_unchanged(layer, name, is_background);
                if !unchanged
                    && let Some(content) = self
                        .sessions
                        .get(&doc_id)
                        .and_then(|session| session.loaded_document().content_snapshot())
                    && !rename_metadata_fits(&content.to_ptz_content(), layer_id, name)
                {
                    return error(
                        "resource_limit",
                        "renaming would exceed the document metadata limit; use a shorter name",
                    );
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::Rename {
                        id: layer_id.to_owned(),
                        name: name.to_owned(),
                    },
                    cx,
                )
            }
            "set_layer_locked" | "set-layer-locked" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(locked) = params.get("locked").and_then(Value::as_bool) else {
                    return error("invalid_input", "locked must be a boolean");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let unchanged = layer["locked"].as_bool() == Some(locked);
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetLocked {
                        id: layer_id.to_owned(),
                        kind: LockKind::Base,
                        locked,
                    },
                    cx,
                )
            }
            "set_layer_blend_mode" | "set-layer-blend-mode" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(mode) = params.get("mode").and_then(Value::as_str) else {
                    return error("invalid_input", "mode is required");
                };
                let Ok(parsed) = serde_json::from_value::<BlendMode>(json!(mode)) else {
                    return error("invalid_input", "mode is not a supported blend mode");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let unchanged = layer["blend_mode"] == mode;
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetBlendMode {
                        id: layer_id.to_owned(),
                        mode: parsed,
                    },
                    cx,
                )
            }
            "reorder_layer" | "reorder-layer" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(to) = params.get("to").and_then(Value::as_u64) else {
                    return error("invalid_input", "to must be a non-negative integer");
                };
                if to >= layers.len() as u64 {
                    return error("invalid_input", "to is outside the layer stack");
                }
                let Some(index) = layers
                    .iter()
                    .position(|layer| layer["layer_id"] == layer_id)
                else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let current: Vec<&str> = layers
                    .iter()
                    .filter_map(|layer| layer["layer_id"].as_str())
                    .collect();
                let background_id = self
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().content_snapshot())
                    .and_then(|content| {
                        content
                            .layers
                            .iter()
                            .find(|layer| layer.is_background == Some(true))
                            .map(|layer| layer.id.clone())
                    });
                let Some(projected) =
                    projected_reorder_order(&layers, index, to as usize, background_id.as_deref())
                else {
                    return error(
                        "invalid_input",
                        "reorder_layer: the Background is pinned to the bottom and cannot be reordered",
                    );
                };
                let unchanged = current == projected;
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::Reorder {
                        id: layer_id.to_owned(),
                        to: to as usize,
                    },
                    cx,
                )
            }
            "set_layer_adjustment" | "set-layer-adjustment" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let num = |key: &str| -> Option<f64> {
                    params
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                };
                let (Some(brightness), Some(contrast), Some(saturation)) =
                    (num("brightness"), num("contrast"), num("saturation"))
                else {
                    return error(
                        "invalid_input",
                        "brightness, contrast, and saturation must be finite numbers",
                    );
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let adjustment = normalized_adjustment(brightness, contrast, saturation);
                // The stored flag must agree with the clamped values. A file
                // can carry a stale flag, and a no-op that only compares the
                // values would leave it set.
                let adjusted = adjustment.brightness != 0.0
                    || adjustment.contrast != 0.0
                    || adjustment.saturation != 0.0;
                let unchanged = layer["basic_adjustment"] == json!(adjustment)
                    && layer["has_adjustments"] == json!(adjusted);
                if !unchanged {
                    self.cancel_adjustment_drag_for(layer_id, cx);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetAdjustment {
                        id: layer_id.to_owned(),
                        adjustment: Some(adjustment),
                    },
                    cx,
                )
            }
            "clear_layer_adjustment" | "clear-layer-adjustment" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let unchanged =
                    layer["basic_adjustment"].is_null() && layer["has_adjustments"] == json!(false);
                if !unchanged {
                    self.cancel_adjustment_drag_for(layer_id, cx);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetAdjustment {
                        id: layer_id.to_owned(),
                        adjustment: None,
                    },
                    cx,
                )
            }
            "rasterize_layer" | "rasterize-layer" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let open_layer_id = self
                    .state
                    .read(cx)
                    .text_edit
                    .as_ref()
                    .map(|session| session.layer_id.as_str());
                if Self::text_edit_layer_matches(open_layer_id, layer_id) {
                    return error(
                        "text_edit_open",
                        "Finish or cancel the text edit, then retry.",
                    );
                }
                let layer_type = layer["layer_type"].as_str().unwrap_or("");
                if layer_type != "shape" && layer_type != "text" {
                    return json!({"ok": true, "result": {"changed": false, "document_version": version}});
                }
                let rendered = self.sessions.get(&doc_id).and_then(|session| {
                    let content = session.loaded_document().content_snapshot()?;
                    let source = content.layers.iter().find(|l| l.id == layer_id)?;
                    let current_bytes: u64 = content
                        .layers
                        .iter()
                        .filter(|layer| layer.layer_type == LayerType::Raster)
                        .map(|layer| {
                            crate::services::ptz_limits::decoded_rgba_bytes(
                                layer.width as u64,
                                layer.height as u64,
                            )
                            .unwrap_or(0)
                        })
                        .sum();
                    let rendered = match source.layer_type {
                        // Core's compositor paints an empty text layer as a
                        // transparent 1x1 bitmap; rasterizing must match it.
                        LayerType::Text => match source.text_data.as_ref() {
                            Some(data) if data.content.is_empty() => Some((1, 1, vec![0, 0, 0, 0])),
                            Some(data) => photrez_core::render::rasterize_text_preview(
                                data,
                                Some(crate::INTER),
                            ),
                            None => None,
                        },
                        LayerType::Shape => source
                            .shape_params
                            .as_ref()
                            .and_then(photrez_core::render::rasterize_shape_preview),
                        _ => None,
                    };
                    rendered.map(|rendered| (rendered, current_bytes))
                });
                let Some(((width, height, rgba), current_bytes)) = rendered else {
                    return error(
                        "invalid_input",
                        "The layer's content cannot be rendered to pixels",
                    );
                };
                // Same decoded-budget preflight as the headless path: the
                // new bitmap must fit the loader's per-document limit.
                if let Err(message) = rasterize_decoded_total(current_bytes, width, height) {
                    return error("resource_limit", &message);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    false,
                    Command::RasterizeLayer {
                        id: layer_id.to_owned(),
                        pixels: Some(photrez_core::protocol::RasterizePixels {
                            width: f64::from(width),
                            height: f64::from(height),
                            rgba,
                        }),
                    },
                    cx,
                )
            }
            "resize_canvas" | "resize-canvas" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let num = |key: &str| -> Option<f64> {
                    params
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                };
                let (Some(width), Some(height)) = (num("width"), num("height")) else {
                    return error("invalid_input", "width and height must be finite numbers");
                };
                let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
                if width < 1.0 || height < 1.0 || width > limit || height > limit {
                    return error("invalid_input", "dimensions must be within the layer limit");
                }
                if !integral_pixel_dimensions(width, height) {
                    return error("invalid_input", "width and height must be whole pixels");
                }
                let unchanged =
                    (doc_w - width).abs() < f64::EPSILON && (doc_h - height).abs() < f64::EPSILON;
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::ResizeCanvas { width, height },
                    cx,
                )
            }
            "crop_canvas" | "crop-canvas" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some((x, y, width, height)) = crop_params(params) else {
                    return error(
                        "invalid_input",
                        "crop needs finite values and a positive size",
                    );
                };
                if !crop_size_within_limit(width, height) {
                    return error("invalid_input", "crop size must be within the layer limit");
                }
                if !integral_pixel_dimensions(width, height) {
                    return error("invalid_input", "crop size must be whole pixels");
                }
                let unchanged = crop_canvas_is_unchanged(
                    x,
                    y,
                    width,
                    height,
                    doc_w,
                    doc_h,
                    selection.is_some(),
                );
                let result = self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::CropCanvas {
                        width,
                        height,
                        x,
                        y,
                    },
                    cx,
                );
                if !unchanged && result["ok"] == json!(true) {
                    self.invalidate_crop_frame(cx);
                }
                result
            }
            "apply_crop" | "apply-crop" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                // An unknown key would be ignored while its intended
                // effect falls back to a default (a misspelled
                // delete_cropped_pixel silently discards pixels).
                {
                    const APPLY_CROP_PARAMS: &[&str] = &[
                        "x",
                        "y",
                        "width",
                        "height",
                        "rotation",
                        "target_width",
                        "target_height",
                        "delete_cropped_pixels",
                        "fill_background",
                        "expected_version",
                        // Binding fields the live client injects into every
                        // write (document_id/session_generation pair with
                        // expected_version; document_version is accepted for
                        // symmetry with the state binding shape).
                        "document_id",
                        "document_version",
                        "session_generation",
                    ];
                    let mut unknown: Vec<&str> = params
                        .as_object()
                        .map(|object| {
                            object
                                .keys()
                                .map(String::as_str)
                                .filter(|key| !APPLY_CROP_PARAMS.contains(key))
                                .collect()
                        })
                        .unwrap_or_default();
                    if !unknown.is_empty() {
                        unknown.sort_unstable();
                        return error(
                            "invalid_input",
                            &format!("unknown apply_crop parameter(s): {}", unknown.join(", ")),
                        );
                    }
                }
                let Some((x, y, width, height)) = crop_params(params) else {
                    return error(
                        "invalid_input",
                        "crop needs finite values and a positive size",
                    );
                };
                if !integral_pixel_dimensions(width, height) {
                    return error("invalid_input", "crop size must be whole pixels");
                }
                let delete_cropped_pixels = match delete_cropped_pixels_param(params) {
                    Ok(value) => value,
                    Err(value) => return value,
                };
                // Explicit options are validated and forwarded; absent ones
                // keep the rectangle-only crop instead of applying a different
                // crop than the caller asked for.
                let crop = match live_crop_options(params) {
                    Ok(value) => value,
                    Err(value) => return value,
                };
                // Same budgets as the headless adapter: the loader would refuse
                // an over-limit stack, so refuse it before core mutates.
                if let Err(value) = photrez_core::crop_limits::validate_crop_output_size(
                    width,
                    height,
                    crop.target_width,
                    crop.target_height,
                    "apply_crop",
                )
                .map_err(operation_error)
                {
                    return value;
                }
                let Some(content) = self
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().content_snapshot())
                else {
                    return error(
                        "internal_error",
                        "The canonical document content is missing",
                    );
                };
                let adds_background = crop.fill_background.is_some()
                    && !content
                        .layers
                        .iter()
                        .any(|layer| layer.is_background == Some(true));
                if let Err(value) = photrez_core::crop_limits::validate_crop_layer_count(
                    content.layers,
                    adds_background,
                    "apply_crop",
                )
                .and_then(|()| {
                    photrez_core::crop_limits::validate_crop_decoded_bytes(
                        content.layers,
                        crop.fill_background.is_some(),
                        crop.target_width.unwrap_or(width),
                        crop.target_height.unwrap_or(height),
                        "apply_crop",
                    )
                })
                .and_then(|()| {
                    photrez_core::crop_limits::reject_destructive_parametric_crossings(
                        content.layers,
                        delete_cropped_pixels,
                        x,
                        y,
                        width,
                        height,
                        crop.rotation.unwrap_or(0.0),
                        crop.target_width,
                        crop.target_height,
                        "apply_crop",
                    )
                })
                .map_err(operation_error)
                {
                    return value;
                }
                if crop.fill_background.is_some()
                    && let Some(background) = content
                        .layers
                        .iter()
                        .find(|layer| layer.is_background == Some(true))
                {
                    if !background.visible || (background.opacity * 255.0).round() == 0.0 {
                        return error(
                            "invalid_input",
                            "fill_background cannot be displayed by the hidden or transparent Background; unhide it or omit fill_background",
                        );
                    }
                    if !delete_cropped_pixels {
                        return error(
                            "invalid_input",
                            "fill_background with delete_cropped_pixels=false would replace the existing Background pixels; set delete_cropped_pixels=true or omit fill_background",
                        );
                    }
                }
                // A fill resets the Background placement to identity; when
                // that Background is the target of an active transform
                // drag, the drag must not survive an accepted crop even at
                // unchanged request coordinates. Computed from the
                // pre-crop snapshot before dispatch borrows the app.
                let fill_resets_dragged = crop.fill_background.is_some()
                    && content
                        .layers
                        .iter()
                        .find(|layer| layer.is_background == Some(true))
                        .is_some_and(|background| {
                            let transform = &background.transform;
                            (transform.x != 0.0
                                || transform.y != 0.0
                                || transform.scale_x != 1.0
                                || transform.scale_y != 1.0
                                || transform.rotation != 0.0
                                || transform.flip_h
                                || transform.flip_v)
                                && self.transform_drag_targets(&background.id)
                        });
                // A fill replaces the Background buffer at the final
                // canvas size even when its placement was already
                // identity; an active stroke captured the old stride.
                let fill_changes_stroke_buffer = crop.fill_background.is_some()
                    && content
                        .layers
                        .iter()
                        .find(|layer| layer.is_background == Some(true))
                        .is_some_and(|background| {
                            self.active_brush_buffer_changed(
                                &background.id,
                                crop.target_width.unwrap_or(width),
                                crop.target_height.unwrap_or(height),
                            )
                        });
                // A full-frame destructive crop can still discard pixels
                // outside the canvas. Let core decide whether it changes data.
                let result = self.apply_layer_command(
                    &doc_id,
                    version,
                    false,
                    Command::ApplyCrop {
                        x,
                        y,
                        width,
                        height,
                        rotation: crop.rotation,
                        target_width: crop.target_width,
                        target_height: crop.target_height,
                        delete_cropped_pixels,
                        fill_background: crop.fill_background,
                    },
                    cx,
                );
                // Only a crop that actually shifts coordinates invalidates
                // pending gestures; an identity crop leaves them valid. A
                // fill also invalidates when it resets a dragged
                // Background's placement to identity, even at unchanged
                // request coordinates.
                let coordinates_changed = x != 0.0
                    || y != 0.0
                    || crop.rotation.unwrap_or(0.0) != 0.0
                    || crop.target_width.unwrap_or(width) != width
                    || crop.target_height.unwrap_or(height) != height
                    || crop.target_width.unwrap_or(width) != doc_w
                    || crop.target_height.unwrap_or(height) != doc_h;
                if result["ok"] == json!(true)
                    && (coordinates_changed || fill_resets_dragged || fill_changes_stroke_buffer)
                {
                    self.invalidate_crop_frame(cx);
                }
                result
            }
            "transform_layer" | "transform-layer" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let num = |key: &str| -> Option<f64> {
                    params
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                };
                let (Some(x), Some(y), Some(scale_x), Some(scale_y), Some(rotation)) = (
                    num("x"),
                    num("y"),
                    num("scale_x"),
                    num("scale_y"),
                    num("rotation"),
                ) else {
                    return error(
                        "invalid_input",
                        "x, y, scale_x, scale_y, and rotation must be finite numbers",
                    );
                };
                if scale_x <= 0.0 || scale_y <= 0.0 {
                    return error("invalid_input", "scale_x and scale_y must be positive");
                }
                let Some(rotation) = live_angle_degrees(rotation) else {
                    return error(
                        "invalid_input",
                        "rotation must convert to a finite degree value",
                    );
                };
                let Some(flip_h) = params.get("flip_h").and_then(Value::as_bool) else {
                    return error("invalid_input", "flip_h must be a boolean");
                };
                let Some(flip_v) = params.get("flip_v").and_then(Value::as_bool) else {
                    return error("invalid_input", "flip_v must be a boolean");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let current = &layer["transform"];
                let same = |key: &str, value: f64| {
                    current[key]
                        .as_f64()
                        .is_some_and(|old| (old - value).abs() < f64::EPSILON)
                };
                let unchanged = same("x", x)
                    && same("y", y)
                    && same("scaleX", scale_x)
                    && same("scaleY", scale_y)
                    && same("rotation", rotation)
                    && current["flipH"].as_bool() == Some(flip_h)
                    && current["flipV"].as_bool() == Some(flip_v);
                if !unchanged {
                    self.cancel_transform_drag(cx);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::TransformLayer {
                        id: layer_id.to_owned(),
                        transform: TransformPatch {
                            x,
                            y,
                            scale_x,
                            scale_y,
                            rotation,
                            flip_h: Some(flip_h),
                            flip_v: Some(flip_v),
                        },
                    },
                    cx,
                )
            }
            "viewport_state" | "viewport-state" => {
                let Some(value) = self.effective_camera().map(|_| viewport_value(self)) else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                json!({"ok": true, "result": value})
            }
            "set_zoom" | "set-zoom" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(requested) = params.get("zoom").and_then(Value::as_f64) else {
                    return error("invalid_input", "zoom must be a number");
                };
                if !requested.is_finite() {
                    return error("invalid_input", "zoom must be finite");
                }
                let Some(before) = self.effective_camera() else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                let clamped = requested.clamp(
                    f64::from(crate::app::NAV_ZOOM_MIN),
                    f64::from(crate::app::NAV_ZOOM_MAX),
                ) as f32;
                let unchanged = (before.zoom - clamped).abs() < f64::EPSILON as f32;
                if !unchanged {
                    self.set_zoom(clamped, cx);
                }
                json!({"ok": true, "result": {"changed": !unchanged, "document_version": version}})
            }
            "fit_to_screen" | "fit-to-screen" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(before) = self.effective_camera() else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                let Some((viewport_w, viewport_h)) = self.viewport_size() else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                let Some(target) = crate::display::canvas_bridge::Camera::fit(
                    viewport_w,
                    viewport_h,
                    doc_w as f32,
                    doc_h as f32,
                ) else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                let unchanged = (before.x - target.x).abs() < f64::EPSILON as f32
                    && (before.y - target.y).abs() < f64::EPSILON as f32
                    && (before.zoom - target.zoom).abs() < f64::EPSILON as f32;
                if !unchanged {
                    self.set_camera(target, cx);
                }
                json!({"ok": true, "result": {"changed": !unchanged, "document_version": version}})
            }
            "select_all" | "select-all" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let full = selection.as_ref().is_some_and(|s| {
                    s.x == 0.0
                        && s.y == 0.0
                        && s.angle == 0.0
                        && s.inverted != Some(true)
                        && matches!(
                            s.shape,
                            None | Some(photrez_core::document::content::SelectionShape::Rect)
                        )
                        && (s.width - doc_w).abs() < f64::EPSILON
                        && (s.height - doc_h).abs() < f64::EPSILON
                });
                self.apply_layer_command(&doc_id, version, full, Command::SelectAll, cx)
            }
            "clear_selection" | "clear-selection" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    selection.is_none(),
                    Command::ClearSelection,
                    cx,
                )
            }
            "set_selection" | "set-selection" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let num = |key: &str| -> Option<f64> {
                    params
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                };
                let (Some(x), Some(y), Some(width), Some(height), Some(angle)) = (
                    num("x"),
                    num("y"),
                    num("width"),
                    num("height"),
                    num("angle"),
                ) else {
                    return error(
                        "invalid_input",
                        "x, y, width, height, and angle must be finite numbers",
                    );
                };
                if width <= 0.0 || height <= 0.0 {
                    return error("invalid_input", "width and height must be positive");
                }
                let Some(angle) = live_angle_degrees(angle) else {
                    return error(
                        "invalid_input",
                        "angle must convert to a finite degree value",
                    );
                };
                let next = SelectionState {
                    x,
                    y,
                    width,
                    height,
                    angle,
                    shape: None,
                    inverted: None,
                };
                let unchanged = selection.as_ref() == Some(&next);
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetSelection { selection: next },
                    cx,
                )
            }
            "invert_selection" | "invert-selection" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                self.apply_layer_command(&doc_id, version, false, Command::InvertSelection, cx)
            }
            "undo" | "redo" => {
                if let Some(refusal) =
                    Self::history_text_edit_error(self.state.read(cx).text_edit.is_some())
                {
                    return refusal;
                }
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let undo = method == "undo";
                let core_cursor = self.sessions.get(&doc_id).and_then(|session| {
                    session
                        .loaded_document()
                        .registry
                        .history_query(&doc_id)
                        .map(|query| (query.cursor, query.entries.len()))
                });
                if !Self::core_history_can_step(core_cursor, undo) {
                    // The cursor cannot move, so do not call step_history: it
                    // would bump the version without moving the cursor and drop
                    // a pending canvas refresh, leaving a stale display.
                    return json!({"ok": true, "result": {"changed": false}});
                }
                match self.step_history(undo, cx) {
                    Ok(moved) => json!({"ok": true, "result": {"changed": moved}}),
                    Err(message) => error("internal_error", message.as_str()),
                }
            }
            _ => error("invalid_input", "Unknown bridge method"),
        }
    }
}
