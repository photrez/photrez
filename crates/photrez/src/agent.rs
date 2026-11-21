//! Headless document operations shared by the CLI and MCP adapters.
//!
//! Core remains the only document authority. This module opens a document
//! through the production loader, applies the same command the UI uses, and
//! writes through root-only `FileIo` and no-replace publishers. It never starts
//! GPUI.

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use photrez_core::document::content::{
    BasicAdjustment, BlendMode, LayerType, PtzLayer, SelectionState, Transform2D,
};
use photrez_core::pixel::export::encode_image;
use photrez_core::protocol::RasterizePixels;
use photrez_core::protocol::{
    CONTRACT_VERSION, Command, CommandEnvelope, LockKind, TransformPatch,
};
use serde_json::{Value, json};

use crate::services::document::{LoadedDocument, load_document_candidate};
use crate::services::error::ServiceError;
use crate::services::file_io::RootFileIo;
use crate::services::image_files::write_export_new;
use crate::services::save_stream::SaveStream;

/// A refused operation with the fields the adapter contract promises.
#[derive(Debug)]
pub struct OperationError {
    pub code: &'static str,
    pub message: String,
    pub next_action: &'static str,
}

impl fmt::Display for OperationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for OperationError {}

impl OperationError {
    /// The adapter result for a failed operation.
    pub fn to_result(&self, operation: &str) -> Value {
        json!({
            "operation": operation,
            "ok": false,
            "changed": false,
            "document_id": null,
            "changes": [],
            "document_version": null,
            "output_path": null,
            "error": {
                "code": self.code,
                "message": self.message,
                "next_action": self.next_action,
            },
        })
    }
}

fn next_action(code: &'static str) -> &'static str {
    match code {
        "unknown_layer" => "Run inspect_document and use a layer_id from its layers list.",
        "path_outside_root" => "Add the directory to --read-root or --write-root and retry.",
        "output_exists" => "Choose a new output path; agent writes never replace a file.",
        "resource_limit" => "Use a smaller document or raise the documented archive limit.",
        "write_failed" => "Check that the write root exists and is writable, then retry.",
        "invalid_input" => "Check the input path and document format, then retry.",
        _ => "Report this failure with the operation and input path.",
    }
}

fn map_error(error: &ServiceError, operation: &str, io_code: &'static str) -> OperationError {
    let code = match error {
        ServiceError::ResourceLimit(_) => "resource_limit",
        ServiceError::Conflict(_) => "output_exists",
        ServiceError::Validation(message) if message.contains("outside the configured") => {
            "path_outside_root"
        }
        ServiceError::Validation(_) => "invalid_input",
        ServiceError::Io(_) => io_code,
        ServiceError::Internal(_) => "internal",
    };
    OperationError {
        code,
        message: format!("{operation}: {error}"),
        next_action: next_action(code),
    }
}

/// Canonical Windows paths carry a `\\?\` prefix. Keep it for file access but
/// show the ordinary path in results.
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.into_owned()
    }
}

fn load(
    files: &RootFileIo,
    path: &Path,
    operation: &str,
) -> Result<(PathBuf, LoadedDocument), OperationError> {
    let input = files
        .authorize_input(path)
        .map_err(|error| map_error(&error, operation, "invalid_input"))?;
    let document = load_document_candidate(files, &input)
        .map_err(|error| map_error(&error, operation, "invalid_input"))?;
    Ok((input, document))
}

/// The shared operation surface. One instance owns roots for one process.
pub struct Agent {
    files: RootFileIo,
    save_stream: SaveStream,
}

impl Agent {
    pub fn new(read_roots: &[PathBuf], write_roots: &[PathBuf]) -> Result<Self, ServiceError> {
        Ok(Self {
            files: RootFileIo::new(read_roots, write_roots)?,
            save_stream: SaveStream,
        })
    }

