use super::error::map_error_with_output;
use super::error::next_action;
use super::result::display_path;
use std::path::Path;

use photrez_core::document::content::{BasicAdjustment, PtzLayer, Transform2D};
use photrez_core::protocol::{
    CONTRACT_VERSION, Command, CommandEnvelope, LockKind, TransformPatch,
};
use serde_json::{Value, json};

use super::Agent;
use super::error::OperationError;
use super::input::{blend_name, layer_by_id, load, parse_blend, parse_lock};
use super::result::change;

/// Core's Rename arm turns a Background back into a normal layer: it clears the
/// flag and both locks. Report every field core actually wrote.
fn rename_changes(layer_id: &str, layer: &PtzLayer, name: &str) -> Vec<Value> {
    let mut changes = if layer.name == name {
        Vec::new()
    } else {
        vec![change("name", layer_id, json!(&layer.name), json!(name))]
    };
    if layer.is_background == Some(true) {
        changes.push(change("is_background", layer_id, json!(true), json!(false)));
        if layer.lock_position != Some(false) {
            changes.push(change(
                "lock_position",
                layer_id,
                json!(layer.lock_position),
                json!(false),
            ));
        }
        if layer.lock_rotation != Some(false) {
            changes.push(change(
                "lock_rotation",
                layer_id,
                json!(layer.lock_rotation),
                json!(false),
            ));
        }
    }
    changes
}

/// Core's SetBackgroundFlag arm enables both locks with the flag. Report each
/// lock that was not already enabled.
fn background_flag_changes(layer_id: &str, layer: &PtzLayer) -> Vec<Value> {
    let mut changes = if layer.is_background == Some(true) {
        Vec::new()
    } else {
        vec![change(
            "is_background",
            layer_id,
            json!(layer.is_background),
            json!(true),
        )]
    };
    for (field, current) in [
        ("lock_position", layer.lock_position),
        ("lock_rotation", layer.lock_rotation),
    ] {
        if current != Some(true) {
            changes.push(change(field, layer_id, json!(current), json!(true)));
        }
    }
    changes
}

/// Core clamps every adjustment channel to [-100, 100] on write. Normalize the
/// request before comparing and reporting so a clamped value is never shown as
/// a change that core will not persist.
fn normalized_adjustment(brightness: f64, contrast: f64, saturation: f64) -> BasicAdjustment {
    BasicAdjustment {
        brightness: brightness.clamp(-100.0, 100.0),
        contrast: contrast.clamp(-100.0, 100.0),
        saturation: saturation.clamp(-100.0, 100.0),
    }
}

/// A stored flag can disagree with the adjustment it describes: a hand-edited
/// file may omit `has_adjustments` or keep `true` with no values. Core derives
/// the flag from the adjustment, so a request is a no-op only when both the
/// value and the derived flag already match.
fn adjustment_unchanged(
    current: Option<&BasicAdjustment>,
    current_flag: Option<bool>,
    next: Option<&BasicAdjustment>,
    next_flag: bool,
) -> bool {
    current == next && current_flag == Some(next_flag)
}

/// Mirror core's Reorder arm: remove and reinsert, then pin the Background at
/// the bottom. Returns the projected layer order, or `None` when core refuses
/// the move because the layer is the Background.
fn reordered_order(layers: &[PtzLayer], from: usize, to: usize) -> Option<Vec<&str>> {
    let moved = layers.get(from)?;
    if moved.is_background == Some(true) {
        return None;
    }
    let mut ids: Vec<&str> = layers.iter().map(|layer| layer.id.as_str()).collect();
    let moved_id = ids.remove(from);
    ids.insert(to.min(ids.len()), moved_id);
    if let Some(background) = layers
        .iter()
        .find(|layer| layer.is_background == Some(true))
        && let Some(pos) = ids.iter().position(|id| *id == background.id.as_str())
        && pos + 1 != ids.len()
    {
        let id = ids.remove(pos);
        ids.push(id);
    }
    debug_assert!(ids.contains(&moved_id));
    Some(ids)
}

/// Re-seating the Background can leave the dragged layer at its old index while
/// other layers move. Report every layer whose saved index actually changes.
fn reorder_changes(current: &[&str], projected: &[&str]) -> Vec<Value> {
    current
        .iter()
        .enumerate()
        .filter_map(|(from, id)| {
            projected
                .iter()
                .position(|candidate| candidate == id)
                .filter(|to| *to != from)
                .map(|to| change("index", id, json!(from), json!(to)))
        })
        .collect()
}

