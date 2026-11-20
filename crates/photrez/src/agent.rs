//! Headless document operations shared by the CLI and MCP adapters.
//!
//! Core remains the only document authority. This module opens a document
//! through the production loader, applies the same command the UI uses, and
//! writes through root-only `FileIo` and no-replace publishers. It never starts
//! GPUI.

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use photrez_core::pixel::export::encode_image;
use photrez_core::protocol::{CONTRACT_VERSION, Command, CommandEnvelope};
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
