use super::error::next_action;
use std::path::Path;

use photrez_core::pixel::export::encode_image;
use photrez_core::protocol::Command;
use serde_json::{Value, json};

use crate::services::image_files::write_export_new;

use super::Agent;
use super::error::{OperationError, map_error};
use super::input::load;
use super::result::display_path;

impl Agent {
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
