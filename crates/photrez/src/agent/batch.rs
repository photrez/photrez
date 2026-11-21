use super::error::next_action;
use super::input::parse_blend;
use std::path::Path;

use photrez_core::document::content::BlendMode;
use photrez_core::protocol::{Command, LockKind};
use serde_json::{Value, json};

use super::Agent;
use super::error::OperationError;
use super::input::{layer_by_id, load};
use super::result::change;

impl Agent {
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
