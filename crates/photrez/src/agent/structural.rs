use super::error::map_error;
use super::error::next_action;
use super::input::composite_subset;
use super::input::{envelope, require_new_id, seed_pixels};
use photrez_core::document::content::{LayerType, PtzLayer};
use std::path::Path;

use photrez_core::protocol::{Command, RasterizePixels};
use serde_json::{Value, json};

use super::Agent;
use super::error::OperationError;
use super::input::{layer_by_id, load};
use super::result::{change, structural_success, success};

impl Agent {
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
}

impl Agent {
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
}
