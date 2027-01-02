use std::path::Path;

use photrez_core::pixel::export::{decode_grayscale_png_into, png_dimensions};
use photrez_core::protocol::Command;
use photrez_storage::file_io::FileIo;
use photrez_storage::ptz_limits::MAX_IMAGE_FILE_BYTES;
use serde_json::{Value, json};

use super::Agent;
use super::error::{OperationError, map_error, map_error_with_output, next_action};
use super::input::{envelope, layer_by_id, load};
use super::result::{change, display_path, success};

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

impl Agent {
    pub fn add_layer_mask(
        &self,
        path: &Path,
        layer_id: &str,
        mode: Option<&str>,
        mask_image: Option<&Path>,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "add_layer_mask";
        let default_value = match mode.unwrap_or("reveal_all") {
            "reveal_all" => 255u8,
            "hide_all" => 0u8,
            other => {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: mode must be reveal_all or hide_all, got {other}"),
                    next_action: next_action("invalid_input"),
                });
            }
        };
        let (_, mut document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id).ok_or_else(|| OperationError {
            code: "unknown_layer",
            message: format!("{OP}: no layer with id {layer_id}"),
            next_action: next_action("unknown_layer"),
        })?;
        if layer.locked {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer {layer_id} is locked"),
                next_action: next_action("invalid_input"),
            });
        }
        if layer.mask.is_some() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer {layer_id} already has a mask"),
                next_action: next_action("invalid_input"),
            });
        }
        let document_id = document.document_id().to_owned();
        document
            .document
            .apply_command(envelope(Command::AddLayerMask {
                id: layer_id.to_owned(),
                default_value,
            }))
            .map_err(|error| OperationError {
                code: "invalid_input",
                message: format!("{OP}: {error:?}"),
                next_action: next_action("invalid_input"),
            })?;

        if let Some(image_path) = mask_image {
            let authorized = self
                .files
                .authorize_input(image_path)
                .map_err(|error| map_error(&error, OP, "invalid_input"))?;
            let png_bytes = self
                .files
                .read_approved(&authorized, MAX_IMAGE_FILE_BYTES)
                .map_err(|error| map_error(&error, OP, "invalid_input"))?;
            if !png_bytes.starts_with(PNG_SIGNATURE) {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: mask_image must be a PNG file"),
                    next_action: next_action("invalid_input"),
                });
            }
            let dims = png_dimensions(&png_bytes).map_err(|error| OperationError {
                code: "invalid_input",
                message: format!("{OP}: invalid mask PNG header: {error}"),
                next_action: next_action("invalid_input"),
            })?;
            let mask_meta = layer_by_id(&document, layer_id)
                .and_then(|l| l.mask.clone())
                .ok_or_else(|| OperationError {
                    code: "internal",
                    message: format!("{OP}: mask metadata missing after AddLayerMask"),
                    next_action: next_action("internal"),
                })?;
            if (dims.width(), dims.height()) != (mask_meta.width, mask_meta.height) {
                return Err(OperationError {
                    code: "invalid_input",
                    message: format!(
                        "{OP}: mask_image dimensions {}x{} do not match mask dimensions {}x{}",
                        dims.width(),
                        dims.height(),
                        mask_meta.width,
                        mask_meta.height
                    ),
                    next_action: next_action("invalid_input"),
                });
            }
            let len = (mask_meta.width as usize)
                .checked_mul(mask_meta.height as usize)
                .ok_or_else(|| OperationError {
                    code: "resource_limit",
                    message: format!("{OP}: mask dimensions overflow"),
                    next_action: next_action("resource_limit"),
                })?;
            let mut gray = vec![0u8; len];
            decode_grayscale_png_into(&png_bytes, &mut gray).map_err(|error| OperationError {
                code: "invalid_input",
                message: format!("{OP}: cannot decode mask PNG: {error}"),
                next_action: next_action("invalid_input"),
            })?;
            document
                .document
                .write_mask_region(layer_id, 0, 0, mask_meta.width, mask_meta.height, gray)
                .map_err(|error| OperationError {
                    code: "internal",
                    message: format!("{OP}: cannot write mask pixels: {error:?}"),
                    next_action: next_action("internal"),
                })?;
        }

        let version = document.document.history_version();
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(success(
            OP,
            &document_id,
            true,
            json!([change(
                "mask",
                layer_id,
                Value::Null,
                json!({"default_value": default_value})
            )]),
            version,
            &saved,
        ))
    }

    pub fn remove_layer_mask(
        &self,
        path: &Path,
        layer_id: &str,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "remove_layer_mask";
        let (_, document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id).ok_or_else(|| OperationError {
            code: "unknown_layer",
            message: format!("{OP}: no layer with id {layer_id}"),
            next_action: next_action("unknown_layer"),
        })?;
        if layer.locked {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer {layer_id} is locked"),
                next_action: next_action("invalid_input"),
            });
        }
        if layer.mask.is_none() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer {layer_id} has no mask"),
                next_action: next_action("invalid_input"),
            });
        }
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::RemoveLayerMask {
                id: layer_id.to_owned(),
            },
            json!([change("mask", layer_id, json!(true), Value::Null)]),
        )
    }

    pub fn set_layer_mask_options(
        &self,
        path: &Path,
        layer_id: &str,
        enabled: Option<bool>,
        inverted: Option<bool>,
        linked: Option<bool>,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_layer_mask_options";
        if enabled.is_none() && inverted.is_none() && linked.is_none() {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: provide at least one of enabled, inverted, or linked"),
                next_action: next_action("invalid_input"),
            });
        }
        let (_, mut document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id).ok_or_else(|| OperationError {
            code: "unknown_layer",
            message: format!("{OP}: no layer with id {layer_id}"),
            next_action: next_action("unknown_layer"),
        })?;
        if layer.locked {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer {layer_id} is locked"),
                next_action: next_action("invalid_input"),
            });
        }
        let mask = layer.mask.clone().ok_or_else(|| OperationError {
            code: "invalid_input",
            message: format!("{OP}: layer {layer_id} has no mask"),
            next_action: next_action("invalid_input"),
        })?;
        let mut changes = Vec::new();
        if let Some(val) = enabled
            && val != mask.enabled
        {
            changes.push(change(
                "mask.enabled",
                layer_id,
                json!(mask.enabled),
                json!(val),
            ));
        }
        if let Some(val) = inverted
            && val != mask.inverted
        {
            changes.push(change(
                "mask.inverted",
                layer_id,
                json!(mask.inverted),
                json!(val),
            ));
        }
        if let Some(val) = linked
            && val != mask.linked
        {
            changes.push(change(
                "mask.linked",
                layer_id,
                json!(mask.linked),
                json!(val),
            ));
        }
        let changed = !changes.is_empty();
        if changed {
            document
                .document
                .apply_command(envelope(Command::SetLayerMaskFlags {
                    id: layer_id.to_owned(),
                    enabled,
                    inverted,
                    linked,
                }))
                .map_err(|error| OperationError {
                    code: "internal",
                    message: format!("{OP}: core rejected the command: {error:?}"),
                    next_action: next_action("internal"),
                })?;
        }
        let version = document.document.history_version();
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        Ok(json!({
            "operation": OP,
            "ok": true,
            "changed": changed,
            "document_id": document.document_id(),
            "changes": changes,
            "document_version": version,
            "output_path": display_path(&saved),
            "error": null,
        }))
    }

    pub fn set_clipping_mask(
        &self,
        path: &Path,
        layer_id: &str,
        clipped: bool,
        output: &Path,
    ) -> Result<Value, OperationError> {
        const OP: &str = "set_clipping_mask";
        let (_, mut document) = load(&self.files, path, OP)?;
        let layer = layer_by_id(&document, layer_id).ok_or_else(|| OperationError {
            code: "unknown_layer",
            message: format!("{OP}: no layer with id {layer_id}"),
            next_action: next_action("unknown_layer"),
        })?;
        if layer.locked {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: layer {layer_id} is locked"),
                next_action: next_action("invalid_input"),
            });
        }
        if clipped && layer.is_background == Some(true) {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: background layer cannot be a clipping mask"),
                next_action: next_action("invalid_input"),
            });
        }
        let current = layer.is_clipped();
        let changed = current != clipped;
        if changed {
            document
                .document
                .apply_command(envelope(Command::SetClippingMask {
                    id: layer_id.to_owned(),
                    clipped,
                }))
                .map_err(|error| OperationError {
                    code: "internal",
                    message: format!("{OP}: core rejected the command: {error:?}"),
                    next_action: next_action("internal"),
                })?;
        }
        let version = document.document.history_version();
        let saved = document
            .save_to_no_replace(&self.files, output, &self.save_stream)
            .map_err(|error| map_error_with_output(&error, OP, "write_failed", output))?;
        let changes = if changed {
            vec![change(
                "clipping_mask",
                layer_id,
                json!(current),
                json!(clipped),
            )]
        } else {
            Vec::new()
        };
        Ok(json!({
            "operation": OP,
            "ok": true,
            "changed": changed,
            "document_id": document.document_id(),
            "changes": changes,
            "document_version": version,
            "output_path": display_path(&saved),
            "error": null,
        }))
    }
}
