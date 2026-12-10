use std::collections::BTreeSet;
use std::path::Path;

use super::error::next_action;
use super::input::{blend_name, parse_blend};

use photrez_core::document::content::{BlendMode, LayerType, PtzLayer};
use photrez_core::protocol::{Command, LockKind};
use serde_json::{Value, json};

use photrez_storage::document::LoadedDocument;

use super::Agent;
use super::error::{OperationError, map_error_with_output};
use super::input::{envelope, layer_by_id, load, seed_pixels};
use super::result::{change, success};
use super::structural::{require_valid_new_id, validate_layer_count};

fn is_raster_source(document: &LoadedDocument, id: &str) -> bool {
    layer_by_id(document, id).is_some_and(|layer| layer.layer_type == LayerType::Raster)
}

/// Saved raster layers carry validated integer dimensions. A 0x0 raster holds
/// no pixels and contributes nothing to the decoded budget.
fn raster_decoded_bytes(layer: &PtzLayer) -> u64 {
    photrez_storage::ptz_limits::decoded_rgba_bytes(layer.width as u64, layer.height as u64)
        .unwrap_or(0)
}

fn require_unique_ids(operation: &str, ids: &[String]) -> Result<(), OperationError> {
    // Core rejects an empty batch, so an empty list must not reach it and come
    // back as a successful no-op publication.
    if ids.is_empty() {
        return Err(OperationError {
            code: "invalid_input",
            message: format!("{operation}: at least one layer id is required"),
            next_action: next_action("invalid_input"),
        });
    }
    if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(OperationError {
            code: "invalid_input",
            message: format!("{operation}: layer ids must be unique"),
            next_action: next_action("invalid_input"),
        });
    }
    Ok(())
}

/// Check the projected size before copying pixels or applying the command.
/// A batch that lands exactly on a limit is valid; only a larger stack is not.
fn require_batch_capacity(
    current: usize,
    additions: usize,
    current_bytes: u64,
    added_bytes: u64,
    operation: &str,
) -> Result<(), OperationError> {
    let count = current + additions;
    if count > photrez_storage::ptz_limits::MAX_LAYER_COUNT {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: batch produces {count} layers; the PTZ limit is {}",
                photrez_storage::ptz_limits::MAX_LAYER_COUNT
            ),
            next_action: next_action("resource_limit"),
        });
    }
    let total_bytes = current_bytes.saturating_add(added_bytes);
    if total_bytes > photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES {
        return Err(OperationError {
            code: "resource_limit",
            message: format!(
                "{operation}: batch decodes to {total_bytes} bytes; the per-document limit is {}",
                photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES
            ),
            next_action: next_action("resource_limit"),
        });
    }
    Ok(())
}

/// A duplicate keeps its source. Report each new layer as added and retain the
/// source id only as provenance.
fn duplicate_changes(sources: &[String], new_ids: &[String], operation: &str) -> Vec<Value> {
    sources
        .iter()
        .zip(new_ids)
        .map(|(source, new_id)| {
            json!({"layer_id": new_id, "field": operation, "from": false, "to": true, "source_id": source})
        })
        .collect()
}

/// Core skips a batch member only on exact equality. Build the same record set
/// so a tiny nonzero opacity is reported when core writes zero.
fn opacity_changes(ids: &[String], states: &[Option<f64>], opacity: f64) -> Vec<Value> {
    ids.iter()
        .zip(states)
        .filter_map(|(id, state)| match state {
            Some(value) if value != &opacity => {
                Some(change("opacity", id, json!(value), json!(opacity)))
            }
            _ => None,
        })
        .collect()
}

