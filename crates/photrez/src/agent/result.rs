use super::Agent;
use super::error::map_error_with_output;
use super::error::{OperationError, next_action};
use super::input::envelope;
use super::input::load;
use crate::services::document::LoadedDocument;
use photrez_core::protocol::Command;
use std::path::Path;

use serde_json::{Value, json};

/// Canonical Windows paths carry a `\\?\` prefix. Keep it for file access but
/// show the ordinary path in results.
#[cfg(windows)]
pub(super) fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.into_owned()
    }
}

/// Outside Windows the canonical-prefix rule does not apply, so display the
/// path exactly as the caller supplied it.
#[cfg(not(windows))]
pub(super) fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(super) fn success(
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

pub(super) fn change(field: &str, layer_id: &str, from: Value, to: Value) -> Value {
    json!({"layer_id": layer_id, "field": field, "from": from, "to": to})
}

pub(super) fn structural_success(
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
                    "lock_position": layer.lock_position,
                    "lock_rotation": layer.lock_rotation,
                    "lock_transparency": layer.lock_transparency,
                    "blend_mode": &layer.blend_mode,
                    "is_background": layer.is_background,
                    "basic_adjustment": &layer.basic_adjustment,
                    "has_adjustments": layer.has_adjustments,
                    "transform": &layer.transform,
                    "width": layer.width,
                    "height": layer.height,
                    "layer_type": &layer.layer_type,
                    "text_data": &layer.text_data,
                    "shape_params": &layer.shape_params,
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
}
impl Agent {
    pub(super) fn mutate(
        &self,
        operation: &'static str,
        path: &Path,
        output: &Path,
        command: Command,
        changes: Value,
    ) -> Result<Value, OperationError> {
        let (_, document) = load(&self.files, path, operation)?;
        self.mutate_loaded(operation, document, output, command, changes)
    }

    /// Apply a command to an already loaded snapshot. Callers that baked pixels
    /// from that snapshot must use this path so the saved document matches.
    pub(super) fn mutate_loaded(
        &self,
        operation: &'static str,
        mut document: LoadedDocument,
        output: &Path,
        command: Command,
        changes: Value,
    ) -> Result<Value, OperationError> {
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
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, operation, "write_failed", output))?;
        Ok(success(
            operation,
            &document_id,
            true,
            changes,
            version,
            &saved,
        ))
    }

    pub(super) fn unchanged(
        &self,
        operation: &'static str,
        path: &Path,
        output: &Path,
        changes: Value,
    ) -> Result<Value, OperationError> {
        let (_, document) = load(&self.files, path, operation)?;
        self.unchanged_loaded(operation, document, output, changes)
    }

    /// Save the snapshot that passed the no-op check. A caller that already
    /// loaded the input must use this path: reloading could publish a different
    /// file than the one the condition was checked against, while reporting
    /// `changed: false`.
    pub(super) fn unchanged_loaded(
        &self,
        operation: &'static str,
        document: LoadedDocument,
        output: &Path,
        changes: Value,
    ) -> Result<Value, OperationError> {
        let document_id = document.document_id().to_owned();
        let version = document.registry.get_history_version(&document_id);
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, operation, "write_failed", output))?;
        Ok(success(
            operation,
            &document_id,
            false,
            changes,
            version,
            &saved,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::display_path;
    use std::path::Path;

    #[cfg(windows)]
    #[test]
    fn display_path_strips_windows_canonical_prefixes() {
        // RED before fix: the same prefix stripping also ran on non-Windows
        // hosts, where the prefix is ordinary text. GREEN: Windows keeps the
        // existing conversion and shows the usable path.
        assert_eq!(
            display_path(Path::new(r"\\?\C:\work\a.ptz")),
            r"C:\work\a.ptz"
        );
        assert_eq!(
            display_path(Path::new(r"\\?\UNC\host\share\a.ptz")),
            r"\\host\share\a.ptz"
        );
        assert_eq!(display_path(Path::new(r"C:\work\a.ptz")), r"C:\work\a.ptz");
    }

    #[cfg(not(windows))]
    #[test]
    fn display_path_keeps_unix_paths_unchanged() {
        // RED before fix: drive and UNC stripping rewrote a Unix path that
        // happened to begin with the same characters. GREEN: the path is
        // returned unchanged off Windows.
        let prefixed = r"\\?\UNC\host\share\a.ptz";
        assert_eq!(display_path(Path::new(prefixed)), prefixed);
        assert_eq!(display_path(Path::new("/tmp/a.ptz")), "/tmp/a.ptz");
    }
}