    pub fn inspect(&self, path: &Path) -> Result<Value, OperationError> {
        let (_, document) = load(&self.files, path, "inspect_document")?;
        let (width, height, _) = document.canonical_rgba();
        let version = document
            .registry
            .get_history_version(document.document_id());
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: "inspect_document: canonical content is missing".to_owned(),
            next_action: next_action("internal"),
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
                    "blend_mode": &layer.blend_mode,
                    "is_background": layer.is_background,
                    "basic_adjustment": &layer.basic_adjustment,
                    "has_adjustments": layer.has_adjustments,
                    "transform": &layer.transform,
                    "width": layer.width,
                    "height": layer.height,
                })
            })
            .collect();
        Ok(json!({
            "operation": "inspect_document",
            "ok": true,
            "changed": false,
            "document_id": document.document_id(),
            "dimensions": {"width": width, "height": height},
            "layers": layers,
            "selection": &content.selection,
            "document_version": version,
            "changes": [],
            "output_path": null,
            "error": null,
        }))
    }

    pub fn set_layer_visibility(
        &self,
        path: &Path,
        layer_id: &str,
        visible: bool,
        output: &Path,
    ) -> Result<Value, OperationError> {
        let (_, mut document) = load(&self.files, path, "set_layer_visibility")?;
        let current = document
            .content_snapshot()
            .and_then(|content| content.layers.iter().find(|layer| layer.id == layer_id))
            .map(|layer| layer.visible)
            .ok_or_else(|| OperationError {
                code: "unknown_layer",
                message: format!("set_layer_visibility: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            })?;

        let changed = current != visible;
        let document_id = document.document_id().to_owned();
        if changed {
            let envelope = CommandEnvelope {
                contract_version: CONTRACT_VERSION,
                expected_version: None,
                command: Command::SetLayersVisible {
                    ids: vec![layer_id.to_owned()],
                    visible,
                },
            };
            document
                .registry
                .apply_command(&document_id, envelope)
                .map_err(|error| OperationError {
                    code: "internal",
                    message: format!("set_layer_visibility: core rejected the command: {error:?}"),
                    next_action: next_action("internal"),
                })?;
        }
        let version = document
            .registry
            .get_history_version(document.document_id());
        document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error(&error, "set_layer_visibility", "write_failed"))?;

        let changes = if changed {
            vec![json!({
                "layer_id": layer_id,
                "field": "visible",
                "from": current,
                "to": visible,
            })]
        } else {
            Vec::new()
        };
        Ok(json!({
            "operation": "set_layer_visibility",
            "ok": true,
            "changed": changed,
            "document_id": document.document_id(),
            "changes": changes,
            "document_version": version,
            "output_path": display_path(output),
            "error": null,
        }))
    }

    pub fn render(&self, path: &Path, output: &Path) -> Result<Value, OperationError> {
        let (input, document) = load(&self.files, path, "render_document")?;
        let output_path = self
            .files
            .authorize_output(output)
            .map_err(|error| map_error(&error, "render_document", "write_failed"))?;
        let (width, height, rgba) = document.canonical_rgba();
        let png =
            encode_image(width, height, rgba, "png", 100).map_err(|error| OperationError {
                code: "internal",
                message: format!("render_document: PNG encode failed: {error}"),
                next_action: next_action("internal"),
            })?;
        write_export_new(&output_path, &png)
            .map_err(|error| map_error(&error, "render_document", "write_failed"))?;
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
            "output_path": display_path(&output_path),
            "dimensions": {"width": width, "height": height},
            "error": null,
        }))
    }
}

fn envelope(command: Command) -> CommandEnvelope {
    CommandEnvelope {
        contract_version: CONTRACT_VERSION,
        expected_version: None,
        command,
    }
}

fn layer_by_id<'a>(document: &'a LoadedDocument, id: &str) -> Option<&'a PtzLayer> {
    document
        .content_snapshot()
        .and_then(|content| content.layers.iter().find(|layer| layer.id == id))
}

fn parse_blend(value: &str) -> Option<BlendMode> {
    match value {
        "normal" => Some(BlendMode::Normal),
        "multiply" => Some(BlendMode::Multiply),
        "screen" => Some(BlendMode::Screen),
        "overlay" => Some(BlendMode::Overlay),
        "darken" => Some(BlendMode::Darken),
        "lighten" => Some(BlendMode::Lighten),
        "color-dodge" => Some(BlendMode::ColorDodge),
        "color-burn" => Some(BlendMode::ColorBurn),
        "soft-light" => Some(BlendMode::SoftLight),
        "hard-light" => Some(BlendMode::HardLight),
        "difference" => Some(BlendMode::Difference),
        "exclusion" => Some(BlendMode::Exclusion),
        _ => None,
    }
}

fn parse_lock(value: &str) -> Option<LockKind> {
    match value {
        "base" => Some(LockKind::Base),
        "transparency" => Some(LockKind::Transparency),
        "position" => Some(LockKind::Position),
        "rotation" => Some(LockKind::Rotation),
        _ => None,
    }
}

fn success(
    operation: &'static str,
    document_id: &str,
    changed: bool,
    changes: Value,
    version: Option<u64>,
    output: &Path,
) -> Value {
    json!({
        "operation": operation,
        "ok": true,
        "changed": changed,
        "document_id": document_id,
        "changes": changes,
        "document_version": version,
        "output_path": display_path(output),
        "error": null,
    })
}

fn change(field: &str, layer_id: &str, from: Value, to: Value) -> Value {
    json!({"layer_id": layer_id, "field": field, "from": from, "to": to})
}