impl Agent {
    pub fn set_layers_visibility(
        &self,
        path: &Path,
        layer_ids: &[String],
        visible: bool,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layers_visibility";
        require_unique_ids(OP, layer_ids)?;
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
            return self.unchanged_loaded(OP, document, output, json!([]));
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
        self.mutate_loaded(
            OP,
            document,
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
        require_unique_ids(OP, layer_ids)?;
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
        let changes = opacity_changes(layer_ids, &states, opacity);
        if changes.is_empty() {
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        self.mutate_loaded(
            OP,
            document,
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
        require_unique_ids(OP, layer_ids)?;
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
            return self.unchanged_loaded(OP, document, output, json!([]));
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
        self.mutate_loaded(
            OP,
            document,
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
        require_unique_ids(OP, layer_ids)?;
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
            return self.unchanged_loaded(OP, document, output, json!([]));
        }
        let changes: Vec<Value> = layer_ids
            .iter()
            .zip(states.iter())
            .filter_map(|(id, state)| match state {
                Some(value) if **value != target => Some(change(
                    "blend_mode",
                    id,
                    json!(blend_name(value)),
                    json!(mode),
                )),
                _ => None,
            })
            .collect();
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::SetLayersBlendMode {
                ids: layer_ids.to_vec(),
                mode: target,
            },
            json!(changes),
        )
    }

    pub fn duplicate_layers(
        &self,
        path: &Path,
        layer_ids: &[String],
        new_layer_ids: &[String],
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "duplicate_layers";
        if layer_ids.is_empty() || layer_ids.len() != new_layer_ids.len() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: one new layer id is required per source id"),
                next_action: next_action("invalid_input"),
            });
        }
        if layer_ids.iter().collect::<BTreeSet<_>>().len() != layer_ids.len()
            || new_layer_ids.iter().collect::<BTreeSet<_>>().len() != new_layer_ids.len()
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: a layer id appears more than once"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, mut document) = load(&self.files, path, OP)?;
        for id in layer_ids {
            // Payload combinations core's replica cannot reconstruct
            // (typed_layer skips them) would silently vanish from the
            // save while the reply reports the copy added: a raster or
            // shape carrying textData, or text carrying shapeParams.
            // A raster's unused shapeParams DO persist (typed_layer keeps
            // them), so they stay allowed, as do ordinary shape/text copies.
            if let Some(source) = layer_by_id(&document, id)
                && ((matches!(source.layer_type, LayerType::Raster | LayerType::Shape)
                    && source.text_data.is_some())
                    || (source.layer_type == LayerType::Text && source.shape_params.is_some()))
            {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: source layer {id} carries a payload combination a duplicate cannot persist"
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            if layer_by_id(&document, id).is_none() {
                return Err(OperationError {
                    code: "unknown_layer",
                    message: format!("{OP}: no layer with id {id}"),
                    next_action: next_action("unknown_layer"),
                });
            }
        }
        for id in new_layer_ids {
            require_valid_new_id(&document, id, OP)?;
        }
        let (layer_count, current_bytes) = {
            let content = document.content_snapshot().ok_or_else(|| OperationError {
                code: "internal",
                message: format!("{OP}: canonical content is missing"),
                next_action: next_action("internal"),
            })?;
            let bytes = content
                .layers
                .iter()
                .filter(|layer| layer.layer_type == LayerType::Raster)
                .map(raster_decoded_bytes)
                .sum();
            (content.layers.len(), bytes)
        };
        let added_bytes: u64 = layer_ids
            .iter()
            .filter_map(|id| layer_by_id(&document, id))
            .filter(|layer| layer.layer_type == LayerType::Raster)
            .map(raster_decoded_bytes)
            .sum();
        require_batch_capacity(layer_count, layer_ids.len(), current_bytes, added_bytes, OP)?;
        for (id, new_id) in layer_ids.iter().zip(new_layer_ids.iter()) {
            if is_raster_source(&document, id) {
                let (width, height, pixels) = {
                    let canonical = document
                        .registry
                        .get_layer(document.document_id(), id)
                        .ok_or_else(|| OperationError {
                            code: "invalid_input",
                            message: format!("{OP}: source layer {id} has no raster buffer"),
                            next_action: next_action("invalid_input"),
                        })?;
                    (canonical.width, canonical.height, canonical.pixels.clone())
                };
                seed_pixels(&mut document, new_id, width, height, pixels, OP)?;
            }
        }
        let document_id = document.document_id().to_owned();
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::DuplicateLayers {
                    ids: layer_ids.to_vec(),
                    new_ids: new_layer_ids.to_vec(),
                }),
            )
            .map_err(|error| OperationError {
                code: "internal",
                message: format!("{OP}: core rejected the command: {error:?}"),
                next_action: next_action("internal"),
            })?;
        let version = document.registry.get_history_version(&document_id);
        validate_layer_count(&document, OP)?;
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        let changes = duplicate_changes(layer_ids, new_layer_ids, OP);
        Ok(success(
            OP,
            &document_id,
            true,
            json!(changes),
            version,
            &saved,
        ))
    }

    pub fn delete_layers(
        &self,
        path: &Path,
        layer_ids: &[String],
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "delete_layers";
        if layer_ids.is_empty()
            || layer_ids.iter().collect::<BTreeSet<_>>().len() != layer_ids.len()
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: at least one distinct layer id is required"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, document) = load(&self.files, path, OP)?;
        for id in layer_ids {
            if layer_by_id(&document, id).is_none() {
                return Err(OperationError {
                    code: "unknown_layer",
                    message: format!("{OP}: no layer with id {id}"),
                    next_action: next_action("unknown_layer"),
                });
            }
        }
        let changes: Vec<Value> = layer_ids
            .iter()
            .map(|id| json!({"layer_id": id, "field": OP, "from": true, "to": false}))
            .collect();
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::DeleteLayers {
                ids: layer_ids.to_vec(),
            },
            json!(changes),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photrez_core::document::layer_params::ShapeParams;

    #[test]
    fn raster_only_sources_require_a_pixel_buffer() {
        // RED before fix: duplicate_layers required a canonical raster buffer
        // for every source, so duplicating a shape layer failed.
        let mut document = LoadedDocument::seeded_background(
            "doc".to_owned(),
            "Background".to_owned(),
            1,
            1,
            vec![255; 4],
        )
        .unwrap();
        let document_id = document.document_id().to_owned();
        assert!(is_raster_source(&document, "background"));
        document
            .registry
            .apply_command(
                &document_id,
                envelope(Command::AddLayer {
                    id: "shape".to_owned(),
                    name: "Shape".to_owned(),
                    width: 1.0,
                    height: 1.0,
                    index: 0,
                    x: None,
                    y: None,
                    layer_type: Some(LayerType::Shape),
                    shape_params: Some(ShapeParams::default()),
                    text_data: None,
                }),
            )
            .unwrap();
        assert!(!is_raster_source(&document, "shape"));
    }

    #[test]
    fn batch_capacity_rejects_only_above_the_limit() {
        // RED before fix: no projected check existed, so a 201-layer batch
        // cloned every raster and applied DuplicateLayers before the save-time
        // count guard refused the file.
        // GREEN: the check runs before the copy loop; a batch landing exactly on
        // the limit is allowed.
        let limit = photrez_storage::ptz_limits::MAX_LAYER_COUNT;
        assert!(require_batch_capacity(limit - 1, 1, 0, 0, "test").is_ok());
        assert_eq!(
            require_batch_capacity(limit, 1, 0, 0, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
        assert_eq!(
            require_batch_capacity(limit - 1, 2, 0, 0, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
    }

    #[test]
    fn batch_capacity_rejects_decoded_byte_overflow() {
        // RED before fix: only the layer count was checked. Three 8192x8192
        // rasters (768 MiB) plus two copies (512 MiB) passed the count check and
        // cloned both buffers before the save budget refused at 1 GiB.
        // GREEN: the byte check runs before the copy loop; an exact-limit
        // projection stays valid.
        const LIMIT: u64 = photrez_storage::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES;
        let layer_bytes = 8_192u64 * 8_192 * 4; // 256 MiB per layer
        assert_eq!(
            require_batch_capacity(3, 2, 3 * layer_bytes, 2 * layer_bytes, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
        // Exactly at the limit is allowed; one byte over is refused.
        assert!(require_batch_capacity(1, 1, LIMIT - 4, 4, "test").is_ok());
        assert_eq!(
            require_batch_capacity(1, 1, LIMIT - 4, 8, "test")
                .unwrap_err()
                .code,
            "resource_limit"
        );
    }

    #[test]
    fn require_unique_ids_rejects_empty_batches() {
        // RED before fix: an empty layer_ids list passed validation, so the four
        // metadata setters published a new PTZ with ok:true while core refuses
        // an empty batch.
        // GREEN: empty is invalid; duplicates stay invalid; a nonempty unique
        // list stays valid and can still become a no-op batch.
        assert_eq!(
            require_unique_ids("test", &[]).unwrap_err().code,
            "invalid_input"
        );
        assert_eq!(
            require_unique_ids("test", &["a".to_owned(), "a".to_owned()])
                .unwrap_err()
                .code,
            "invalid_input"
        );
        assert!(require_unique_ids("test", &["a".to_owned()]).is_ok());
        assert!(require_unique_ids("test", &["a".to_owned(), "b".to_owned()]).is_ok());
    }

    #[test]
    fn batch_mutations_reuse_the_validated_snapshot() {
        // RED before fix: each batch setter validated layer ids against the
        // loaded document, then mutate() loaded the input again, so a swap
        // between the loads applied the command to a different document.
        // GREEN: every batch mutation goes through mutate_loaded with the
        // snapshot that passed validation.
        let source = include_str!("batch.rs");
        let production = source.split("mod tests {").next().expect("production");
        assert!(
            !production.contains("self.mutate("),
            "no batch mutation reloads by path"
        );
        assert_eq!(production.matches("self.mutate_loaded(").count(), 5);
    }

    #[test]
    fn duplicate_changes_report_the_new_layer_as_added() {
        // RED before fix: duplicate_layers reported from:true/to:false for the
        // source, implying it was removed although the copy keeps it.
        // GREEN: the change names the copy as added and keeps the source id as
        // provenance.
        let sources = vec!["source".to_owned()];
        let new_ids = vec!["copy".to_owned()];
        let changes = duplicate_changes(&sources, &new_ids, "duplicate_layers");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["layer_id"], "copy");
        assert_eq!(changes[0]["from"], false);
        assert_eq!(changes[0]["to"], true);
        assert_eq!(changes[0]["source_id"], "source");
    }

    #[test]
    fn batch_opacity_uses_exact_equality() {
        // RED before fix: 1e-16 differed from zero by less than f64::EPSILON,
        // so the no-op check hid that layer while core still wrote zero.
        // GREEN: exact equality keeps the record and still skips an equal value.
        let ids = vec!["tiny".to_owned(), "half".to_owned(), "zero".to_owned()];
        let states = vec![Some(1e-16), Some(0.5), Some(0.0)];
        let changes = opacity_changes(&ids, &states, 0.0);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0]["layer_id"], "tiny");
        assert_eq!(changes[1]["layer_id"], "half");
        assert!(changes.iter().all(|item| item["field"] == "opacity"));
        assert!(opacity_changes(&ids, &[Some(0.0); 3], 0.0).is_empty());
    }
}
