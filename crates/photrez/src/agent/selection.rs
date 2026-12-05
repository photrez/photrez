use super::error::next_action;
use std::path::Path;

use photrez_core::document::content::SelectionState;
use photrez_core::protocol::Command;
use serde_json::{Value, json};

use super::Agent;
use super::error::{OperationError, map_error_with_output};
use super::input::{envelope, load};
use super::result::success;

/// SelectAll builds an unrotated, non-inverted full-canvas rectangle with no
/// shape override. Only that exact state can be skipped as a no-op; matching
/// bounds alone leave inverted, rotated or elliptical selections in place.
fn is_full_rect_selection(selection: &SelectionState, width: f64, height: f64) -> bool {
    selection.x == 0.0
        && selection.y == 0.0
        && (selection.width - width).abs() < f64::EPSILON
        && (selection.height - height).abs() < f64::EPSILON
        && selection.angle == 0.0
        && selection.shape.is_none()
        && !selection.inverted.unwrap_or(false)
}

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
            is_full_rect_selection(selection, content.width, content.height)
        });
        if full {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let changes = json!([{"layer_id": null, "field": "selection", "from": content.selection, "to": "all"}]);
        self.mutate_loaded(OP, document, output, Command::SelectAll, changes)
    }

    pub fn clear_selection(&self, path: &Path, output: &Path) -> Result<Value, OperationError> {
        const OP: &str = "clear_selection";
        let (_, document) = load(&self.files, path, OP)?;
        let current = document
            .content_snapshot()
            .and_then(|content| content.selection.clone());
        if current.is_none() {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        self.mutate_loaded(
            OP,
            document,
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
        if values.iter().any(|value| !value.is_finite())
            || width <= 0.0
            || height <= 0.0
            || !selection_corners_are_finite(x, y, width, height, angle)
        {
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
        // An absent inversion flag and `false` describe the same mask. An
        // inverted mask is a real difference: the command clears it.
        let same_mask = current.as_ref().is_some_and(|current| {
            let mut current = current.clone();
            current.inverted = current.inverted.filter(|inverted| *inverted);
            current == selection
        });
        if same_mask {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        self.mutate_loaded(
            OP,
            document,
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
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(success(
            OP,
            &document_id,
            true,
            json!([{"layer_id": null, "field": "selection", "from": current, "to": to}]),
            version,
            &saved,
        ))
    }
}

/// Each field can be finite while `x + width` or a rotated corner overflows.
/// Core rejects that geometry, so the agent check must say the same thing
/// before the command is built.
fn selection_corners_are_finite(x: f64, y: f64, width: f64, height: f64, angle: f64) -> bool {
    let (sin, cos) = angle.to_radians().sin_cos();
    let center_x = x + width / 2.0;
    let center_y = y + height / 2.0;
    let half_width = width / 2.0;
    let half_height = height / 2.0;
    [
        (-half_width, -half_height),
        (half_width, -half_height),
        (half_width, half_height),
        (-half_width, half_height),
    ]
    .iter()
    .all(|(dx, dy)| {
        (center_x + dx * cos - dy * sin).is_finite() && (center_y + dx * sin + dy * cos).is_finite()
    })
}

#[cfg(test)]
mod tests {
    use super::{is_full_rect_selection, selection_corners_are_finite};
    use photrez_core::document::content::{SelectionShape, SelectionState};

    fn full() -> SelectionState {
        SelectionState {
            x: 0.0,
            y: 0.0,
            width: 8.0,
            height: 8.0,
            angle: 0.0,
            shape: None,
            inverted: None,
        }
    }

    #[test]
    fn overflowing_selection_corners_are_refused() {
        assert!(selection_corners_are_finite(0.0, 0.0, 8.0, 8.0, 45.0));
        // Red: every field is finite, but the rotated corners overflow.
        assert!(!selection_corners_are_finite(
            f64::MAX,
            0.0,
            f64::MAX,
            1.0,
            0.0
        ));
        assert!(!selection_corners_are_finite(0.0, 0.0, 1.0, 1.0, f64::NAN));
    }

    // Red/green proof: the old bounds-only check accepted every mask below, so
    // select_all reported changed:false and left the mask in place. The strict
    // predicate rejects all non-canonical states.
    #[test]
    fn full_rect_check_rejects_non_canonical_masks_with_matching_bounds() {
        assert!(is_full_rect_selection(&full(), 8.0, 8.0));
        assert!(is_full_rect_selection(
            &SelectionState {
                inverted: Some(false),
                ..full()
            },
            8.0,
            8.0
        ));

        let inverted = SelectionState {
            inverted: Some(true),
            ..full()
        };
        assert!(
            !is_full_rect_selection(&inverted, 8.0, 8.0),
            "inverted full canvas must not skip"
        );

        let rotated = SelectionState {
            angle: 30.0,
            ..full()
        };
        assert!(
            !is_full_rect_selection(&rotated, 8.0, 8.0),
            "rotated full canvas must not skip"
        );

        let ellipse = SelectionState {
            shape: Some(SelectionShape::Ellipse),
            ..full()
        };
        assert!(
            !is_full_rect_selection(&ellipse, 8.0, 8.0),
            "elliptical full canvas must not skip"
        );

        let rect_shape = SelectionState {
            shape: Some(SelectionShape::Rect),
            ..full()
        };
        assert!(
            !is_full_rect_selection(&rect_shape, 8.0, 8.0),
            "shape override must not skip"
        );
    }
}