/// One operation, shared by the CLI and MCP adapters.
#[derive(Debug)]
pub enum Operation {
    Inspect {
        path: PathBuf,
    },
    Save {
        path: PathBuf,
        output: PathBuf,
    },
    SetLayerVisibility {
        path: PathBuf,
        layer_id: String,
        visible: bool,
        output: PathBuf,
    },
    SetLayerOpacity {
        path: PathBuf,
        layer_id: String,
        opacity: f64,
        output: PathBuf,
    },
    RenameLayer {
        path: PathBuf,
        layer_id: String,
        name: String,
        output: PathBuf,
    },
    ReorderLayer {
        path: PathBuf,
        layer_id: String,
        to: usize,
        output: PathBuf,
    },
    SetLayerLocked {
        path: PathBuf,
        layer_id: String,
        lock: String,
        locked: bool,
        output: PathBuf,
    },
    SetLayerBlendMode {
        path: PathBuf,
        layer_id: String,
        mode: String,
        output: PathBuf,
    },
    SetBackgroundFlag {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    DeleteLayer {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    AddLayer {
        path: PathBuf,
        layer_id: String,
        name: String,
        width: f64,
        height: f64,
        output: PathBuf,
    },
    TransformLayer {
        path: PathBuf,
        layer_id: String,
        x: f64,
        y: f64,
        scale_x: f64,
        scale_y: f64,
        rotation: f64,
        flip_h: bool,
        flip_v: bool,
        output: PathBuf,
    },
    SetLayerAdjustment {
        path: PathBuf,
        layer_id: String,
        brightness: f64,
        contrast: f64,
        saturation: f64,
        output: PathBuf,
    },
    ClearLayerAdjustment {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    ResizeCanvas {
        path: PathBuf,
        width: f64,
        height: f64,
        output: PathBuf,
    },
    CropCanvas {
        path: PathBuf,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        output: PathBuf,
    },
    SelectAll {
        path: PathBuf,
        output: PathBuf,
    },
    ClearSelection {
        path: PathBuf,
        output: PathBuf,
    },
    SetSelection {
        path: PathBuf,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        angle: f64,
        output: PathBuf,
    },
    SetLayersVisibility {
        path: PathBuf,
        layer_ids: Vec<String>,
        visible: bool,
        output: PathBuf,
    },
    SetLayersOpacity {
        path: PathBuf,
        layer_ids: Vec<String>,
        opacity: f64,
        output: PathBuf,
    },
    SetLayersLocked {
        path: PathBuf,
        layer_ids: Vec<String>,
        locked: bool,
        output: PathBuf,
    },
    SetLayersBlendMode {
        path: PathBuf,
        layer_ids: Vec<String>,
        mode: String,
        output: PathBuf,
    },
    DuplicateLayer {
        path: PathBuf,
        layer_id: String,
        new_id: String,
        output: PathBuf,
    },
    MergeDown {
        path: PathBuf,
        layer_id: String,
        new_id: String,
        output: PathBuf,
    },
    MergeSelected {
        path: PathBuf,
        layer_ids: Vec<String>,
        new_id: String,
        output: PathBuf,
    },
    Flatten {
        path: PathBuf,
        new_id: String,
        output: PathBuf,
    },
    RasterizeLayer {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    ApplyBasicAdjustment {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    ApplyCrop {
        path: PathBuf,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        output: PathBuf,
    },
    Render {
        path: PathBuf,
        output: PathBuf,
    },
}

impl Agent {
    fn mutate(
        &self,
        operation: &'static str,
        path: &Path,
        output: &Path,
        command: Command,
        changes: Value,
    ) -> Result<Value, OperationError> {
        let (_, mut document) = load(&self.files, path, operation)?;
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(&document_id, envelope(command))
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{operation}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error(&error, operation, "write_failed"))?;
        Ok(success(
            operation,
            &document_id,
            true,
            changes,
            version,
            output,
        ))
    }

    fn unchanged(
        &self,
        operation: &'static str,
        path: &Path,
        output: &Path,
        changes: Value,
    ) -> Result<Value, OperationError> {
        let (_, document) = load(&self.files, path, operation)?;
        let document_id = document.document_id().to_owned();
        let version = document.registry.get_history_version(&document_id);
        document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error(&error, operation, "write_failed"))?;
        Ok(success(
            operation,
            &document_id,
            false,
            changes,
            version,
            output,
        ))
    }

    pub fn run(&self, operation: Operation) -> Result<Value, OperationError> {
        match operation {
            Operation::Inspect { path } => self.inspect(&path),
            Operation::Render { path, output } => self.render(&path, &output),
            Operation::Save { path, output } => {
                self.unchanged("save_document", &path, &output, json!([]))
            }
            Operation::SetLayerVisibility {
                path,
                layer_id,
                visible,
                output,
            } => self.set_layer_visibility(&path, &layer_id, visible, &output),
            Operation::SetLayerOpacity {
                path,
                layer_id,
                opacity,
                output,
            } => self.set_layer_opacity(&path, &layer_id, opacity, &output),
            Operation::RenameLayer {
                path,
                layer_id,
                name,
                output,
            } => self.rename_layer(&path, &layer_id, &name, &output),
            Operation::ReorderLayer {
                path,
                layer_id,
                to,
                output,
            } => self.reorder_layer(&path, &layer_id, to, &output),
            Operation::SetLayerLocked {
                path,
                layer_id,
                lock,
                locked,
                output,
            } => self.set_layer_locked(&path, &layer_id, &lock, locked, &output),
            Operation::SetLayerBlendMode {
                path,
                layer_id,
                mode,
                output,
            } => self.set_layer_blend_mode(&path, &layer_id, &mode, &output),
            Operation::SetBackgroundFlag {
                path,
                layer_id,
                output,
            } => self.set_background_flag(&path, &layer_id, &output),
            Operation::DeleteLayer {
                path,
                layer_id,
                output,
            } => self.delete_layer(&path, &layer_id, &output),
            Operation::AddLayer {
                path,
                layer_id,
                name,
                width,
                height,
                output,
            } => self.add_layer(&path, &layer_id, &name, width, height, &output),
            Operation::TransformLayer {
                path,
                layer_id,
                x,
                y,
                scale_x,
                scale_y,
                rotation,
                flip_h,
                flip_v,
                output,
            } => self.transform_layer(
                &path, &layer_id, x, y, scale_x, scale_y, rotation, flip_h, flip_v, &output,
            ),
            Operation::SetLayerAdjustment {
                path,
                layer_id,
                brightness,
                contrast,
                saturation,
                output,
            } => self
                .set_layer_adjustment(&path, &layer_id, brightness, contrast, saturation, &output),
            Operation::ClearLayerAdjustment {
                path,
                layer_id,
                output,
            } => self.clear_layer_adjustment(&path, &layer_id, &output),
            Operation::ResizeCanvas {
                path,
                width,
                height,
                output,
            } => self.resize_canvas(&path, width, height, &output),
            Operation::CropCanvas {
                path,
                x,
                y,
                width,
                height,
                output,
            } => self.crop_canvas(&path, x, y, width, height, &output),
            Operation::SelectAll { path, output } => self.select_all(&path, &output),
            Operation::ClearSelection { path, output } => self.clear_selection(&path, &output),
            Operation::SetSelection {
                path,
                x,
                y,
                width,
                height,
                angle,
                output,
            } => self.set_selection(&path, x, y, width, height, angle, &output),
            Operation::SetLayersVisibility {
                path,
                layer_ids,
                visible,
                output,
            } => self.set_layers_visibility(&path, &layer_ids, visible, &output),
            Operation::SetLayersOpacity {
                path,
                layer_ids,
                opacity,
                output,
            } => self.set_layers_opacity(&path, &layer_ids, opacity, &output),
            Operation::SetLayersLocked {
                path,
                layer_ids,
                locked,
                output,
            } => self.set_layers_locked(&path, &layer_ids, locked, &output),
            Operation::SetLayersBlendMode {
                path,
                layer_ids,
                mode,
                output,
            } => self.set_layers_blend_mode(&path, &layer_ids, &mode, &output),
            Operation::DuplicateLayer {
                path,
                layer_id,
                new_id,
                output,
            } => self.duplicate_layer(&path, &layer_id, &new_id, &output),
            Operation::MergeDown {
                path,
                layer_id,
                new_id,
                output,
            } => self.merge_down(&path, &layer_id, &new_id, &output),
            Operation::MergeSelected {
                path,
                layer_ids,
                new_id,
                output,
            } => self.merge_selected(&path, &layer_ids, &new_id, &output),
            Operation::Flatten {
                path,
                new_id,
                output,
            } => self.flatten(&path, &new_id, &output),
            Operation::RasterizeLayer {
                path,
                layer_id,
                output,
            } => self.rasterize_layer(&path, &layer_id, &output),
            Operation::ApplyBasicAdjustment {
                path,
                layer_id,
                output,
            } => self.apply_basic_adjustment(&path, &layer_id, &output),
            Operation::ApplyCrop {
                path,
                x,
                y,
                width,
                height,
                output,
            } => self.apply_crop(&path, x, y, width, height, &output),
        }
    }

    pub fn set_layer_opacity(
        &self,
        path: &Path,
        layer_id: &str,
        opacity: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layer_opacity";
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: opacity must be between 0 and 1"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, document) = load(&self.files, path, OP)?;
        let current = layer_by_id(&document, layer_id).map(|layer| layer.opacity);
        let Some(current) = current else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        if (current - opacity).abs() < f64::EPSILON {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::SetOpacity {
                id: layer_id.to_owned(),
                opacity,
            },
            json!([change("opacity", layer_id, json!(current), json!(opacity))]),
        )
    }

    pub fn rename_layer(
        &self,
        path: &Path,
        layer_id: &str,
        name: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "rename_layer";
        let (_, document) = load(&self.files, path, OP)?;
        let current = layer_by_id(&document, layer_id).map(|layer| layer.name.clone());
        let Some(current) = current else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        if current == name {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::Rename {
                id: layer_id.to_owned(),
                name: name.to_owned(),
            },
            json!([change("name", layer_id, json!(current), json!(name))]),
        )
    }

    pub fn reorder_layer(
        &self,
        path: &Path,
        layer_id: &str,
        to: usize,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "reorder_layer";
        let (_, document) = load(&self.files, path, OP)?;
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: format!("{OP}: canonical content is missing"),
            next_action: next_action("internal"),
        })?;
        let from = content
            .layers
            .iter()
            .position(|layer| layer.id == layer_id)
            .ok_or_else(|| OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            })?;
        if from == to {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::Reorder {
                id: layer_id.to_owned(),
                to,
            },
            json!([change("index", layer_id, json!(from), json!(to))]),
        )
    }

