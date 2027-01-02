//! The brush engine under a gesture: the Shift axis lock, beginning and
//! committing a stroke, and the preview patches that ride on top of it.

use super::*;
use crate::app::heavy_ops;
use crate::app::transform_geometry::{
    document_to_layer_local, is_identity_transform, layer_local_to_document,
};
use crate::display::gpu_viewport::GpuDocumentFrame;
use photrez_core::document::content::Transform2D;
use photrez_core::raster::state_node::StateNode;
use std::sync::Arc;

/// Where the previous brush stroke ended, so a Shift-click can continue it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrushAnchor {
    pub doc_id: String,
    pub layer_id: String,
    pub tool: ToolId,
    pub point: (f64, f64),
}

fn adjustment_key(
    adjustment: &photrez_core::document::content::BasicAdjustment,
) -> (i32, i32, i32) {
    (
        (adjustment.brightness.clamp(-100.0, 100.0) * 100.0).round() as i32,
        (adjustment.contrast.clamp(-100.0, 100.0) * 100.0).round() as i32,
        (adjustment.saturation.clamp(-100.0, 100.0) * 100.0).round() as i32,
    )
}

fn apply_adjustment_rgb_unclipped(
    red: f64,
    green: f64,
    blue: f64,
    adjustment: &photrez_core::document::content::BasicAdjustment,
) -> [f64; 3] {
    let contrast = adjustment.contrast.clamp(-100.0, 100.0);
    let brightness = adjustment.brightness.clamp(-100.0, 100.0);
    let saturation = adjustment.saturation.clamp(-100.0, 100.0);
    let contrast_factor = (259.0 * (contrast + 255.0)) / (255.0 * (259.0 - contrast));
    let mut r = contrast_factor * (red - 0.5) + 0.5;
    let mut g = contrast_factor * (green - 0.5) + 0.5;
    let mut b = contrast_factor * (blue - 0.5) + 0.5;
    let t = brightness / 100.0;
    if t >= 0.0 {
        r += (1.0 - r) * t * 0.5;
        g += (1.0 - g) * t * 0.5;
        b += (1.0 - b) * t * 0.5;
    } else {
        let factor = -t;
        r -= r * factor * 0.5;
        g -= g * factor * 0.5;
        b -= b * factor * 0.5;
    }
    let luminance = r * 0.2126 + g * 0.7152 + b * 0.0722;
    let sat_factor = 1.0 + saturation / 100.0;
    [
        luminance + (r - luminance) * sat_factor,
        luminance + (g - luminance) * sat_factor,
        luminance + (b - luminance) * sat_factor,
    ]
}

fn solve_3x3(mut matrix: [[f64; 4]; 3]) -> [f64; 3] {
    for col in 0..3 {
        let mut pivot = col;
        for row in (col + 1)..3 {
            if matrix[row][col].abs() > matrix[pivot][col].abs() {
                pivot = row;
            }
        }
        matrix.swap(col, pivot);
        let divisor = if matrix[col][col].abs() < 1e-12 {
            1e-9
        } else {
            matrix[col][col]
        };
        for cell in &mut matrix[col][col..4] {
            *cell /= divisor;
        }
        for row in 0..3 {
            if row == col {
                continue;
            }
            let factor = matrix[row][col];
            for k in col..4 {
                matrix[row][k] -= factor * matrix[col][k];
            }
        }
    }
    [matrix[0][3], matrix[1][3], matrix[2][3]]
}

