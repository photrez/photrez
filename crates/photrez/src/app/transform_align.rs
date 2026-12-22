//! Multi-selection layout commands: align and distribute.
//! Each action commits all edits as one `GroupTransformLayers` command.

use gpui_kit::Context;
use photrez_core::document::content::{PtzLayer, Transform2D};
use photrez_core::protocol::Command;

use super::App;
use super::transform_move::LayerBounds;

#[derive(Clone, Copy)]
enum LockAxis {
    Position,
    Rotation,
}

fn layer_answers_edit(layer: &PtzLayer, axis: LockAxis) -> bool {
    !layer.locked
        && layer.is_background != Some(true)
        && match axis {
            LockAxis::Position => layer.lock_position != Some(true),
            LockAxis::Rotation => layer.lock_rotation != Some(true),
        }
}

impl App {
    fn selected_layers_snapshot(&self) -> Result<(String, Vec<PtzLayer>), String> {
        let (doc_id, loaded) = self.active_loaded()?;
        let content = loaded.content_snapshot();
        Ok((doc_id, content.to_ptz_content().layers))
    }

    /// Align to the canvas by mode: 0 left, 1 centre-x, 2 right, 3 top,
    /// 4 centre-y, 5 bottom; locked, position-locked, and background layers stay put.
    pub(crate) fn align_selected_layers(
        &mut self,
        mode: u8,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layers) = self.selected_layers_snapshot()?;
        let (doc_w, doc_h) = self.active_document_size()?;
        let ids = self.selected_core_ids(cx);
        let mut edits = Vec::new();
        for id in ids {
            let Some(layer) = layers.iter().find(|layer| layer.id == id) else {
                continue;
            };
            if !layer_answers_edit(layer, LockAxis::Position) {
                continue;
            }
            // Frame size covers shape rectangles and text ink, not the bitmap size.
            let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(layer);
            let (aabb_x, aabb_y, aabb_w, aabb_h) =
                crate::app::transform_geometry::layer_aabb(&layer.transform, frame_w, frame_h);
            let (mut x, mut y) = (layer.transform.x, layer.transform.y);
            match mode {
                0 => x -= aabb_x,
                1 => x += ((doc_w - aabb_w) / 2.0 - aabb_x).round(),
                2 => x += doc_w - (aabb_x + aabb_w),
                3 => y -= aabb_y,
                4 => y += ((doc_h - aabb_h) / 2.0 - aabb_y).round(),
                5 => y += doc_h - (aabb_y + aabb_h),
                _ => {}
            }
            if x != layer.transform.x || y != layer.transform.y {
                edits.push((layer.id.clone(), x, y, layer.transform.clone()));
            }
        }
        self.apply_transform_edits(&doc_id, edits, cx)
    }

    /// Distribute spacing evenly along one axis; the outermost members stay fixed.
    pub(crate) fn distribute_selected_layers(
        &mut self,
        horizontal: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layers) = self.selected_layers_snapshot()?;
        let mut members: Vec<(String, Transform2D, LayerBounds)> = Vec::new();
        for id in self.selected_core_ids(cx) {
            let Some(layer) = layers.iter().find(|layer| layer.id == id) else {
                continue;
            };
            if !layer_answers_edit(layer, LockAxis::Position) {
                continue;
            }
            let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(layer);
            let aabb =
                crate::app::transform_geometry::layer_aabb(&layer.transform, frame_w, frame_h);
            members.push((layer.id.clone(), layer.transform.clone(), aabb));
        }
        if members.len() < 3 {
            return Ok(());
        }
        members.sort_by(|a, b| {
            if horizontal {
                a.2.0.total_cmp(&b.2.0)
            } else {
                a.2.1.total_cmp(&b.2.1)
            }
        });
        let first = members[0].2;
        let last = members[members.len() - 1].2;
        let total_span = if horizontal {
            last.0 + last.2 - first.0
        } else {
            last.1 + last.3 - first.1
        };
        let total_extent: f64 = members
            .iter()
            .map(|(_, _, aabb)| if horizontal { aabb.2 } else { aabb.3 })
            .sum();
        let gap = (total_span - total_extent) / (members.len() as f64 - 1.0);
        let mut current = if horizontal { first.0 } else { first.1 };
        let mut edits = Vec::new();
        for (id, start, aabb) in members {
            let delta = if horizontal {
                (current - aabb.0).round()
            } else {
                (current - aabb.1).round()
            };
            current += (if horizontal { aabb.2 } else { aabb.3 }) + gap;
            if delta == 0.0 {
                continue;
            }
            let (x, y) = if horizontal {
                (start.x + delta, start.y)
            } else {
                (start.x, start.y + delta)
            };
            edits.push((id, x, y, start));
        }
        self.apply_transform_edits(&doc_id, edits, cx)
    }

    pub(crate) fn selected_core_ids(&self, cx: &Context<Self>) -> Vec<String> {
        let state = self.state.read(cx);
        state
            .layers
            .iter()
            .filter(|row| state.selected_layers.contains(&row.id))
            .filter_map(|row| row.core_id.clone())
            .collect()
    }

    fn apply_transform_edits(
        &mut self,
        doc_id: &str,
        edits: Vec<(String, f64, f64, Transform2D)>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if edits.is_empty() {
            return Ok(());
        }
        let patches: Vec<photrez_core::protocol::TransformLayerEntry> = edits
            .into_iter()
            .map(
                |(id, x, y, start)| photrez_core::protocol::TransformLayerEntry {
                    id,
                    transform: photrez_core::protocol::TransformPatch {
                        x,
                        y,
                        scale_x: start.scale_x,
                        scale_y: start.scale_y,
                        rotation: start.rotation,
                        flip_h: Some(start.flip_h),
                        flip_v: Some(start.flip_v),
                    },
                },
            )
            .collect();
        self.apply_core_command(doc_id, Command::GroupTransformLayers { patches }, true, cx)
    }

    /// Fit to canvas, preserving scale signs; locked, position-locked, and
    /// background layers stay put.
    pub(crate) fn fit_selected_layers_to_canvas(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layers) = self.selected_layers_snapshot()?;
        let (doc_w, doc_h) = self.active_document_size()?;
        let ids = self.selected_core_ids(cx);
        let mut edits = Vec::new();
        for id in ids {
            let Some(layer) = layers.iter().find(|layer| layer.id == id) else {
                continue;
            };
            if !layer_answers_edit(layer, LockAxis::Position) {
                continue;
            }
            let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(layer);
            if frame_w <= 0.0 || frame_h <= 0.0 {
                continue;
            }
            let ratio = (doc_w / frame_w).min(doc_h / frame_h);
            let sign_x = if layer.transform.scale_x < 0.0 {
                -1.0
            } else {
                1.0
            };
            let sign_y = if layer.transform.scale_y < 0.0 {
                -1.0
            } else {
                1.0
            };
            let eff_w = frame_w * ratio;
            let eff_h = frame_h * ratio;
            let x = ((doc_w - eff_w) / 2.0).round();
            let y = ((doc_h - eff_h) / 2.0).round();
            let mut next = layer.transform.clone();
            next.x = x;
            next.y = y;
            next.scale_x = sign_x * ratio;
            next.scale_y = sign_y * ratio;
            edits.push((layer.id.clone(), x, y, next));
        }
        self.apply_transform_edits(&doc_id, edits, cx)
    }

    /// Rotate 90 degrees with drag-style normalization; locked, rotation-locked,
    /// and background layers stay put.
    pub(crate) fn rotate_selected_layers_90(
        &mut self,
        clockwise: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layers) = self.selected_layers_snapshot()?;
        let ids = self.selected_core_ids(cx);
        let mut edits = Vec::new();
        for id in ids {
            let Some(layer) = layers.iter().find(|layer| layer.id == id) else {
                continue;
            };
            if !layer_answers_edit(layer, LockAxis::Rotation) {
                continue;
            }
            let delta = if clockwise { 90.0 } else { -90.0 };
            let mut next = layer.transform.clone();
            next.rotation = crate::app::transform_geometry::normalize_rotation(
                layer.transform.rotation + delta,
            );
            edits.push((layer.id.clone(), next.x, next.y, next));
        }
        self.apply_transform_edits(&doc_id, edits, cx)
    }
}