    pub fn set_layer_locked(
        &self,
        path: &Path,
        layer_id: &str,
        lock: &str,
        locked: bool,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layer_locked";
        let Some(kind) = parse_lock(lock) else {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: lock must be base, transparency, position, or rotation"),
                next_action: next_action("invalid_input"),
            });
        };
        let (_, document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id).ok_or_else(|| OperationError {
            code: "unknown_layer",
            message: format!("{OP}: no layer with id {layer_id}"),
            next_action: next_action("unknown_layer"),
        })?;
        let current = match kind {
            LockKind::Base => Some(layer.locked),
            LockKind::Transparency => layer.lock_transparency,
            LockKind::Position => layer.lock_position,
            LockKind::Rotation => layer.lock_rotation,
        }
        .unwrap_or(false);
        if current == locked {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::SetLocked {
                id: layer_id.to_owned(),
                kind,
                locked,
            },
            json!([change("locked", layer_id, json!(current), json!(locked))]),
        )
    }

    pub fn set_layer_blend_mode(
        &self,
        path: &Path,
        layer_id: &str,
        mode: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layer_blend_mode";
        let Some(target) = parse_blend(mode) else {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: unknown blend mode {mode}"),
                next_action: next_action("invalid_input"),
            });
        };
        let (_, document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id).ok_or_else(|| OperationError {
            code: "unknown_layer",
            message: format!("{OP}: no layer with id {layer_id}"),
            next_action: next_action("unknown_layer"),
        })?;
        if layer.blend_mode == target {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::SetBlendMode {
                id: layer_id.to_owned(),
                mode: target,
            },
            json!([change(
                "blend_mode",
                layer_id,
                json!(format!("{:?}", layer.blend_mode).to_lowercase()),
                json!(mode)
            )]),
        )
    }

    pub fn set_background_flag(
        &self,
        path: &Path,
        layer_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_background_flag";
        let (_, document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id).ok_or_else(|| OperationError {
            code: "unknown_layer",
            message: format!("{OP}: no layer with id {layer_id}"),
            next_action: next_action("unknown_layer"),
        })?;
        if layer.is_background.unwrap_or(false) {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::SetBackgroundFlag {
                id: layer_id.to_owned(),
            },
            json!([change("is_background", layer_id, json!(false), json!(true))]),
        )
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
        self.mutate(
            OP,
            path,
            output,
            Command::DeleteLayer {
                id: layer_id.to_owned(),
            },
            json!([{"layer_id": layer_id, "field": "deleted", "from": true, "to": false}]),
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
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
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
                    "{OP}: width and height must be whole pixels within the layer limit"
                ),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, mut document) = load(&self.files, path, OP)?;
        if layer_by_id(&document, layer_id).is_some() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer id {layer_id} already exists"),
                next_action: next_action("invalid_input"),
            });
        }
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
        let (w, h) = (width as u32, height as u32);
        let bytes = (w as usize)
            .checked_mul(h as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| OperationError {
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
        document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error(&error, OP, "write_failed"))?;
        Ok(success(
            OP,
            &document_id,
            true,
            json!([{"layer_id": layer_id, "field": "added", "from": false, "to": true}]),
            version,
            output,
        ))
    }

    // The operation's fields are part of the MCP tool schema, so the method
    // mirrors that shape instead of packing arguments into a struct.
    #[allow(clippy::too_many_arguments)]
    pub fn transform_layer(
        &self,
        path: &Path,
        layer_id: &str,
        x: f64,
        y: f64,
        scale_x: f64,
        scale_y: f64,
        rotation: f64,
        flip_h: bool,
        flip_v: bool,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "transform_layer";
        let values = [x, y, scale_x, scale_y, rotation];
        if values.iter().any(|value| !value.is_finite()) || scale_x <= 0.0 || scale_y <= 0.0 {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: transform needs finite values and positive scale"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, document) = load(&self.files, path, OP)?;
        let current = layer_by_id(&document, layer_id).map(|layer| Transform2D {
            x: layer.transform.x,
            y: layer.transform.y,
            scale_x: layer.transform.scale_x,
            scale_y: layer.transform.scale_y,
            rotation: layer.transform.rotation,
            flip_h: layer.transform.flip_h,
            flip_v: layer.transform.flip_v,
        });
        let Some(current) = current else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        let target = Transform2D {
            x,
            y,
            scale_x,
            scale_y,
            rotation,
            flip_h,
            flip_v,
        };
        if current == target {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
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
            json!([change("transform", layer_id, json!(current), json!(target))]),
        )
    }

    pub fn set_layer_adjustment(
        &self,
        path: &Path,
        layer_id: &str,
        brightness: f64,
        contrast: f64,
        saturation: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layer_adjustment";
        let values = [brightness, contrast, saturation];
        if values.iter().any(|value| !value.is_finite()) {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: adjustment values must be finite"),
                next_action: next_action("invalid_input"),
            });
        }
        let adjustment = BasicAdjustment {
            brightness,
            contrast,
            saturation,
        };
        let (_, document) = load(&self.files, path, OP)?;
        let current = layer_by_id(&document, layer_id).map(|layer| layer.basic_adjustment.clone());
        let Some(current) = current else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        if current.as_ref() == Some(&adjustment) {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::SetAdjustment {
                id: layer_id.to_owned(),
                adjustment: Some(adjustment.clone()),
            },
            json!([change(
                "basic_adjustment",
                layer_id,
                json!(current),
                json!(adjustment)
            )]),
        )
    }

    pub fn clear_layer_adjustment(
        &self,
        path: &Path,
        layer_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "clear_layer_adjustment";
        let (_, document) = load(&self.files, path, OP)?;
        let current = layer_by_id(&document, layer_id).map(|layer| layer.basic_adjustment.clone());
        let Some(current) = current else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        if current.is_none() {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::SetAdjustment {
                id: layer_id.to_owned(),
                adjustment: None,
            },
            json!([change(
                "basic_adjustment",
                layer_id,
                json!(current),
                json!(null)
            )]),
        )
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
            || width < 1.0
            || height < 1.0
            || width > limit
            || height > limit
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: dimensions must be finite and within the layer limit"),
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
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::ResizeCanvas { width, height },
            json!([{"layer_id": null, "field": "canvas", "from": {"width": content.width, "height": content.height}, "to": {"width": width, "height": height}}]),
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
        if values.iter().any(|value| !value.is_finite()) || width < 1.0 || height < 1.0 {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: crop needs finite values and positive size"),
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
        {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::CropCanvas {
                x,
                y,
                width,
                height,
            },
            json!([{"layer_id": null, "field": "crop", "from": {"x": 0.0, "y": 0.0, "width": content.width, "height": content.height}, "to": {"x": x, "y": y, "width": width, "height": height}}]),
        )
    }

    pub fn select_all(&self, path: &Path, output: &Path) -> Result<Value, OperationError> {
        const OP: &str = "select_all";
        let (_, document) = load(&self.files, path, OP)?;
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: format!("{OP}: canonical content is missing"),
            next_action: next_action("internal"),
        })?;
        let full = content.selection.as_ref().is_some_and(|selection| {
            selection.x == 0.0
                && selection.y == 0.0
                && (selection.width - content.width).abs() < f64::EPSILON
                && (selection.height - content.height).abs() < f64::EPSILON
        });
        if full {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::SelectAll,
            json!([{"layer_id": null, "field": "selection", "from": content.selection, "to": "all"}]),
        )
    }

    pub fn clear_selection(&self, path: &Path, output: &Path) -> Result<Value, OperationError> {
        const OP: &str = "clear_selection";
        let (_, document) = load(&self.files, path, OP)?;
        let current = document
            .content_snapshot()
            .and_then(|content| content.selection.clone());
        if current.is_none() {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::ClearSelection,
            json!([{"layer_id": null, "field": "selection", "from": current, "to": null}]),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_selection(
        &self,
        path: &Path,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        angle: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_selection";
        let values = [x, y, width, height, angle];
        if values.iter().any(|value| !value.is_finite()) || width <= 0.0 || height <= 0.0 {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: selection needs finite values and positive size"),
                next_action: next_action("invalid_input"),
            });
        }
        let selection = SelectionState {
            x,
            y,
            width,
            height,
            angle,
            shape: None,
            inverted: None,
        };
        let (_, document) = load(&self.files, path, OP)?;
        let current = document
            .content_snapshot()
            .and_then(|content| content.selection.clone());
        if current.as_ref() == Some(&selection) {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::SetSelection {
                selection: selection.clone(),
            },
            json!([{"layer_id": null, "field": "selection", "from": current, "to": selection}]),
        )
    }

    pub fn set_layers_visibility(
        &self,
        path: &Path,
        layer_ids: &[String],
        visible: bool,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layers_visibility";
        let (_, document) = load(&self.files, path, OP)?;
        let states: Vec<Option<bool>> = layer_ids
            .iter()
            .map(|id| layer_by_id(&document, id).map(|layer| layer.visible))
            .collect();
        if states.iter().any(Option::is_none) {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: at least one layer id is unknown"),
                next_action: next_action("unknown_layer"),
            });
        }
        if states.iter().all(|state| state == &Some(visible)) {
            return self.unchanged(OP, path, output, json!([]));
        }
        let changes: Vec<Value> = layer_ids
            .iter()
            .zip(states.iter())
            .filter_map(|(id, state)| match state {
                Some(value) if *value != visible => {
                    Some(change("visible", id, json!(value), json!(visible)))
                }
                _ => None,
            })
            .collect();
        self.mutate(
            OP,
            path,
            output,
            Command::SetLayersVisible {
                ids: layer_ids.to_vec(),
                visible,
            },
            json!(changes),
        )
    }

    pub fn set_layers_opacity(
        &self,
        path: &Path,
        layer_ids: &[String],
        opacity: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layers_opacity";
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: opacity must be between 0 and 1"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, document) = load(&self.files, path, OP)?;
        let states: Vec<Option<f64>> = layer_ids
            .iter()
            .map(|id| layer_by_id(&document, id).map(|layer| layer.opacity))
            .collect();
        if states.iter().any(Option::is_none) {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: at least one layer id is unknown"),
                next_action: next_action("unknown_layer"),
            });
        }
        if states
            .iter()
            .all(|state| state.is_some_and(|value| (value - opacity).abs() < f64::EPSILON))
        {
            return self.unchanged(OP, path, output, json!([]));
        }
        let changes: Vec<Value> = layer_ids
            .iter()
            .zip(states.iter())
            .filter_map(|(id, state)| match state {
                Some(value) if (value - opacity).abs() >= f64::EPSILON => {
                    Some(change("opacity", id, json!(value), json!(opacity)))
                }
                _ => None,
            })
            .collect();
        self.mutate(
            OP,
            path,
            output,
            Command::SetLayersOpacity {
                ids: layer_ids.to_vec(),
                opacity,
            },
            json!(changes),
        )
    }

    pub fn set_layers_locked(
        &self,
        path: &Path,
        layer_ids: &[String],
        locked: bool,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layers_locked";
        let (_, document) = load(&self.files, path, OP)?;
        let states: Vec<Option<bool>> = layer_ids
            .iter()
            .map(|id| layer_by_id(&document, id).map(|layer| layer.locked))
            .collect();
        if states.iter().any(Option::is_none) {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: at least one layer id is unknown"),
                next_action: next_action("unknown_layer"),
            });
        }
        if states.iter().all(|state| state == &Some(locked)) {
            return self.unchanged(OP, path, output, json!([]));
        }
        let changes: Vec<Value> = layer_ids
            .iter()
            .zip(states.iter())
            .filter_map(|(id, state)| match state {
                Some(value) if *value != locked => {
                    Some(change("locked", id, json!(value), json!(locked)))
                }
                _ => None,
            })
            .collect();
        self.mutate(
            OP,
            path,
            output,
            Command::SetLayersLocked {
                ids: layer_ids.to_vec(),
                kind: LockKind::Base,
                locked,
            },
            json!(changes),
        )
    }

    pub fn set_layers_blend_mode(
        &self,
        path: &Path,
        layer_ids: &[String],
        mode: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layers_blend_mode";
        let Some(target) = parse_blend(mode) else {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: unknown blend mode {mode}"),
                next_action: next_action("invalid_input"),
            });
        };
        let (_, document) = load(&self.files, path, OP)?;
        let states: Vec<Option<&BlendMode>> = layer_ids
            .iter()
            .map(|id| layer_by_id(&document, id).map(|layer| &layer.blend_mode))
            .collect();
        if states.iter().any(Option::is_none) {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: at least one layer id is unknown"),
                next_action: next_action("unknown_layer"),
            });
        }
        if states.iter().all(|state| state == &Some(&target)) {
            return self.unchanged(OP, path, output, json!([]));
        }
        let changes: Vec<Value> = layer_ids
            .iter()
            .zip(states.iter())
            .filter_map(|(id, state)| match state {
                Some(value) if **value != target => Some(change(
                    "blend_mode",
                    id,
                    json!(format!("{value:?}").to_lowercase()),
                    json!(mode),
                )),
                _ => None,
            })
            .collect();
        self.mutate(
            OP,
            path,
            output,
            Command::SetLayersBlendMode {
                ids: layer_ids.to_vec(),
                mode: target,
            },
            json!(changes),
        )
    }
}