/// Invert a layer's basic adjustment analytically (unclipped affine solve) for WYSIWYG painting.
pub(crate) fn inverse_basic_adjustment_color(
    color: [u8; 4],
    adjustment: &photrez_core::document::content::BasicAdjustment,
) -> [u8; 4] {
    if adjustment.brightness == 0.0 && adjustment.contrast == 0.0 && adjustment.saturation == 0.0 {
        return color;
    }
    let target = [
        f64::from(color[0]) / 255.0,
        f64::from(color[1]) / 255.0,
        f64::from(color[2]) / 255.0,
    ];
    let sat_factor = 1.0 + adjustment.saturation.clamp(-100.0, 100.0) / 100.0;
    let solved = if sat_factor.abs() < 1e-6 {
        // Grayscale saturation collapses chroma; invert contrast and brightness on luminance.
        let zero = apply_adjustment_rgb_unclipped(0.0, 0.0, 0.0, adjustment)[0];
        let one = apply_adjustment_rgb_unclipped(1.0, 1.0, 1.0, adjustment)[0];
        let slope = (one - zero).max(1e-9);
        let lum = target[0] * 0.2126 + target[1] * 0.7152 + target[2] * 0.0722;
        let gray = ((lum - zero) / slope).clamp(0.0, 1.0);
        [gray, gray, gray]
    } else {
        let origin = apply_adjustment_rgb_unclipped(0.0, 0.0, 0.0, adjustment);
        let col0 = apply_adjustment_rgb_unclipped(1.0, 0.0, 0.0, adjustment);
        let col1 = apply_adjustment_rgb_unclipped(0.0, 1.0, 0.0, adjustment);
        let col2 = apply_adjustment_rgb_unclipped(0.0, 0.0, 1.0, adjustment);
        let aug = [
            [
                col0[0] - origin[0],
                col1[0] - origin[0],
                col2[0] - origin[0],
                target[0] - origin[0],
            ],
            [
                col0[1] - origin[1],
                col1[1] - origin[1],
                col2[1] - origin[1],
                target[1] - origin[1],
            ],
            [
                col0[2] - origin[2],
                col1[2] - origin[2],
                col2[2] - origin[2],
                target[2] - origin[2],
            ],
        ];
        solve_3x3(aug)
    };
    [
        (solved[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (solved[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (solved[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        color[3],
    ]
}

impl App {
    pub(crate) fn clear_brush_anchor(&mut self) {
        self.brush_anchor = None;
    }

    /// Shift rule for the brush: once the pointer has moved 5 screen px,
    /// lock the stroke to the dominant document axis from the start point.
    pub(super) fn brush_axis_point(
        &mut self,
        shift: bool,
        screen: Option<(f32, f32)>,
        x: f64,
        y: f64,
    ) -> (f64, f64) {
        if !shift {
            self.brush_axis_lock = None;
            return (x, y);
        }
        let (Some(start), Some(screen_start)) =
            (self.brush_stroke_start, self.brush_stroke_start_screen)
        else {
            return (x, y);
        };
        if self.brush_axis_lock.is_none()
            && let Some((screen_x, screen_y)) = screen
        {
            let dx = screen_x - screen_start.0;
            let dy = screen_y - screen_start.1;
            if dx.abs() >= 5.0 || dy.abs() >= 5.0 {
                self.brush_axis_lock = Some((x - start.0).abs() > (y - start.1).abs());
            }
        }
        match self.brush_axis_lock {
            Some(true) => (x, start.1),
            Some(false) => (start.0, y),
            None => (x, y),
        }
    }

    /// True when an active brush/eraser stroke targets `layer_id` and its
    /// captured buffer dimensions differ from `width` x `height` (e.g. a
    /// crop fill rebuilt the Background at the final canvas size). The
    /// stroke indexes the target buffer by the captured stride, so it
    /// must be cancelled before it can commit against the new buffer.
    #[cfg(feature = "agent-bridge")]
    pub(crate) fn active_brush_buffer_changed(
        &self,
        layer_id: &str,
        width: f64,
        height: f64,
    ) -> bool {
        self.input.active_brush().is_some_and(|stroke| {
            stroke.target.layer_id == layer_id
                && (f64::from(stroke.target.width) != width
                    || f64::from(stroke.target.height) != height)
        })
    }

    /// Map a document-space point onto the active stroke's layer-local buffer.
    pub(super) fn brush_local_point(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let target = &self.input.active_brush()?.target;
        let point = document_to_layer_local(
            x,
            y,
            &target.transform,
            f64::from(target.width),
            f64::from(target.height),
        );
        Some((point.x, point.y))
    }

    pub(super) fn clear_brush_axis(&mut self) {
        self.brush_axis_lock = None;
        self.brush_stroke_start = None;
        self.brush_stroke_start_screen = None;
    }

    pub(crate) fn begin_brush(
        &mut self,
        x: f64,
        y: f64,
        tool: ToolId,
        shift: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.maybe_prompt_rasterize_for_paint(cx) {
            return false;
        }
        if let Err(error) = self.ensure_canvas_current(cx) {
            self.show_action_error(format!("Brush: {error}"), cx);
            return false;
        }
        let target = match self.active_brush_target(cx) {
            Ok(target) => target,
            Err(error) => {
                self.show_action_error(format!("Brush: {error}"), cx);
                return false;
            }
        };
        let target_epoch = self
            .sessions
            .get(&target.doc_id)
            .and_then(|session| {
                session
                    .loaded_document()
                    .document
                    .get_layer(&target.layer_id)
            })
            .map(|layer| layer.epoch());
        let eraser = tool == ToolId::Eraser;
        let (lock_transparency, basic_adjustment) = self
            .sessions
            .get(&target.doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .and_then(|content| {
                content
                    .layers
                    .iter()
                    .find(|layer| layer.id == target.layer_id)
                    .map(|layer| {
                        (
                            layer.lock_transparency.unwrap_or(false),
                            layer.basic_adjustment.clone(),
                        )
                    })
            })
            .unwrap_or((false, None));
        if eraser && !target.is_background && lock_transparency {
            self.show_action_error("Eraser: transparent pixels are locked".to_string(), cx);
            return false;
        }
        let non_zero_adjustment = basic_adjustment
            .filter(|adj| adj.brightness != 0.0 || adj.contrast != 0.0 || adj.saturation != 0.0);
        if let Some(adj) = non_zero_adjustment.as_ref() {
            let key = adjustment_key(adj);
            let decision_key = (
                target.doc_id.clone(),
                target.layer_id.clone(),
                key.0,
                key.1,
                key.2,
            );
            if !self.paint_as_is_adjustments.contains(&decision_key) {
                #[cfg(feature = "agent-bridge")]
                self.record_displaced_consent(cx);
                self.state.update(cx, |state, _| {
                    state.paint_adjustment_prompt =
                        Some((target.doc_id.clone(), target.layer_id.clone(), key));
                    state.open_dialog(crate::state::DialogId::PaintAdjustmentPrompt);
                });
                cx.notify();
                return false;
            }
        }
        let paint_background = eraser && target.is_background;
        let (size, hardness, raw_color, opacity, flow, smoothing) = {
            let state = self.state.read(cx);
            let settings = if eraser { state.eraser } else { state.brush };
            let color = if paint_background {
                state.bg_color
            } else {
                state.fg_color
            };
            (
                settings.size,
                settings.hardness,
                color,
                settings.opacity,
                settings.flow,
                settings.smoothing,
            )
        };
        let color = if (!eraser || paint_background)
            && let Some(adj) = non_zero_adjustment.as_ref()
        {
            inverse_basic_adjustment_color(raw_color, adj)
        } else {
            raw_color
        };
        let tip = self.brush_tips.get(size, hardness, color);
        self.paint_smoother.set_strength(smoothing);
        self.paint_smoother.reset();
        let alpha = (opacity * flow).clamp(0.0, 1.0);
        let local = document_to_layer_local(
            x,
            y,
            &target.transform,
            f64::from(target.width),
            f64::from(target.height),
        );
        let anchor = self.brush_anchor.as_ref().and_then(|anchor| {
            (shift
                && anchor.doc_id == target.doc_id
                && anchor.layer_id == target.layer_id
                && anchor.tool == tool)
                .then_some(anchor.point)
        });
        let stroke = match anchor {
            Some(anchor) => {
                let local_anchor = document_to_layer_local(
                    anchor.0,
                    anchor.1,
                    &target.transform,
                    f64::from(target.width),
                    f64::from(target.height),
                );
                brush::begin_continuation(
                    target,
                    (local_anchor.x, local_anchor.y),
                    size,
                    eraser && !paint_background,
                    alpha,
                    tip,
                )
            }
            None => brush::begin_stroke(
                target,
                local.x,
                local.y,
                size,
                eraser && !paint_background,
                alpha,
                tip,
            ),
        };
        if !self.input.begin_brush(stroke) {
            self.show_action_error("Brush: a gesture is already active", cx);
            false
        } else {
            // Only a started stroke owns the epoch: a refused press must not
            // overwrite the live stroke's record.
            self.brush_target_epoch = target_epoch;
            match anchor {
                Some(anchor) => {
                    self.brush_stroke_start = Some(anchor);
                    let produced = self.input.update_brush(local.x, local.y);
                    self.stamp_active_brush(produced);
                }
                None => {
                    self.brush_stroke_start = Some((x, y));
                    self.stamp_active_brush(1);
                }
            }
            true
        }
    }

    /// Stamp the newest dabs into the stroke's sparse tile buffer. Stops at
    /// the first missing layer instead of touching a buffer that changed shape.
    pub(super) fn stamp_active_brush(&mut self, new_dabs: usize) {
        if new_dabs == 0 {
            return;
        }
        let Some((doc_id, layer_id)) = self
            .input
            .active_brush()
            .map(|stroke| (stroke.target.doc_id.clone(), stroke.target.layer_id.clone()))
        else {
            return;
        };
        let Some(layer) = self
            .sessions
            .get(&doc_id)
            .and_then(|session| session.loaded_document().document.get_layer(&layer_id))
        else {
            return;
        };
        let Some(stroke) = self.input.active_brush_mut() else {
            return;
        };
        // Another writer changed the layer while the stroke was live: the
        // seeded tiles hold its older pixels, so re-stamp the whole stroke
        // over the current ones before adding the new dabs.
        let layer_changed = self
            .brush_target_epoch
            .is_some_and(|epoch| layer.epoch() != epoch);
        let start = if layer_changed {
            stroke.buffer = photrez_core::raster::brush::stroke_buffer::ActiveStrokeBuffer::new(
                layer.width,
                layer.height,
            );
            self.brush_target_epoch = Some(layer.epoch());
            0
        } else {
            stroke.dabs.len().saturating_sub(new_dabs)
        };
        let brush = stroke.tip.diameter as f64;
        let eraser = stroke.eraser;
        let tip = RasterTip {
            width: stroke.tip.width as usize,
            height: stroke.tip.height as usize,
            data: &stroke.tip.rgba_data_size,
        };
        stroke
            .buffer
            .stamp(layer, &stroke.dabs[start..], brush, eraser, &tip);
        stroke.rasterized = stroke.dabs.len();
    }

    /// Coalesce brush previews to one per frame: the first move of a frame
    /// pushes now so the preview appears on the next render, and later moves
    /// wait for the frame callback.
    pub(super) fn queue_brush_preview(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        if self.brush_preview_frame_pending {
            self.pending_brush_preview = true;
            return;
        }
        self.pending_brush_preview = false;
        self.brush_preview_frame_pending = true;
        let generation = self.brush_preview_frame_generation;
        cx.on_next_frame(window, move |app, _, cx| {
            if app.brush_preview_frame_generation != generation {
                return;
            }
            app.flush_pending_brush_preview(cx);
        });
        if let Err(error) = self.push_brush_preview(cx) {
            eprintln!("photrez: brush preview failed: {error}");
        }
    }

    pub(crate) fn flush_pending_brush_preview(&mut self, cx: &mut Context<Self>) {
        self.brush_preview_frame_pending = false;
        if !self.pending_brush_preview {
            return;
        }
        self.pending_brush_preview = false;
        if let Err(error) = self.push_brush_preview(cx) {
            eprintln!("photrez: brush preview failed: {error}");
        }
    }

    /// Drop the queued preview so a frame callback cannot repaint after commit.
    fn clear_queued_brush_preview(&mut self) {
        self.pending_brush_preview = false;
        self.brush_preview_frame_pending = false;
        self.brush_preview_frame_generation = self.brush_preview_frame_generation.wrapping_add(1);
    }

    pub(super) fn commit_brush(&mut self, cx: &mut Context<Self>) {
        self.clear_brush_axis();
        self.clear_queued_brush_preview();
        self.stroke_preview = None;
        self.alt_sampling = false;
        let pending = self
            .input
            .active_brush()
            .map(|stroke| stroke.dabs.len().saturating_sub(stroke.rasterized))
            .unwrap_or(0);
        self.stamp_active_brush(pending);
        let Some(stroke) = self.input.finish_brush() else {
            return;
        };
        let anchor_point = {
            let point = layer_local_to_document(
                stroke.last.0,
                stroke.last.1,
                &stroke.target.transform,
                f64::from(stroke.target.width),
                f64::from(stroke.target.height),
            );
            (point.x, point.y)
        };
        let crate::input_policy::BrushStroke {
            target,
            dabs,
            tip,
            eraser,
            buffer,
            ..
        } = stroke;
        let BrushTarget {
            doc_id, layer_id, ..
        } = target;
        let raster_tip = RasterTip {
            width: tip.width as usize,
            height: tip.height as usize,
            data: &tip.rgba_data_size,
        };
        // The renderer draws the tip at its raster diameter, not the nominal
        // size: the data carries support padding around the nominal radius.
        let brush = tip.diameter as f64;
        #[cfg(feature = "input-measurement")]
        let mut commit_phases = photrez_core::pixel::CommitPhases::default();
        #[cfg(feature = "input-measurement")]
        {
            // Both phases were spent incrementally during the moves.
            commit_phases.premultiply_us = buffer.premultiply_us();
            commit_phases.raster_us = buffer.raster_us();
        }
        let target_epoch = self.brush_target_epoch.take();
        let (lock_transparency, selection_coverage) = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .map(|content| {
                let layer = content.layers.iter().find(|layer| layer.id == layer_id);
                let lock = layer.is_some_and(|layer| layer.lock_transparency == Some(true));
                let coverage = content.selection.and_then(|selection| {
                    layer.map(|layer| {
                        crate::app::selection::SelectionCoverage::new(
                            &layer.transform,
                            layer.width,
                            layer.height,
                            selection,
                        )
                    })
                });
                (lock, coverage)
            })
            .unwrap_or((false, None));
        let commit_outcome = self
            .sessions
            .get_mut(&doc_id)
            .and_then(|session| {
                let document = &mut session.loaded_document_mut().document;
                let layer = document.get_layer(&layer_id)?;
                // Re-stamp over canonical pixels if another writer mutated the layer mid-stroke.
                let stale = target_epoch.is_some_and(|epoch| layer.epoch() != epoch);
                let (mut patches, _patch_us) = if stale {
                    photrez_core::raster::brush::stroke_buffer::ActiveStrokeBuffer::new(
                        layer.width,
                        layer.height,
                    )
                    .into_patches(layer, &dabs, brush, eraser, &raster_tip)
                } else {
                    buffer.into_patches(layer, &dabs, brush, eraser, &raster_tip)
                };
                if lock_transparency {
                    for patch in &mut patches {
                        preserve_patch_alpha(layer, patch);
                    }
                }
                if let Some(coverage) = selection_coverage.as_ref() {
                    for patch in &mut patches {
                        clip_patch_to_selection(layer, patch, coverage);
                    }
                    if !patches
                        .iter()
                        .any(|patch| patch_differs_from_layer(layer, patch))
                    {
                        return Some(BrushCommitOutcome::NoOp);
                    }
                }
                #[cfg(feature = "input-measurement")]
                {
                    commit_phases.patch_us = _patch_us;
                }
                let _started = std::time::Instant::now();
                let result = document.apply_pixel_patch(&layer_id, patches);
                #[cfg(feature = "input-measurement")]
                if result.is_some() {
                    commit_phases.apply_us =
                        u64::try_from(_started.elapsed().as_micros()).unwrap_or(u64::MAX);
                }
                result.map(|(after, _epoch, _version)| BrushCommitOutcome::Committed {
                    after,
                    #[cfg(feature = "input-measurement")]
                    epoch: _epoch,
                    #[cfg(feature = "input-measurement")]
                    version: _version,
                })
            })
            .unwrap_or(BrushCommitOutcome::Refused);
        #[cfg(feature = "input-measurement")]
        let commit_stamp = match &commit_outcome {
            BrushCommitOutcome::Committed { epoch, version, .. } => {
                Some((std::time::Instant::now(), *epoch, *version))
            }
            BrushCommitOutcome::NoOp | BrushCommitOutcome::Refused => None,
        };
        let committed_ok = matches!(commit_outcome, BrushCommitOutcome::Committed { .. });
        let single_layer = self.can_patch_single_layer(&doc_id);

        self.input.cleanup();
        // The commit replaces the page with exact pixels; a scaled preview from
        // the last move must never survive it, whichever display arm runs.
        let retired_previews = self
            .active_document
            .as_mut()
            .map(|active| active.canvas.discard_preview_patches())
            .unwrap_or_default();
        self.retired_textures.extend(retired_previews);
        match commit_outcome {
            BrushCommitOutcome::Committed { after, .. } => {
                #[cfg(feature = "input-measurement")]
                let mut refresh_succeeded = false;
                if let Err(error) = self.sessions.mark_history_dirty(&doc_id) {
                    self.show_action_error(format!("Brush: dirty state failed: {error:?}"), cx);
                } else {
                    // GPU reads canonical tiles directly; CPU canvas rebuilds only on refusal.
                    let display = if self.gpu_viewport.healthy() {
                        self.refresh_after_edit(cx)
                    } else if single_layer {
                        self.display_after_brush(&doc_id, &after, cx)
                    } else {
                        self.display_after_tile_edit(&doc_id, &layer_id, &after, cx)
                    };
                    match display {
                        Ok(()) => {
                            self.set_status_error(None, cx);
                            #[cfg(feature = "input-measurement")]
                            {
                                refresh_succeeded = true;
                            }
                        }
                        Err(patch_error) => {
                            eprintln!(
                                "photrez: brush display patch failed: {patch_error}; falling back to full refresh"
                            );
                            match self.refresh_after_edit(cx) {
                                Ok(()) => {
                                    self.set_status_error(None, cx);
                                    #[cfg(feature = "input-measurement")]
                                    {
                                        refresh_succeeded = true;
                                    }
                                }
                                Err(full_error) => {
                                    self.show_action_error(
                                        format!("Brush: display refresh failed: {full_error}"),
                                        cx,
                                    );
                                }
                            }
                        }
                    }
                }
                #[cfg(feature = "input-measurement")]
                if let Some((at, epoch, version)) = commit_stamp {
                    let refresh = if refresh_succeeded {
                        crate::app::measurement::RefreshOutcome::Succeeded
                    } else {
                        crate::app::measurement::RefreshOutcome::Failed
                    };
                    if let Some(receipt) = self.measurement.finish_commit(
                        at,
                        &doc_id,
                        &layer_id,
                        epoch,
                        version,
                        refresh,
                        commit_phases,
                    ) {
                        cx.emit(receipt);
                    }
                }
            }
            BrushCommitOutcome::NoOp => {
                #[cfg(feature = "input-measurement")]
                self.measurement.refused_commit();
                self.set_status_error(None, cx);
                cx.notify();
            }
            BrushCommitOutcome::Refused => {
                #[cfg(feature = "input-measurement")]
                self.measurement.refused_commit();
                let _ = self.refresh_after_edit(cx);
                self.show_action_error("Brush: the stroke commit was refused", cx);
            }
        }
        if committed_ok {
            // The label follows the tool, not the stroke's blend mode.
            let label = if self.state.read(cx).active_tool == ToolId::Eraser {
                "Eraser"
            } else {
                "Brush"
            };
            if let Some(session) = self.sessions.get_mut(&doc_id) {
                session
                    .loaded_document_mut()
                    .document
                    .set_history_label(label);
            }
        }
        if committed_ok {
            // The commit added history, whichever display arm ran above.
            let tool = match self.state.read(cx).active_tool {
                ToolId::Eraser => ToolId::Eraser,
                ToolId::Brush => ToolId::Brush,
                _ if eraser => ToolId::Eraser,
                _ => ToolId::Brush,
            };
            self.brush_anchor = Some(BrushAnchor {
                doc_id: doc_id.clone(),
                layer_id: layer_id.clone(),
                tool,
                point: anchor_point,
            });
            self.refresh_layer_thumbs(&doc_id);
            self.enforce_memory_policy();
        }
        self.project_history(cx);
        cx.notify();
    }

    /// Push dirty stroke tiles as whole display tiles, reading their layer-local inverse.
    pub(crate) fn push_brush_preview(&mut self, cx: &mut Context<Self>) -> Result<bool, String> {
        self.push_brush_preview_with_scope(PreviewTileScope::Pending, cx)
    }

    pub(crate) fn refresh_brush_preview_for_selection_change(&mut self, cx: &mut Context<Self>) {
        self.stroke_preview = None;
        if self.input.active_brush().is_none() {
            return;
        }
        if let Some(active) = self.active_document.as_mut() {
            let retired = active.canvas.discard_preview_patches();
            self.retired_textures.extend(retired);
        }
        let _ = self.push_brush_preview_with_scope(PreviewTileScope::AllPopulated, cx);
    }

    fn push_brush_preview_with_scope(
        &mut self,
        scope: PreviewTileScope,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        if self.gpu_viewport.healthy() {
            // The GPU frame carries the live stroke merged over canonical tiles,
            // so no CPU stack composite runs on the UI thread. The pending tile
            // set stays for the frame's merge.
            if let Some(active) = self.active_document.as_mut() {
                let retired = active.canvas.discard_preview_patches();
                self.retired_textures.extend(retired);
            }
            cx.notify();
            return Ok(true);
        }
        let Some((doc_id, tile_size, doc_width, doc_height)) =
            self.active_document.as_ref().map(|document| {
                let (width, height) = document.canvas.dimensions();
                (
                    document.doc_id.clone(),
                    document.canvas.tile_size(),
                    width,
                    height,
                )
            })
        else {
            return Ok(false);
        };
        let scale = self.brush_preview_scale(doc_width, doc_height);
        let scaled = scale < 0.999;
        let (layer_id, dirty) = {
            let Some(stroke) = self.input.active_brush_mut() else {
                return Ok(false);
            };
            if stroke.target.doc_id != doc_id {
                return Err("brush stroke targets a different document".to_string());
            }
            let layer_id = stroke.target.layer_id.clone();
            let (buffer_width, buffer_height) = stroke.buffer.dimensions();
            let stroke_tile = photrez_core::raster::brush::stroke_buffer::STROKE_TILE;
            if scaled || scope == PreviewTileScope::AllPopulated {
                // Re-composite every touched tile when display-scaled or after a mask change.
                stroke.buffer.take_pending_tiles();
                (layer_id, stroke.buffer.populated_tiles())
            } else {
                let dirty: Vec<(u32, u32, u32, u32)> = stroke
                    .buffer
                    .take_pending_tiles()
                    .into_iter()
                    .filter_map(|(tx, ty)| {
                        let x = tx.saturating_mul(stroke_tile);
                        let y = ty.saturating_mul(stroke_tile);
                        let right = x.saturating_add(stroke_tile).min(buffer_width);
                        let bottom = y.saturating_add(stroke_tile).min(buffer_height);
                        (x < right && y < bottom).then_some((x, y, right - x, bottom - y))
                    })
                    .collect();
                (layer_id, dirty)
            }
        };
        let (transform, layer_width, layer_height) = {
            let Some(session) = self.sessions.get(&doc_id) else {
                return Ok(false);
            };
            let view = session.loaded_document().content_snapshot();
            let Some(layer) = view.layers.iter().find(|layer| layer.id == layer_id) else {
                return Ok(false);
            };
            (layer.transform.clone(), layer.width, layer.height)
        };
        let mut display_tiles = std::collections::BTreeSet::new();
        for rect in dirty {
            let bounds = layer_rect_document_bounds(&transform, layer_width, layer_height, rect);
            let (x0, y0, x1, y1) =
                stroke_display_tile_range(bounds, tile_size, doc_width, doc_height);
            for ty in y0..y1 {
                for tx in x0..x1 {
                    display_tiles.insert((tx, ty));
                }
            }
        }
        let mut pushed = false;
        if scaled && let Some(active) = self.active_document.as_mut() {
            // A scaled preview is display-only: each frame replaces the last.
            let retired = active.canvas.discard_preview_patches();
            self.retired_textures.extend(retired);
        }
        for (tx, ty) in display_tiles {
            let x = tx.saturating_mul(tile_size);
            let y = ty.saturating_mul(tile_size);
            if x >= doc_width || y >= doc_height {
                continue;
            }
            let document_region = (
                x,
                y,
                tile_size.min(doc_width - x),
                tile_size.min(doc_height - y),
            );
            let layer_region =
                layer_read_region(&transform, layer_width, layer_height, document_region);
            if layer_region.2 == 0 || layer_region.3 == 0 {
                continue;
            }
            pushed |= self.push_brush_preview_region(
                &doc_id,
                &layer_id,
                document_region,
                layer_region,
                scale,
                cx,
            )?;
        }
        Ok(pushed)
    }

    /// The display scale a live brush preview composites at, never above 1:1.
    fn brush_preview_scale(&self, doc_width: u32, doc_height: u32) -> f64 {
        crate::app::canvas_input::display_scale_unclamped(
            &self.canvas_bounds,
            (doc_width, doc_height),
            self.active_camera(),
        )
        .clamp(0.05, 1.0)
    }

    /// Merge the live stroke into the GPU frame: the viewport then blends it
    /// with the layer's own blend, opacity and transform, the same path as the
    /// commit, instead of compositing the whole stack on the UI thread.
    pub(crate) fn preview_stroke_on_gpu_frame(&mut self, frame: &mut GpuDocumentFrame) {
        let Some(stroke) = self.input.active_brush_mut() else {
            return;
        };
        let doc_id = stroke.target.doc_id.clone();
        let layer_id = stroke.target.layer_id.clone();
        if self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.as_str())
            != Some(doc_id.as_str())
        {
            return;
        }
        let Some(index) = frame.index_of(Some(&layer_id)) else {
            return;
        };
        let Some(layer) = self
            .sessions
            .get(&doc_id)
            .and_then(|session| session.loaded_document().document.get_layer(&layer_id))
        else {
            return;
        };
        let (lock_transparency, selection_coverage, selection_fp) = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .map(|content| {
                let candidate = content
                    .layers
                    .iter()
                    .find(|candidate| candidate.id == layer_id);
                let lock =
                    candidate.is_some_and(|candidate| candidate.lock_transparency == Some(true));
                let coverage = content.selection.and_then(|selection| {
                    candidate.map(|candidate| {
                        crate::app::selection::SelectionCoverage::new(
                            &candidate.transform,
                            candidate.width,
                            candidate.height,
                            selection,
                        )
                    })
                });
                let fp = heavy_ops::selection_fingerprint(content.selection);
                (lock, coverage, fp)
            })
            .unwrap_or((false, None, None));
        let layer_epoch = layer.epoch();
        let rebuild = self.stroke_preview.as_ref().is_none_or(|preview| {
            preview.doc_id != doc_id
                || preview.layer_id != layer_id
                || preview.layer_epoch != layer_epoch
                || preview.selection != selection_fp
        });
        if rebuild {
            self.stroke_preview = Some(heavy_ops::StrokePreviewGrid {
                doc_id: doc_id.clone(),
                layer_id: layer_id.clone(),
                layer_epoch,
                selection: selection_fp,
                grid: layer.grid().clone(),
            });
        }
        let Some(preview) = self.stroke_preview.as_mut() else {
            return;
        };
        // A rebuild re-merges every touched tile; otherwise only the tiles
        // stamped since the last frame, so unchanged blocks keep their upload
        // identity.
        let rects: Vec<(u32, u32, u32, u32)> = if rebuild {
            stroke.buffer.take_pending_tiles();
            stroke.buffer.populated_tiles()
        } else {
            stroke
                .buffer
                .take_pending_tiles()
                .into_iter()
                .filter_map(|key| stroke.buffer.tile_rect(key))
                .collect()
        };
        let tile_size = photrez_core::raster::brush::stroke_buffer::STROKE_TILE;
        let mut min_tile_x = u32::MAX;
        let mut min_tile_y = u32::MAX;
        let mut max_tile_x = 0u32;
        let mut max_tile_y = 0u32;
        for (x, y, w, h) in rects {
            let Some(mut rgba) = stroke.buffer.region_rgba(layer, x, y, w, h) else {
                continue;
            };
            mask_stroke_region(
                layer,
                StrokeRegion {
                    x,
                    y,
                    width: w,
                    height: h,
                },
                &mut rgba,
                lock_transparency,
                selection_coverage.as_ref(),
            );
            preview.grid.write_region(x, y, w, h, &rgba);
            if w > 0 && h > 0 {
                min_tile_x = min_tile_x.min(x / tile_size);
                min_tile_y = min_tile_y.min(y / tile_size);
                max_tile_x = max_tile_x.max((x + w - 1) / tile_size + 1);
                max_tile_y = max_tile_y.max((y + h - 1) / tile_size + 1);
            }
        }
        if min_tile_x < max_tile_x && min_tile_y < max_tile_y {
            preview
                .grid
                .prewarm_mips_region(min_tile_x..max_tile_x, min_tile_y..max_tile_y);
        }
        frame.override_layer_state(
            index,
            Arc::new(StateNode::new(preview.grid.clone(), layer_epoch)),
        );
    }

    fn push_brush_preview_region(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        document_region: (u32, u32, u32, u32),
        layer_region: (u32, u32, u32, u32),
        scale: f64,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        let rgba = {
            let Some(session) = self.sessions.get(doc_id) else {
                return Ok(false);
            };
            let loaded = session.loaded_document();
            let Some(stroke) = self.input.active_brush_mut() else {
                return Ok(false);
            };
            let Some(layer) = loaded.document.get_layer(layer_id) else {
                return Ok(false);
            };
            let content = loaded.content_snapshot();
            let layer_meta = content.layers.iter().find(|layer| layer.id == layer_id);
            let lock_transparency =
                layer_meta.is_some_and(|layer| layer.lock_transparency == Some(true));
            let selection_coverage = content.selection.and_then(|selection| {
                layer_meta.map(|layer| {
                    crate::app::selection::SelectionCoverage::new(
                        &layer.transform,
                        layer.width,
                        layer.height,
                        selection,
                    )
                })
            });
            let Some(mut rgba) = stroke.buffer.region_rgba(
                layer,
                layer_region.0,
                layer_region.1,
                layer_region.2,
                layer_region.3,
            ) else {
                return Ok(false);
            };
            mask_stroke_region(
                layer,
                StrokeRegion {
                    x: layer_region.0,
                    y: layer_region.1,
                    width: layer_region.2,
                    height: layer_region.3,
                },
                &mut rgba,
                lock_transparency,
                selection_coverage.as_ref(),
            );
            rgba
        };
        let (composite, scaled) = {
            let Some(session) = self.sessions.get(doc_id) else {
                return Ok(false);
            };
            let loaded = session.loaded_document();
            let view = loaded.content_snapshot();
            if view.width.fract() != 0.0 || view.height.fract() != 0.0 {
                return Ok(false);
            }
            if scale >= 0.999 {
                let requested = photrez_core::render::compositor::CompositeRegion {
                    x: document_region.0,
                    y: document_region.1,
                    width: document_region.2,
                    height: document_region.3,
                };
                let input = StrokePreviewInput {
                    canonical: &loaded.document,
                    layer_id,
                    region: layer_region,
                    pixels: rgba,
                };
                match photrez_core::render::compositor::composite_view_in_region_with_font_data(
                    view,
                    &input,
                    Some(crate::INTER),
                    requested,
                ) {
                    Ok(composite) => (composite, None),
                    Err(error) => return Err(error.to_string()),
                }
            } else {
                let mut scaled_content = PtzDocumentContent {
                    id: view.id.to_string(),
                    name: view.name.to_string(),
                    width: view.width,
                    height: view.height,
                    layers: view.layers.iter().map(|layer| (**layer).clone()).collect(),
                    selection: view.selection.cloned(),
                };
                let scaled_w = (scaled_content.width * scale).round().max(1.0);
                let scaled_h = (scaled_content.height * scale).round().max(1.0);
                let scale_x = scaled_w / scaled_content.width;
                let scale_y = scaled_h / scaled_content.height;
                scaled_content.width = scaled_w;
                scaled_content.height = scaled_h;
                // The stroke layer stays full-resolution: its region override
                // maps through the scaled transform.
                let ids: Vec<String> = scaled_content
                    .layers
                    .iter()
                    .map(|layer| layer.id.clone())
                    .filter(|id| id != layer_id)
                    .collect();
                let input = Self::owned_composite_input(&loaded.document, &ids);
                let lods = crate::app::canvas_refresh::scale_content_to_display(
                    &mut scaled_content,
                    &input,
                    scale_x,
                    scale_y,
                );
                let lod_input = crate::app::canvas_refresh::LodProjectionInput {
                    inner: &input,
                    lods: &lods,
                };
                let input = StrokePreviewInput {
                    canonical: &lod_input,
                    layer_id,
                    region: layer_region,
                    pixels: rgba,
                };
                let requested = photrez_core::render::compositor::CompositeRegion {
                    x: (f64::from(document_region.0) * scale_x)
                        .floor()
                        .clamp(0.0, scaled_content.width - 1.0) as u32,
                    y: (f64::from(document_region.1) * scale_y)
                        .floor()
                        .clamp(0.0, scaled_content.height - 1.0) as u32,
                    width: ((f64::from(document_region.0 + document_region.2) * scale_x)
                        .ceil()
                        .clamp(0.0, scaled_content.width) as u32)
                        .saturating_sub(
                            (f64::from(document_region.0) * scale_x)
                                .floor()
                                .clamp(0.0, scaled_content.width)
                                as u32,
                        )
                        .max(1),
                    height: ((f64::from(document_region.1 + document_region.3) * scale_y)
                        .ceil()
                        .clamp(0.0, scaled_content.height) as u32)
                        .saturating_sub(
                            (f64::from(document_region.1) * scale_y)
                                .floor()
                                .clamp(0.0, scaled_content.height)
                                as u32,
                        )
                        .max(1),
                };
                match photrez_core::render::compositor::composite_layers_in_region_with_font_data(
                    &scaled_content,
                    &input,
                    Some(crate::INTER),
                    requested,
                ) {
                    Ok(composite) => (composite, Some((scale_x, scale_y))),
                    Err(error) => return Err(error.to_string()),
                }
            }
        };
        let active = self
            .active_document
            .as_mut()
            .ok_or_else(|| "no active document".to_string())?;
        if active.doc_id != doc_id {
            return Err("active document changed during the brush preview".to_string());
        }
        if let Some((scale_x, scale_y)) = scaled {
            // Map the rounded scaled bounds back to document space so every
            // patch shares one global mapping and adjacent tiles cannot seam.
            let (doc_width, doc_height) = active.canvas.dimensions();
            let left = (f64::from(composite.region.x) / scale_x).floor().max(0.0);
            let top = (f64::from(composite.region.y) / scale_y).floor().max(0.0);
            let right = (f64::from(composite.region.x + composite.region.width) / scale_x)
                .ceil()
                .min(f64::from(doc_width));
            let bottom = (f64::from(composite.region.y + composite.region.height) / scale_y)
                .ceil()
                .min(f64::from(doc_height));
            if right <= left || bottom <= top {
                return Ok(false);
            }
            active
                .canvas
                .push_replacing_scaled_patch(
                    left as u32,
                    top as u32,
                    (right - left) as u32,
                    (bottom - top) as u32,
                    composite.region.width,
                    composite.region.height,
                    &composite.pixels,
                )
                .map_err(|error| format!("brush preview patch: {error:?}"))?;
        } else {
            let retired = active
                .canvas
                .upsert_preview_patch(
                    composite.region.x,
                    composite.region.y,
                    composite.region.width,
                    composite.region.height,
                    &composite.pixels,
                )
                .map_err(|error| format!("brush preview patch: {error:?}"))?;
            self.retired_textures.extend(retired);
        }
        #[cfg(test)]
        self.preview_pushes.set(self.preview_pushes.get() + 1);
        #[cfg(feature = "input-measurement")]
        self.measurement.accepted_preview(std::time::Instant::now());
        cx.notify();
        Ok(true)
    }

    pub(crate) fn can_patch_single_layer(&self, doc_id: &str) -> bool {
        let Some(session) = self.sessions.get(doc_id) else {
            return false;
        };
        let content = session.loaded_document().content_snapshot();
        // The fast path pushes layer-local patches onto a document-space canvas.
        content.layers.len() == 1
            && content.layers.first().is_some_and(|layer| {
                matches!(layer.layer_type, LayerType::Raster)
                    && is_identity_transform(&layer.transform)
                    && layer.basic_adjustment.as_ref().is_none_or(|adj| {
                        adj.brightness == 0.0 && adj.contrast == 0.0 && adj.saturation == 0.0
                    })
            })
    }

    pub(super) fn display_after_brush(
        &mut self,
        doc_id: &str,
        patches: &[TilePatch],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.as_str())
            != Some(doc_id)
        {
            return Err("active document changed during the brush commit".to_string());
        }
        let retired = {
            let active = self
                .active_document
                .as_mut()
                .ok_or_else(|| "no active document".to_string())?;
            let mut retired = active.canvas.discard_preview_patches();
            for patch in patches {
                let x = u32::try_from(patch.x).map_err(|_| "negative brush patch x".to_string())?;
                let y = u32::try_from(patch.y).map_err(|_| "negative brush patch y".to_string())?;
                let width =
                    u32::try_from(patch.w).map_err(|_| "brush patch width overflow".to_string())?;
                let height = u32::try_from(patch.h)
                    .map_err(|_| "brush patch height overflow".to_string())?;
                active
                    .canvas
                    .push_patch(x, y, width, height, &patch.data)
                    .map_err(|error| format!("brush canvas patch: {error:?}"))?;
            }
            retired.extend(
                active
                    .canvas
                    .commit_patches()
                    .map_err(|error| format!("brush canvas patch commit: {error:?}"))?,
            );
            retired
        };
        self.retired_textures.extend(retired);
        cx.notify();
        Ok(())
    }
}

/// The bounding box of a rectangle's four corners after `map`.
fn mapped_rect_bounds(
    rect: (u32, u32, u32, u32),
    mut map: impl FnMut(f64, f64) -> (f64, f64),
) -> (f64, f64, f64, f64) {
    let (x, y, width, height) = rect;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (corner_x, corner_y) in [
        (f64::from(x), f64::from(y)),
        (f64::from(x) + f64::from(width), f64::from(y)),
        (f64::from(x), f64::from(y) + f64::from(height)),
        (
            f64::from(x) + f64::from(width),
            f64::from(y) + f64::from(height),
        ),
    ] {
        let (mapped_x, mapped_y) = map(corner_x, corner_y);
        min_x = min_x.min(mapped_x);
        min_y = min_y.min(mapped_y);
        max_x = max_x.max(mapped_x);
        max_y = max_y.max(mapped_y);
    }
    (min_x, min_y, max_x, max_y)
}

/// Document-space bounds of one layer-local rectangle.
fn layer_rect_document_bounds(
    transform: &Transform2D,
    layer_width: f64,
    layer_height: f64,
    rect: (u32, u32, u32, u32),
) -> (f64, f64, f64, f64) {
    mapped_rect_bounds(rect, |x, y| {
        let point = layer_local_to_document(x, y, transform, layer_width, layer_height);
        (point.x, point.y)
    })
}

/// Display tiles a dirty layer rect touches, including one pixel of bilinear halo.
fn stroke_display_tile_range(
    bounds: (f64, f64, f64, f64),
    tile: u32,
    doc_width: u32,
    doc_height: u32,
) -> (u32, u32, u32, u32) {
    display_tile_range(
        (
            bounds.0 - 1.0,
            bounds.1 - 1.0,
            bounds.2 + 1.0,
            bounds.3 + 1.0,
        ),
        tile,
        doc_width,
        doc_height,
    )
}

/// Display-tile index ranges (x0, y0, x1, y1 exclusive) covering document bounds.
fn display_tile_range(
    bounds: (f64, f64, f64, f64),
    tile: u32,
    doc_width: u32,
    doc_height: u32,
) -> (u32, u32, u32, u32) {
    if tile == 0 || doc_width == 0 || doc_height == 0 {
        return (0, 0, 0, 0);
    }
    let tiles_x = doc_width.div_ceil(tile);
    let tiles_y = doc_height.div_ceil(tile);
    let tile = f64::from(tile);
    let x0 = (bounds.0 / tile).floor().max(0.0) as u32;
    let y0 = (bounds.1 / tile).floor().max(0.0) as u32;
    let x1 = ((bounds.2 / tile).ceil().max(0.0) as u32).min(tiles_x);
    let y1 = ((bounds.3 / tile).ceil().max(0.0) as u32).min(tiles_y);
    (x0.min(x1), y0.min(y1), x1, y1)
}

/// The layer-local rectangle that must be read to cover one document rectangle.
fn layer_read_region(
    transform: &Transform2D,
    layer_width: f64,
    layer_height: f64,
    region: (u32, u32, u32, u32),
) -> (u32, u32, u32, u32) {
    // Identity regions read exactly themselves, keeping previews byte-identical.
    let margin = if is_identity_transform(transform) {
        0.0
    } else {
        1.0
    };
    let (min_u, min_v, max_u, max_v) = mapped_rect_bounds(region, |x, y| {
        let point = document_to_layer_local(x, y, transform, layer_width, layer_height);
        (point.x, point.y)
    });
    let read_x0 = (min_u.floor() - margin).clamp(0.0, layer_width);
    let read_y0 = (min_v.floor() - margin).clamp(0.0, layer_height);
    let read_x1 = (max_u.ceil() + margin).clamp(0.0, layer_width);
    let read_y1 = (max_v.ceil() + margin).clamp(0.0, layer_height);
    if read_x1 <= read_x0 || read_y1 <= read_y0 {
        return (0, 0, 0, 0);
    }
    (
        read_x0 as u32,
        read_y0 as u32,
        (read_x1 - read_x0) as u32,
        (read_y1 - read_y0) as u32,
    )
}

/// Canonical layers plus one live stroke region, so a preview composites with
/// every layer under the same blend, opacity and eraser rules as the commit.
struct StrokePreviewInput<'a> {
    canonical: &'a dyn photrez_core::render::RenderInput,
    layer_id: &'a str,
    region: (u32, u32, u32, u32),
    pixels: Vec<u8>,
}

impl photrez_core::render::RenderInput for StrokePreviewInput<'_> {
    fn layer_pixels(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerPixels<'_>> {
        self.canonical.layer_pixels(layer_id)
    }

    fn layer_tiles(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerTiles<'_>> {
        self.canonical.layer_tiles(layer_id)
    }

    fn layer_mask(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerMask<'_>> {
        self.canonical.layer_mask(layer_id)
    }

    fn layer_region(
        &self,
        layer_id: &str,
        _x: u32,
        _y: u32,
        _width: u32,
        _height: u32,
    ) -> Option<photrez_core::render::RenderLayerRegion<'_>> {
        // The region is layer-local; only one layer is overridden per composite.
        (layer_id == self.layer_id).then_some(photrez_core::render::RenderLayerRegion {
            x: self.region.0,
            y: self.region.1,
            width: self.region.2,
            height: self.region.3,
            pixels: &self.pixels,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewTileScope {
    Pending,
    AllPopulated,
}

enum BrushCommitOutcome {
    Committed {
        after: Vec<photrez_core::raster::tile::TilePatch>,
        #[cfg(feature = "input-measurement")]
        epoch: u64,
        #[cfg(feature = "input-measurement")]
        version: u64,
    },
    NoOp,
    Refused,
}

struct StrokeRegion {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

fn mask_stroke_region(
    layer: &photrez_core::raster::layer::PixelLayer,
    region: StrokeRegion,
    rgba: &mut [u8],
    lock_transparency: bool,
    selection_coverage: Option<&crate::app::selection::SelectionCoverage>,
) {
    if !lock_transparency && selection_coverage.is_none() {
        return;
    }
    let row_bytes = region.width as usize * 4;
    let mut canonical = vec![0u8; rgba.len()];
    for row in 0..region.height {
        layer.read_row_into(
            region.x,
            region.y + row,
            region.width,
            &mut canonical[row as usize * row_bytes..][..row_bytes],
        );
    }
    if lock_transparency {
        super::tool_applies::preserve_locked_alpha(&canonical, rgba);
    }
    if let Some(coverage) = selection_coverage {
        for row in 0..region.height {
            let py = (region.y + row) as i32;
            let row_offset = row as usize * row_bytes;
            for col in 0..region.width {
                if !coverage.covers((region.x + col) as i32, py) {
                    let at = row_offset + col as usize * 4;
                    rgba[at..at + 4].copy_from_slice(&canonical[at..at + 4]);
                }
            }
        }
    }
}

fn clip_patch_to_selection(
    layer: &photrez_core::raster::layer::PixelLayer,
    patch: &mut photrez_core::raster::tile::TilePatch,
    coverage: &crate::app::selection::SelectionCoverage,
) {
    let row_bytes = patch.w * 4;
    let mut canonical_row = vec![0u8; row_bytes];
    for row in 0..patch.h {
        let py = patch.y as u32 + row as u32;
        layer.read_row_into(patch.x as u32, py, patch.w as u32, &mut canonical_row);
        let row_offset = row * row_bytes;
        for col in 0..patch.w {
            if !coverage.covers(patch.x as i32 + col as i32, py as i32) {
                let src = col * 4;
                let dst = row_offset + src;
                patch.data[dst..dst + 4].copy_from_slice(&canonical_row[src..src + 4]);
            }
        }
    }
}

fn patch_differs_from_layer(
    layer: &photrez_core::raster::layer::PixelLayer,
    patch: &photrez_core::raster::tile::TilePatch,
) -> bool {
    let row_bytes = patch.w * 4;
    let mut canonical_row = vec![0u8; row_bytes];
    for row in 0..patch.h {
        let py = patch.y as u32 + row as u32;
        layer.read_row_into(patch.x as u32, py, patch.w as u32, &mut canonical_row);
        let row_offset = row * row_bytes;
        if patch.data[row_offset..row_offset + row_bytes] != canonical_row {
            return true;
        }
    }
    false
}

/// Keep every patched pixel's canonical alpha while RGB blends.
fn preserve_patch_alpha(
    layer: &photrez_core::raster::layer::PixelLayer,
    patch: &mut photrez_core::raster::tile::TilePatch,
) {
    for row in 0..patch.h {
        for col in 0..patch.w {
            let original = layer.pixel_at(patch.x as u32 + col as u32, patch.y as u32 + row as u32);
            let at = (row * patch.w + col) * 4;
            let dst = &mut patch.data[at..at + 4];
            if original[3] == 0 {
                dst.fill(0);
            } else {
                dst[3] = original[3];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{display_tile_range, layer_read_region, stroke_display_tile_range};
    use photrez_core::document::content::Transform2D;

    fn identity() -> Transform2D {
        Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        }
    }

    #[test]
    fn document_bounds_expand_to_whole_display_tiles_with_edge_clipping() {
        assert_eq!(
            display_tile_range((100.0, 50.0, 356.0, 306.0), 512, 4096, 1024),
            (0, 0, 1, 1)
        );
        assert_eq!(
            display_tile_range((500.0, 0.0, 1100.0, 10.0), 512, 4096, 1024),
            (0, 0, 3, 1)
        );
        assert_eq!(
            display_tile_range((-100.0, -100.0, 10.0, 10.0), 512, 4096, 1024),
            (0, 0, 1, 1)
        );
        assert_eq!(
            display_tile_range((4000.0, 1000.0, 9000.0, 9000.0), 512, 4096, 1024),
            (7, 1, 8, 2),
            "the document clips the last partial tile"
        );
        assert_eq!(
            stroke_display_tile_range((0.0, 0.0, 512.0, 512.0), 512, 4096, 1024),
            (0, 0, 2, 2),
            "the bilinear halo includes the tile a boundary pixel samples"
        );
    }

    #[test]
    fn an_identity_layer_reads_the_requested_region_exactly() {
        assert_eq!(
            layer_read_region(&identity(), 4096.0, 1024.0, (512, 0, 512, 512)),
            (512, 0, 512, 512)
        );
    }

    #[test]
    fn a_translated_layer_reads_the_inverse_region_with_a_sample_margin() {
        let translated = Transform2D {
            x: 100.0,
            y: 50.0,
            ..identity()
        };
        let (x, y, width, height) =
            layer_read_region(&translated, 4096.0, 1024.0, (200, 100, 512, 512));
        assert_eq!((x, y), (99, 49), "one pixel of margin around the inverse");
        assert_eq!((width, height), (514, 514));
    }
}
