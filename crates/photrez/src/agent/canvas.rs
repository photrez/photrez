use super::error::next_action;
use std::path::Path;

use photrez_core::pixel::export::encode_image;
use photrez_core::protocol::Command;
use serde_json::{Value, json};

use crate::services::image_files::write_export_new_target;

use super::Agent;
use super::error::{OperationError, map_error};
use super::input::{load, parse_rgba_hex};
use super::result::display_path;

impl Agent {
    pub fn render(&self, path: &Path, output: &Path) -> Result<Value, OperationError> {
        let (input, document) = load(&self.files, path, "render_document")?;
        let target = self
            .files
            .authorize_output_target(output)
            .map_err(|error| map_error(&error, "render_document", "write_failed"))?;
        let output_path = target.as_path();
        let (width, height, rgba) = document.canonical_rgba();
        let png =
            encode_image(width, height, rgba, "png", 100).map_err(|error| OperationError {
                code: "internal",
                message: format!("render_document: PNG encode failed: {error}"),
                next_action: next_action("internal"),
            })?;
        write_export_new_target(&target, &png)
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
            "output_path": display_path(output_path),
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
        let changes = json!([{"layer_id": null, "field": "canvas", "from": {"width": content.width, "height": content.height}, "to": {"width": width, "height": height}}]);
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::ResizeCanvas { width, height },
            changes,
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
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
        if width > limit || height > limit {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: crop size must be within the layer limit"),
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
        let changes = json!([{"layer_id": null, "field": "crop", "from": {"x": 0.0, "y": 0.0, "width": content.width, "height": content.height}, "to": {"x": x, "y": y, "width": width, "height": height}}]);
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::CropCanvas {
                x,
                y,
                width,
                height,
            },
            changes,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_crop(
        &self,
        path: &Path,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        rotation: Option<f64>,
        target_width: Option<f64>,
        target_height: Option<f64>,
        delete_cropped_pixels: Option<bool>,
        fill_background: Option<&str>,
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
        if rotation.is_some_and(|value| !value.is_finite())
            || target_width.is_some_and(|value| !value.is_finite() || value <= 0.0)
            || target_height.is_some_and(|value| !value.is_finite() || value <= 0.0)
        {
            return Err(OperationError {
                code: "invalid_input",
                message: format!("{OP}: rotation and target size must be finite"),
                next_action: next_action("invalid_input"),
            });
        }
        let fill = fill_background
            .map(|value| {
                parse_rgba_hex(value).ok_or_else(|| OperationError {
                    code: "invalid_input",
                    message: format!("{OP}: invalid fill_background: {value}"),
                    next_action: next_action("invalid_input"),
                })
            })
            .transpose()?;
        // A full-canvas crop still discards pixels of layers that extend past
        // the canvas. Route every request through core, as the live bridge
        // does; only core can decide whether the document actually changes.
        let (_, document) = load(&self.files, path, OP)?;
        let content = document.content_snapshot().ok_or_else(|| OperationError {
            code: "internal",
            message: format!("{OP}: canonical content is missing"),
            next_action: next_action("internal"),
        })?;
        let changes = json!([{"layer_id": null, "field": "crop", "from": {"x": 0.0, "y": 0.0, "width": content.width, "height": content.height}, "to": {"x": x, "y": y, "width": width, "height": height, "canvas_width": target_width.unwrap_or(width), "canvas_height": target_height.unwrap_or(height)}}]);
        self.mutate_loaded(
            OP,
            document,
            output,
            Command::ApplyCrop {
                x,
                y,
                width,
                height,
                rotation,
                target_width,
                target_height,
                delete_cropped_pixels: delete_cropped_pixels.unwrap_or(true),
                fill_background: fill,
            },
            changes,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Agent;
    use std::fs;
    use std::io::{self, ErrorKind};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/bounded-raster.ptz");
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
                match Self::from_id(&base, id) {
                    Ok(root) => return root,
                    // A stale directory from an earlier run is not our root.
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("create temp root: {err}"),
                }
            }
        }

        fn from_id(base: &Path, id: u64) -> io::Result<Self> {
            let root = base.join(format!("photrez-crop-noop-{}-{}", std::process::id(), id));
            fs::create_dir(&root)?;
            Ok(Self(root))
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

    // Red/green proof: the old `!extra && bounds match` branch returned
    // changed:false and saved the outside layer untouched. Green: the request
    // reaches core, which reports the destructive crop as a change.
    // Temp dir proof: exclusive create skips a stale id; Drop cleans up on panic.
    #[test]
    fn full_canvas_apply_crop_reaches_core_when_layer_is_outside() {
        let root = temp_root();
        let input = root.0.join("input.ptz");
        let moved = root.0.join("moved.ptz");
        let output = root.0.join("output.ptz");
        fs::write(&input, FIXTURE).expect("write fixture");

        let roots = std::slice::from_ref(&root.0);
        let agent = Agent::new(roots, roots).expect("valid roots");
        let inspected = agent.inspect(&input).expect("inspect fixture");
        let width = inspected["dimensions"]["width"].as_f64().unwrap();
        let height = inspected["dimensions"]["height"].as_f64().unwrap();
        let layer_id = inspected["layers"][0]["layer_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let moved_result = agent
            .transform_layer(
                &input, &layer_id, 1.0, 0.0, 1.0, 1.0, 0.0, false, false, &moved,
            )
            .expect("move layer outside the canvas");
        assert_eq!(moved_result["changed"], true);

        let result = agent
            .apply_crop(
                &moved, 0.0, 0.0, width, height, None, None, None, None, None, &output,
            )
            .expect("apply full-canvas crop");
        assert_eq!(
            result["changed"], true,
            "a full-canvas destructive crop must not be skipped"
        );
    }

    /// RED: `create_dir_all` joined a stale directory from an earlier run, and
    /// an assertion panic skipped the manual cleanup.
    /// GREEN: a taken id is refused and Drop removes the directory even
    /// during unwinding. `TempRoot::new` uses the same refusal to skip stale
    /// ids.
    #[test]
    fn temp_root_refuses_taken_id_and_removes_directory_on_drop() {
        let base = std::env::temp_dir();
        let base = fs::canonicalize(&base).unwrap_or(base);
        let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let root = TempRoot::from_id(&base, id).expect("create temp root");
        let path = root.0.clone();

        let err = TempRoot::from_id(&base, id).expect_err("taken id must be refused");
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);

        drop(root);
        assert!(!path.exists());
    }

    // Red/green proof: before the layer-limit guard an oversized crop passed
    // validation and reached document load (a filesystem error). With the guard
    // the method returns invalid_input before any document access.
    #[test]
    fn crop_canvas_rejects_oversized_size_without_document() {
        let agent = Agent::new(&[], &[]).expect("empty roots are valid");
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
        let path = Path::new("missing.ptz");
        let output = Path::new("out.png");

        let wide = agent
            .crop_canvas(path, 0.0, 0.0, limit + 1.0, 10.0, output)
            .expect_err("oversized width must be refused");
        assert_eq!(wide.code, "invalid_input");
        assert!(wide.message.contains("layer limit"));

        let tall = agent
            .crop_canvas(path, 0.0, 0.0, 10.0, limit + 1.0, output)
            .expect_err("oversized height must be refused");
        assert_eq!(tall.code, "invalid_input");
        assert!(tall.message.contains("layer limit"));
    }
}