fn composite_subset(
    document: &LoadedDocument,
    layers: Vec<PtzLayer>,
    operation: &str,
) -> Result<(u32, u32, Vec<u8>), OperationError> {
    let content = document.content_snapshot().ok_or_else(|| OperationError {
        code: "internal",
        message: format!("{operation}: canonical content is missing"),
        next_action: next_action("internal"),
    })?;
    let mut subset = content.clone();
    subset.layers = layers;
    let composite = photrez_core::render::compositor::composite_layers_with_font_data(
        &subset,
        &document.registry,
        Some(crate::INTER),
    )
    .map_err(|error| OperationError {
        code: "internal",
        message: format!("{operation}: composite failed: {error}"),
        next_action: next_action("internal"),
    })?;
    Ok((composite.width, composite.height, composite.pixels))
}

fn seed_pixels(
    document: &mut LoadedDocument,
    layer_id: &str,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    operation: &str,
) -> Result<(), OperationError> {
    let document_id = document.document_id().to_owned();
    document
        .registry
        .add_layer(&document_id, layer_id, width, height, pixels)
        .map_err(|error| OperationError {
            code: "internal",
            message: format!("{operation}: cannot seed merged pixels: {error}"),
            next_action: next_action("internal"),
        })
}

fn require_new_id(
    document: &LoadedDocument,
    new_id: &str,
    operation: &str,
) -> Result<(), OperationError> {
    if new_id.is_empty() || layer_by_id(document, new_id).is_some() {
        return Err(OperationError {
            code: "invalid_input",
            message: format!("{operation}: new layer id must be non-empty and unused"),
            next_action: next_action("invalid_input"),
        });
    }
    Ok(())
}

