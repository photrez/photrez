use std::path::PathBuf;

use serde_json::{Value, json};

use super::Agent;
use super::error::OperationError;

/// One operation, shared by the CLI and MCP adapters.
#[derive(Debug)]
pub enum Operation {
    Inspect {
        path: PathBuf,
    },
    Save {
        path: PathBuf,
        output: PathBuf,
    },
    SetLayerVisibility {
        path: PathBuf,
        layer_id: String,
        visible: bool,
        output: PathBuf,
    },
    SetLayerOpacity {
        path: PathBuf,
        layer_id: String,
        opacity: f64,
        output: PathBuf,
    },
    RenameLayer {
        path: PathBuf,
        layer_id: String,
        name: String,
        output: PathBuf,
    },
    ReorderLayer {
        path: PathBuf,
        layer_id: String,
        to: usize,
        output: PathBuf,
    },
    SetLayerLocked {
        path: PathBuf,
        layer_id: String,
        lock: String,
        locked: bool,
        output: PathBuf,
    },
    SetLayerBlendMode {
        path: PathBuf,
        layer_id: String,
        mode: String,
        output: PathBuf,
    },
    SetBackgroundFlag {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    DeleteLayer {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    AddLayer {
        path: PathBuf,
        layer_id: String,
        name: String,
        width: f64,
        height: f64,
        output: PathBuf,
    },
    TransformLayer {
        path: PathBuf,
        layer_id: String,
        x: f64,
        y: f64,
        scale_x: f64,
        scale_y: f64,
        rotation: f64,
        flip_h: bool,
        flip_v: bool,
        output: PathBuf,
    },
    SetLayerAdjustment {
        path: PathBuf,
        layer_id: String,
        brightness: f64,
        contrast: f64,
        saturation: f64,
        output: PathBuf,
    },
    ClearLayerAdjustment {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    ResizeCanvas {
        path: PathBuf,
        width: f64,
        height: f64,
        output: PathBuf,
    },
    CropCanvas {
        path: PathBuf,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        output: PathBuf,
    },
    SelectAll {
        path: PathBuf,
        output: PathBuf,
    },
    ClearSelection {
        path: PathBuf,
        output: PathBuf,
    },
    SetSelection {
        path: PathBuf,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        angle: f64,
        output: PathBuf,
    },
    SetLayersVisibility {
        path: PathBuf,
        layer_ids: Vec<String>,
        visible: bool,
        output: PathBuf,
    },
    SetLayersOpacity {
        path: PathBuf,
        layer_ids: Vec<String>,
        opacity: f64,
        output: PathBuf,
    },
    SetLayersLocked {
        path: PathBuf,
        layer_ids: Vec<String>,
        locked: bool,
        output: PathBuf,
    },
    SetLayersBlendMode {
        path: PathBuf,
        layer_ids: Vec<String>,
        mode: String,
        output: PathBuf,
    },
    DuplicateLayer {
        path: PathBuf,
        layer_id: String,
        new_id: String,
        output: PathBuf,
    },
    MergeDown {
        path: PathBuf,
        layer_id: String,
        new_id: String,
        output: PathBuf,
    },
    MergeSelected {
        path: PathBuf,
        layer_ids: Vec<String>,
        new_id: String,
        output: PathBuf,
    },
    Flatten {
        path: PathBuf,
        new_id: String,
        output: PathBuf,
    },
    RasterizeLayer {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    ApplyBasicAdjustment {
        path: PathBuf,
        layer_id: String,
        output: PathBuf,
    },
    ApplyCrop {
        path: PathBuf,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        output: PathBuf,
    },
    Render {
        path: PathBuf,
        output: PathBuf,
    },
    DuplicateLayers {
        path: PathBuf,
        layer_ids: Vec<String>,
        new_layer_ids: Vec<String>,
        output: PathBuf,
    },
    DeleteLayers {
        path: PathBuf,
        layer_ids: Vec<String>,
        output: PathBuf,
    },
    InvertSelection {
        path: PathBuf,
        output: PathBuf,
    },
}

impl Agent {
    pub fn run(&self, operation: Operation) -> Result<Value, OperationError> {
        match operation {
            Operation::Inspect { path } => self.inspect(&path),
            Operation::Render { path, output } => self.render(&path, &output),
            Operation::Save { path, output } => {
                self.unchanged("save_document", &path, &output, json!([]))
            }
            Operation::SetLayerVisibility {
                path,
                layer_id,
                visible,
                output,
            } => self.set_layer_visibility(&path, &layer_id, visible, &output),
            Operation::SetLayerOpacity {
                path,
                layer_id,
                opacity,
                output,
            } => self.set_layer_opacity(&path, &layer_id, opacity, &output),
            Operation::RenameLayer {
                path,
                layer_id,
                name,
                output,
            } => self.rename_layer(&path, &layer_id, &name, &output),
            Operation::ReorderLayer {
                path,
                layer_id,
                to,
                output,
            } => self.reorder_layer(&path, &layer_id, to, &output),
            Operation::SetLayerLocked {
                path,
                layer_id,
                lock,
                locked,
                output,
            } => self.set_layer_locked(&path, &layer_id, &lock, locked, &output),
            Operation::SetLayerBlendMode {
                path,
                layer_id,
                mode,
                output,
            } => self.set_layer_blend_mode(&path, &layer_id, &mode, &output),
            Operation::SetBackgroundFlag {
                path,
                layer_id,
                output,
            } => self.set_background_flag(&path, &layer_id, &output),
            Operation::DeleteLayer {
                path,
                layer_id,
                output,
            } => self.delete_layer(&path, &layer_id, &output),
            Operation::AddLayer {
                path,
                layer_id,
                name,
                width,
                height,
                output,
            } => self.add_layer(&path, &layer_id, &name, width, height, &output),
            Operation::TransformLayer {
                path,
                layer_id,
                x,
                y,
                scale_x,
                scale_y,
                rotation,
                flip_h,
                flip_v,
                output,
            } => self.transform_layer(
                &path, &layer_id, x, y, scale_x, scale_y, rotation, flip_h, flip_v, &output,
            ),
            Operation::SetLayerAdjustment {
                path,
                layer_id,
                brightness,
                contrast,
                saturation,
                output,
            } => self
                .set_layer_adjustment(&path, &layer_id, brightness, contrast, saturation, &output),
            Operation::ClearLayerAdjustment {
                path,
                layer_id,
                output,
            } => self.clear_layer_adjustment(&path, &layer_id, &output),
            Operation::ResizeCanvas {
                path,
                width,
                height,
                output,
            } => self.resize_canvas(&path, width, height, &output),
            Operation::CropCanvas {
                path,
                x,
                y,
                width,
                height,
                output,
            } => self.crop_canvas(&path, x, y, width, height, &output),
            Operation::SelectAll { path, output } => self.select_all(&path, &output),
            Operation::ClearSelection { path, output } => self.clear_selection(&path, &output),
            Operation::SetSelection {
                path,
                x,
                y,
                width,
                height,
                angle,
                output,
            } => self.set_selection(&path, x, y, width, height, angle, &output),
            Operation::SetLayersVisibility {
                path,
                layer_ids,
                visible,
                output,
            } => self.set_layers_visibility(&path, &layer_ids, visible, &output),
            Operation::SetLayersOpacity {
                path,
                layer_ids,
                opacity,
                output,
            } => self.set_layers_opacity(&path, &layer_ids, opacity, &output),
            Operation::SetLayersLocked {
                path,
                layer_ids,
                locked,
                output,
            } => self.set_layers_locked(&path, &layer_ids, locked, &output),
            Operation::SetLayersBlendMode {
                path,
                layer_ids,
                mode,
                output,
            } => self.set_layers_blend_mode(&path, &layer_ids, &mode, &output),
            Operation::DuplicateLayer {
                path,
                layer_id,
                new_id,
                output,
            } => self.duplicate_layer(&path, &layer_id, &new_id, &output),
            Operation::MergeDown {
                path,
                layer_id,
                new_id,
                output,
            } => self.merge_down(&path, &layer_id, &new_id, &output),
            Operation::MergeSelected {
                path,
                layer_ids,
                new_id,
                output,
            } => self.merge_selected(&path, &layer_ids, &new_id, &output),
            Operation::Flatten {
                path,
                new_id,
                output,
            } => self.flatten(&path, &new_id, &output),
            Operation::RasterizeLayer {
                path,
                layer_id,
                output,
            } => self.rasterize_layer(&path, &layer_id, &output),
            Operation::ApplyBasicAdjustment {
                path,
                layer_id,
                output,
            } => self.apply_basic_adjustment(&path, &layer_id, &output),
            Operation::ApplyCrop {
                path,
                x,
                y,
                width,
                height,
                output,
            } => self.apply_crop(&path, x, y, width, height, &output),
            Operation::DuplicateLayers {
                path,
                layer_ids,
                new_layer_ids,
                output,
            } => self.duplicate_layers(&path, &layer_ids, &new_layer_ids, &output),
            Operation::DeleteLayers {
                path,
                layer_ids,
                output,
            } => self.delete_layers(&path, &layer_ids, &output),
            Operation::InvertSelection { path, output } => self.invert_selection(&path, &output),
        }
    }
}
