use super::error::next_action;
use std::path::Path;

use photrez_core::document::content::SelectionState;
use photrez_core::protocol::Command;
use serde_json::{Value, json};

use super::Agent;
use super::error::{OperationError, map_error};
use super::input::{envelope, load};
use super::result::success;

impl Agent {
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

    pub fn invert_selection(&self, path: &Path, output: &Path) -> Result<Value, OperationError> {
        const OP: &str = "invert_selection";
        let (_, mut document) = load(&self.files, path, OP)?;
        let document_id = document.document_id().to_owned();
        let current = document
            .content_snapshot()
            .and_then(|content| content.selection.clone());
        // A fresh load seeds the canonical shadow but not the engine's local
        // selection field, which is the one InvertSelection reads.
        if let Some(selection) = &current {
            document
                .registry
                .apply_command(
                    &document_id,
                    envelope(Command::SetSelection {
                        selection: selection.clone(),
                    }),
                )
                .map_err(|error| OperationError {
                    code: "internal",
                    message: format!("{OP}: core rejected the selection seed: {error:?}"),
                    next_action: next_action("internal"),
                })?;
        }
        let to = match &current {
            Some(selection) => {
                let mut inverted = selection.clone();
                inverted.inverted = Some(!selection.inverted.unwrap_or(false));
                json!(inverted)
            }
            None => json!("all"),
        };
        document
            .registry
            .apply_command(&document_id, envelope(Command::InvertSelection))
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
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
            json!([{"layer_id": null, "field": "selection", "from": current, "to": to}]),
            version,
            output,
        ))
    }
}