fn structural_success(
    operation: &'static str,
    document_id: &str,
    sources: &[String],
    new_id: &str,
    version: Option<u64>,
    output: &Path,
) -> Value {
    let changes: Vec<Value> = sources
        .iter()
        .map(|id| {
            json!({"layer_id": id, "field": operation, "from": true, "to": false, "result_id": new_id})
        })
        .collect();
    success(
        operation,
        document_id,
        true,
        json!(changes),
        version,
        output,
    )
}

impl Agent {
    pub fn duplicate_layer(
        &self,
        path: &Path,
        layer_id: &str,
        new_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "duplicate_layer";
        let (_, mut document) = load(&self.files, path, OP)?;
        require_new_id(&document, new_id, OP)?;
        let source = layer_by_id(&document, layer_id)
            .cloned()
            .ok_or_else(|| OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            })?;
        let canonical = document
            .registry
            .get_layer(document.document_id(), layer_id)
            .ok_or_else(|| OperationError {
                code: "invalid_input",
                message: format!("{OP}: source layer has no raster buffer"),
                next_action: next_action("invalid_input"),
            })?;
        let (width, height, pixels) = (canonical.width, canonical.height, canonical.pixels.clone());
        seed_pixels(&mut document, new_id, width, height, pixels, OP)?;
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
        document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error(&error, OP, "write_failed"))?;
        Ok(structural_success(
            OP,
            &document_id,
            std::slice::from_ref(&source.id),
            new_id,
            version,
            output,
        ))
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
            let pair = vec![content.layers[index].clone(), bottom.clone()];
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
        document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error(&error, OP, "write_failed"))?;
        Ok(structural_success(
            OP,
            &document_id,
            &[layer_id.to_owned(), bottom_id],
            new_id,
            version,
            output,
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
        document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error(&error, OP, "write_failed"))?;
        Ok(structural_success(
            OP,
            &document_id,
            &sources,
            new_id,
            version,
            output,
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
        document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error(&error, OP, "write_failed"))?;
        Ok(structural_success(
            OP,
            &document_id,
            &sources,
            new_id,
            version,
            output,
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
            return self.unchanged(OP, path, output, json!([]));
        }
        let rendered = match layer.layer_type {
            LayerType::Text => layer.text_data.as_ref().and_then(|data| {
                photrez_core::render::rasterize_text_preview(data, Some(crate::INTER))
            }),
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
        self.mutate(
            OP,
            path,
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
            return self.unchanged(OP, path, output, json!([]));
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
        self.mutate(
            OP,
            path,
            output,
            Command::ApplyBasicAdjustment {
                id: layer_id.to_owned(),
                pixels,
            },
            json!([change(
                "adjustment_baked",
                layer_id,
                json!(true),
                json!(false)
            )]),
        )
    }

    pub fn apply_crop(
        &self,
        path: &Path,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "apply_crop";
        let values = [x, y, width, height];
        if values.iter().any(|value| !value.is_finite()) || width < 1.0 || height < 1.0 {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: crop needs finite values and positive size"),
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
        {
            return self.unchanged(OP, path, output, json!([]));
        }
        self.mutate(
            OP,
            path,
            output,
            Command::ApplyCrop {
                x,
                y,
                width,
                height,
                rotation: None,
                target_width: None,
                target_height: None,
                delete_cropped_pixels: true,
                fill_background: None,
            },
            json!([{"layer_id": null, "field": "crop", "from": {"x": 0.0, "y": 0.0, "width": content.width, "height": content.height}, "to": {"x": x, "y": y, "width": width, "height": height}}]),
        )
    }
}