impl Agent {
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
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| {
                map_error_with_output(&error, "set_layer_visibility", "write_failed", output)
            })?;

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
            "output_path": display_path(&saved),
            "error": null,
        }))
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
        // Exact equality only. An epsilon window silently keeps a tiny nonzero
        // opacity when the caller asks for full transparency.
        if current == opacity {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        self.mutate_loaded(
            OP,
            document,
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
        if name.is_empty() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: name must not be empty"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, document) = load(&self.files, path, OP)?;
        let current = layer_by_id(&document, layer_id).cloned();
        let Some(current) = current else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        // Core's Rename arm also clears the Background flag and both locks.
        // A Background with an unchanged name must still take that path.
        if current.name == name && current.is_background != Some(true) {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let changes = rename_changes(layer_id, &current, name);
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::Rename {
                id: layer_id.to_owned(),
                name: name.to_owned(),
            },
            json!(changes),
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
        if to >= content.layers.len() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: target index is out of range"),
                next_action: next_action("invalid_input"),
            });
        }
        let from = content
            .layers
            .iter()
            .position(|layer| layer.id == layer_id)
            .ok_or_else(|| OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            })?;
        let Some(projected) = reordered_order(&content.layers, from, to) else {
            return Err(OperationError {
                code: "invalid_input",
                message: format!(
                    "{OP}: the Background is pinned to the bottom and cannot be reordered"
                ),
                next_action: next_action("invalid_input"),
            });
        };
        let current: Vec<&str> = content
            .layers
            .iter()
            .map(|layer| layer.id.as_str())
            .collect();
        if current == projected {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let changes = json!(reorder_changes(&current, &projected));
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::Reorder {
                id: layer_id.to_owned(),
                to,
            },
            changes,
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
        let prior = match kind {
            LockKind::Base => Some(layer.locked),
            LockKind::Transparency => layer.lock_transparency,
            LockKind::Position => layer.lock_position,
            LockKind::Rotation => layer.lock_rotation,
        };
        let current = prior.unwrap_or(false);
        if current == locked {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let field = match kind {
            LockKind::Base => "locked",
            LockKind::Transparency => "lock_transparency",
            LockKind::Position => "lock_position",
            LockKind::Rotation => "lock_rotation",
        };
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::SetLocked {
                id: layer_id.to_owned(),
                kind,
                locked,
            },
            json!([change(field, layer_id, json!(prior), json!(locked))]),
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
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let from = blend_name(&layer.blend_mode);
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::SetBlendMode {
                id: layer_id.to_owned(),
                mode: target,
            },
            json!([change("blend_mode", layer_id, json!(from), json!(mode))]),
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
        let layer = layer_by_id(&document, layer_id)
            .cloned()
            .ok_or_else(|| OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            })?;
        // Core's SetBackgroundFlag arm also enables both locks, so a layer that
        // is already Background but unlocked still needs the command.
        if layer.is_background == Some(true)
            && layer.lock_position == Some(true)
            && layer.lock_rotation == Some(true)
        {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let changes = background_flag_changes(layer_id, &layer);
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::SetBackgroundFlag {
                id: layer_id.to_owned(),
            },
            json!(changes),
        )
    }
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
        let Some(layer) = layer_by_id(&document, layer_id) else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        let current = Transform2D {
            x: layer.transform.x,
            y: layer.transform.y,
            scale_x: layer.transform.scale_x,
            scale_y: layer.transform.scale_y,
            rotation: layer.transform.rotation,
            flip_h: layer.transform.flip_h,
            flip_v: layer.transform.flip_v,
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
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        // Mirror the core lock rules so a locked layer is refused here with
        // invalid_input instead of reported as transformed. The base lock
        // blocks every field, position blocks x/y, rotation blocks rotation.
        let position_differs = current.x != x || current.y != y;
        let rotation_differs = current.rotation != rotation;
        let lock_reason = if layer.locked
            && (position_differs
                || rotation_differs
                || current.scale_x != scale_x
                || current.scale_y != scale_y
                || current.flip_h != flip_h
                || current.flip_v != flip_v)
        {
            Some("layer is locked")
        } else if layer.lock_position == Some(true) && position_differs {
            Some("layer position is locked")
        } else if layer.lock_rotation == Some(true) && rotation_differs {
            Some("layer rotation is locked")
        } else {
            None
        };
        if let Some(reason) = lock_reason {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: {reason}: {layer_id}"),
                next_action: next_action("invalid_input"),
            });
        }
        self.mutate_loaded(
            OP,
            document,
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
        let adjustment = normalized_adjustment(brightness, contrast, saturation);
        let (_, document) = load(&self.files, path, OP)?;
        let Some(layer) = layer_by_id(&document, layer_id) else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        let current = layer.basic_adjustment.clone();
        let current_flag = layer.has_adjustments;
        // Core derives the flag from the clamped adjustment, so report the same
        // transition the saved document will carry.
        let adjusted = adjustment.brightness != 0.0
            || adjustment.contrast != 0.0
            || adjustment.saturation != 0.0;
        if adjustment_unchanged(current.as_ref(), current_flag, Some(&adjustment), adjusted) {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let mut changes = vec![change(
            "basic_adjustment",
            layer_id,
            json!(current),
            json!(adjustment),
        )];
        if current_flag != Some(adjusted) {
            changes.push(change(
                "has_adjustments",
                layer_id,
                json!(current_flag),
                json!(adjusted),
            ));
        }
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::SetAdjustment {
                id: layer_id.to_owned(),
                adjustment: Some(adjustment),
            },
            json!(changes),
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
        let Some(layer) = layer_by_id(&document, layer_id) else {
            return Err(OperationError {
                code: "unknown_layer",
                message: format!("{OP}: no layer with id {layer_id}"),
                next_action: next_action("unknown_layer"),
            });
        };
        let current = layer.basic_adjustment.clone();
        let current_flag = layer.has_adjustments;
        if adjustment_unchanged(current.as_ref(), current_flag, None, false) {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let mut changes = vec![change(
            "basic_adjustment",
            layer_id,
            json!(current),
            json!(null),
        )];
        if current_flag != Some(false) {
            changes.push(change(
                "has_adjustments",
                layer_id,
                json!(current_flag),
                json!(false),
            ));
        }
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::SetAdjustment {
                id: layer_id.to_owned(),
                adjustment: None,
            },
            json!(changes),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photrez_storage::document::LoadedDocument;
    use std::fs;
    use std::io::{self, ErrorKind};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const FIXTURE: &[u8] = include_bytes!("../../../photrez/tests/fixtures/bounded-raster.ptz");
    static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

    /// Owns one temp directory. Drop removes it, including on assertion panic.
    #[derive(Debug)]
    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let base = std::env::temp_dir();
            let base = fs::canonicalize(&base).unwrap_or(base);
            loop {
                let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
                let path = base.join(format!("photrez-opacity-{}-{id}", std::process::id()));
                match Self::from_path(path) {
                    Ok(root) => return root,
                    // A stale directory from an earlier run is not our root.
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("create temp root: {err}"),
                }
            }
        }

        fn from_path(path: PathBuf) -> io::Result<Self> {
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    fn temp_root() -> TempRoot {
        TempRoot::new()
    }

    #[test]
    fn set_layer_opacity_applies_tiny_nonzero_to_zero() {
        // RED before fix: the epsilon guard treated 1e-20 as equal to zero and
        // returned changed:false without writing the layer.
        // GREEN: exact equality sends the request to core, which saves opacity
        // zero; an exact repeat still stays a no-op.
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let tiny = root.0.join("tiny.ptz");
        let output = root.0.join("output.ptz");
        let repeat = root.0.join("repeat.ptz");
        fs::write(&input, FIXTURE).expect("write fixture");

        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let inspected = agent.inspect(&input).expect("inspect fixture");
        let layer_id = inspected["layers"][0]["layer_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let tiny_result = agent
            .set_layer_opacity(&input, &layer_id, 1e-20, &tiny)
            .expect("set tiny opacity");
        assert_eq!(tiny_result["changed"], true);
        let result = agent
            .set_layer_opacity(&tiny, &layer_id, 0.0, &output)
            .expect("set zero opacity");
        assert_eq!(result["changed"], true, "a tiny value is not zero");
        let after = agent.inspect(&output).expect("inspect output");
        assert_eq!(after["layers"][0]["opacity"].as_f64(), Some(0.0));

        let unchanged = agent
            .set_layer_opacity(&output, &layer_id, 0.0, &repeat)
            .expect("repeat zero opacity");
        assert_eq!(unchanged["changed"], false, "an exact repeat is a no-op");
    }

    /// RED before fix: `create_dir_all` joined a stale directory from an earlier
    /// run, and an assertion panic skipped the manual cleanup.
    /// GREEN: exclusive create refuses a taken path; Drop removes only the
    /// directory this test created, even during unwinding.
    #[test]
    fn opacity_temp_root_refuses_taken_path_and_removes_directory_on_drop() {
        let root = temp_root();
        let path = root.0.clone();

        let err = TempRoot::from_path(path.clone()).expect_err("taken path must be refused");
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);

        drop(root);
        assert!(!path.exists());
    }

    fn three_layer_stack() -> Vec<PtzLayer> {
        let mut document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let document_id = document.document_id().to_owned();
        for name in ["A", "B"] {
            document
                .registry
                .apply_command(
                    &document_id,
                    super::super::input::envelope(Command::AddLayer {
                        id: name.to_owned(),
                        name: name.to_owned(),
                        width: 1.0,
                        height: 1.0,
                        index: 0,
                        x: None,
                        y: None,
                        layer_type: None,
                        shape_params: None,
                        text_data: None,
                    }),
                )
                .unwrap();
        }
        document.content_snapshot().unwrap().layers.clone()
    }

    #[test]
    fn rename_background_reports_the_cleared_flags() {
        // RED before fix: renaming a Background reported only the name while
        // core also cleared is_background and both locked-transform flags.
        // GREEN: every field core writes is reported; a normal rename stays
        // name-only.
        let layers = three_layer_stack();
        let background = layers
            .iter()
            .find(|layer| layer.is_background == Some(true))
            .unwrap()
            .clone();
        let changes = rename_changes(&background.id, &background, "Renamed");
        assert_eq!(changes.len(), 4);
        assert_eq!(changes[0]["field"], "name");
        assert_eq!(changes[1]["field"], "is_background");
        assert_eq!(changes[1]["from"], true);
        assert_eq!(changes[1]["to"], false);
        assert_eq!(changes[2]["field"], "lock_position");
        assert_eq!(changes[2]["to"], false);
        assert_eq!(changes[3]["field"], "lock_rotation");
        assert_eq!(changes[3]["to"], false);

        let normal = layers[0].clone();
        let normal_changes = rename_changes(&normal.id, &normal, "Renamed");
        assert_eq!(normal_changes.len(), 1, "an ordinary rename is name-only");
        assert_eq!(normal_changes[0]["field"], "name");

        // A Background that keeps its name still clears its flags, so the name
        // must not be reported as a change.
        let same_name = rename_changes(&background.id, &background, &background.name);
        assert_eq!(same_name.len(), 3);
        assert_eq!(same_name[0]["field"], "is_background");
        assert!(
            same_name.iter().all(|change| change["field"] != "name"),
            "an unchanged name is not a change"
        );
    }

    #[test]
    fn background_flag_reports_each_lock_transition() {
        // RED before fix: marking a layer as Background reported only the flag
        // while core also enabled the position and rotation locks.
        // GREEN: both lock transitions are reported; a lock already enabled is
        // not reported again.
        let layers = three_layer_stack();
        let normal = layers[0].clone();
        let changes = background_flag_changes(&normal.id, &normal);
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0]["field"], "is_background");
        assert_eq!(changes[0]["from"], serde_json::Value::Null);
        assert_eq!(changes[0]["to"], true);
        assert_eq!(changes[1]["field"], "lock_position");
        assert_eq!(changes[1]["to"], true);
        assert_eq!(changes[2]["field"], "lock_rotation");
        assert_eq!(changes[2]["to"], true);

        let mut already_locked = normal.clone();
        already_locked.lock_position = Some(true);
        already_locked.lock_rotation = Some(true);
        assert_eq!(
            background_flag_changes(&already_locked.id, &already_locked).len(),
            1
        );

        // Already Background but unlocked: only the locks are new, and the
        // flag itself is not reported again.
        let mut background_unlocked = already_locked.clone();
        background_unlocked.is_background = Some(true);
        background_unlocked.lock_position = Some(false);
        background_unlocked.lock_rotation = Some(false);
        let changes = background_flag_changes(&background_unlocked.id, &background_unlocked);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0]["field"], "lock_position");
        assert_eq!(changes[1]["field"], "lock_rotation");
    }

    #[test]
    fn adjustment_values_are_normalized_to_the_saved_range() {
        // RED before fix: a 150 brightness request reported 0 -> 150 although
        // core clamps to 100 on write, so changed:true claimed a value that was
        // never saved.
        // GREEN: the change record carries core's clamped values.
        let normalized = normalized_adjustment(150.0, 200.0, -300.0);
        assert_eq!(normalized.brightness, 100.0);
        assert_eq!(normalized.contrast, 100.0);
        assert_eq!(normalized.saturation, -100.0);
        let current = BasicAdjustment::default();
        assert_ne!(Some(&current), Some(&normalized));
    }

    #[test]
    fn reorder_result_uses_the_saved_stack_index() {
        // RED before fix: moving A to index 1 in [A, Background] reported 0 -> 1
        // while core re-seated Background and saved A at index 0.
        // GREEN: the result reports the index core actually saves, and a
        // Background move is refused instead of reported as a change.
        let layers = three_layer_stack();
        assert_eq!(layers[2].is_background, Some(true));
        let order = reordered_order(&layers, 0, 2).expect("reorder the top layer");
        assert_eq!(order[1], layers[0].id.as_str());
        let order = reordered_order(&layers, 0, 1).expect("reorder to the middle");
        assert_eq!(order[1], layers[0].id.as_str());
        assert_eq!(reordered_order(&layers, 2, 0), None);
    }

    #[test]
    fn reorder_reports_every_layer_whose_index_changes() {
        // RED before fix: with [B, Background, A] moving B to index 1, core saved
        // [B, A, Background] but the result reported only B: 0 -> 0.
        // GREEN: compare saved and projected stacks and report each moved index.
        let mut layers = three_layer_stack(); // [B, A, Background]
        let b_id = layers[0].id.clone();
        let a_id = layers[1].id.clone();
        let background_id = layers[2].id.clone();
        layers.swap(1, 2); // [B, Background, A]: Background off the bottom.
        let projected = reordered_order(&layers, 0, 1).expect("reorder B");
        let current: Vec<&str> = layers.iter().map(|layer| layer.id.as_str()).collect();
        let changes = reorder_changes(&current, &projected);
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().any(|item| item["layer_id"] == background_id
            && item["from"] == json!(1)
            && item["to"] == json!(2)));
        assert!(changes.iter().any(|item| item["layer_id"] == a_id
            && item["from"] == json!(2)
            && item["to"] == json!(1)));
        assert!(changes.iter().all(|item| item["layer_id"] != b_id));

        // An unchanged full order still reports no changes.
        let layers = three_layer_stack();
        let current: Vec<&str> = layers.iter().map(|layer| layer.id.as_str()).collect();
        let projected = reordered_order(&layers, 1, 1).expect("identity reorder");
        assert!(reorder_changes(&current, &projected).is_empty());
    }

    #[test]
    fn reorder_noop_uses_the_full_projected_order() {
        // RED before fix: the guard compared only the moved index with `from`.
        // Re-seating Background changed the whole stack while that index stayed
        // the same, so the save was skipped.
        // GREEN: a no-op needs the complete projected order to match.
        let mut layers = three_layer_stack();
        layers.swap(1, 2); // [B, Background, A]: Background is off the bottom.
        let projected = reordered_order(&layers, 0, 1).expect("reorder B");
        let current: Vec<&str> = layers.iter().map(|layer| layer.id.as_str()).collect();
        assert_eq!(
            projected.iter().position(|id| *id == layers[0].id.as_str()),
            Some(0)
        );
        assert_ne!(projected, current);

        let layers = three_layer_stack();
        let projected = reordered_order(&layers, 1, 1).expect("identity reorder");
        let current: Vec<&str> = layers.iter().map(|layer| layer.id.as_str()).collect();
        assert_eq!(projected, current);
    }

    /// RED: the no-op guard compared only the stored values, so a `true` flag
    /// with no adjustment, or an adjustment with no flag, was reported as
    /// unchanged while core would have rewritten the flag. GREEN: the guard
    /// also compares the flag core derives.
    #[test]
    fn adjustment_noop_compares_the_derived_flag() {
        let brightness = BasicAdjustment {
            brightness: 25.0,
            ..BasicAdjustment::default()
        };
        assert!(!adjustment_unchanged(
            Some(&brightness),
            None,
            Some(&brightness),
            true
        ));
        assert!(!adjustment_unchanged(None, Some(true), None, false));
        assert!(adjustment_unchanged(
            Some(&brightness),
            Some(true),
            Some(&brightness),
            true
        ));
        assert!(adjustment_unchanged(None, Some(false), None, false));
    }
}
