//! The brush engine under a gesture: the Shift axis lock, beginning and
//! committing a stroke, and the preview patches that ride on top of it.

use super::*;
use crate::app::transform_geometry::{
    document_to_layer_local, is_identity_transform, layer_local_to_document,
};
use photrez_core::document::content::Transform2D;

impl App {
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

    pub(super) fn begin_brush(
        &mut self,
        x: f64,
        y: f64,
        eraser: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Err(error) = self.ensure_canvas_current(cx) {
            self.set_status_error(Some(format!("Brush: {error}")), cx);
            return false;
        }
        let target = match self.active_brush_target(cx) {
            Ok(target) => target,
            Err(error) => {
                self.set_status_error(Some(format!("Brush: {error}")), cx);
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
        let paint_background = eraser && target.is_background;
        let (size, hardness, color, opacity, flow, smoothing) = {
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
        let stroke = brush::begin_stroke(
            target,
            local.x,
            local.y,
            size,
            eraser && !paint_background,
            alpha,
            tip,
        );
        if !self.input.begin_brush(stroke) {
            self.set_status_error(Some("Brush: a gesture is already active".into()), cx);
            false
        } else {
            // Only a started stroke owns the epoch: a refused press must not
            // overwrite the live stroke's record.
            self.brush_target_epoch = target_epoch;
            self.stamp_active_brush(1);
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
        let committed = self.sessions.get_mut(&doc_id).and_then(|session| {
            let document = &mut session.loaded_document_mut().document;
            let layer = document.get_layer(&layer_id)?;
            // Another writer (a bridge fill, an adjustment bake) may have changed
            // the layer while the stroke was live; the seeded tiles would then
            // overwrite its pixels outside the dab.
            let stale = target_epoch.is_some_and(|epoch| layer.epoch() != epoch);
            let (patches, _patch_us) = if stale {
                photrez_core::raster::brush::stroke_buffer::ActiveStrokeBuffer::new(
                    layer.width,
                    layer.height,
                )
                .into_patches(layer, &dabs, brush, eraser, &raster_tip)
            } else {
                buffer.into_patches(layer, &dabs, brush, eraser, &raster_tip)
            };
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
            result
        });
        #[cfg(feature = "input-measurement")]
        let commit_stamp = committed
            .as_ref()
            .map(|(_, epoch, version)| (std::time::Instant::now(), *epoch, *version));
        let after = committed.map(|(after, _, _)| after);
        let committed_ok = after.is_some();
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
        if let Some(after) = after {
            #[cfg(feature = "input-measurement")]
            let mut refresh_succeeded = false;
            if let Err(error) = self.sessions.mark_history_dirty(&doc_id) {
                self.set_status_error(Some(format!("Brush: dirty state failed: {error:?}")), cx);
            } else {
                // A healthy GPU viewport reads canonical tiles, so the CPU
                // canvas stays stale and is rebuilt only on a refusal.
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
                                self.set_status_error(
                                    Some(format!("Brush: display refresh failed: {full_error}")),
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
        } else {
            #[cfg(feature = "input-measurement")]
            self.measurement.refused_commit();
            let _ = self.refresh_after_edit(cx);
            self.set_status_error(Some("Brush: the stroke commit was refused".into()), cx);
        }
        if committed_ok && let Some(session) = self.sessions.get_mut(&doc_id) {
            session
                .loaded_document_mut()
                .document
                .set_history_label(if eraser { "Eraser" } else { "Brush" });
        }
        if committed_ok {
            // The commit added history, whichever display arm ran above.
            self.refresh_layer_thumbs(&doc_id);
            self.enforce_memory_policy();
        }
        self.project_history(cx);
        cx.notify();
    }

    /// Push every display tile the stroke dirtied since the last preview.
    /// Working per display tile keeps the region input, the composite output,
    /// and the upload bounded even when a sparse diagonal spans the page.
    pub(super) fn push_brush_preview(&mut self, cx: &mut Context<Self>) -> Result<bool, String> {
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
        let (layer_id, regions) = {
            let Some(stroke) = self.input.active_brush_mut() else {
                return Ok(false);
            };
            if stroke.target.doc_id != doc_id {
                return Err("brush stroke targets a different document".to_string());
            }
            let layer_id = stroke.target.layer_id.clone();
            let (buffer_width, buffer_height) = stroke.buffer.dimensions();
            let mut tiles = std::collections::BTreeSet::new();
            for (tx, ty) in stroke.buffer.take_pending_tiles() {
                let x = tx.saturating_mul(photrez_core::raster::brush::stroke_buffer::STROKE_TILE);
                let y = ty.saturating_mul(photrez_core::raster::brush::stroke_buffer::STROKE_TILE);
                tiles.insert((x / tile_size, y / tile_size));
            }
            let stroke_tile = photrez_core::raster::brush::stroke_buffer::STROKE_TILE;
            let regions: Vec<(u32, u32, u32, u32)> = tiles
                .into_iter()
                .filter_map(|(tx, ty)| {
                    let (x, y, width, height) = align_preview_region(
                        tx.saturating_mul(tile_size),
                        ty.saturating_mul(tile_size),
                        stroke_tile,
                        stroke_tile,
                        tile_size,
                        buffer_width,
                        buffer_height,
                        doc_width,
                        doc_height,
                    );
                    (width > 0 && height > 0).then_some((x, y, width, height))
                })
                .collect();
            (layer_id, regions)
        };
        let mut pushed = false;
        for region in regions {
            pushed |= self.push_brush_preview_region(&doc_id, &layer_id, region, cx)?;
        }
        Ok(pushed)
    }

    fn push_brush_preview_region(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        region: (u32, u32, u32, u32),
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        let (doc_width, doc_height) = self
            .active_document
            .as_ref()
            .map(|document| document.canvas.dimensions())
            .ok_or_else(|| "no active document".to_string())?;
        let regions = {
            let Some(session) = self.sessions.get(doc_id) else {
                return Ok(false);
            };
            let loaded = session.loaded_document();
            let view = loaded.content_snapshot();
            let Some(layer) = view.layers.iter().find(|layer| layer.id == layer_id) else {
                return Ok(false);
            };
            let Some(regions) = preview_regions(
                &layer.transform,
                layer.width,
                layer.height,
                region,
                doc_width,
                doc_height,
            ) else {
                return Ok(false);
            };
            regions
        };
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
            let Some(rgba) = stroke.buffer.region_rgba(
                layer,
                regions.layer.0,
                regions.layer.1,
                regions.layer.2,
                regions.layer.3,
            ) else {
                return Ok(false);
            };
            rgba
        };
        let composite = {
            let Some(session) = self.sessions.get(doc_id) else {
                return Ok(false);
            };
            let loaded = session.loaded_document();
            let view = loaded.content_snapshot();
            if view.width.fract() != 0.0 || view.height.fract() != 0.0 {
                return Ok(false);
            }
            let requested = photrez_core::render::compositor::CompositeRegion {
                x: regions.document.0,
                y: regions.document.1,
                width: regions.document.2,
                height: regions.document.3,
            };
            let input = StrokePreviewInput {
                canonical: &loaded.document,
                layer_id,
                region: regions.layer,
                pixels: rgba,
            };
            match photrez_core::render::compositor::composite_view_in_region_with_font_data(
                view,
                &input,
                Some(crate::INTER),
                requested,
            ) {
                Ok(composite) => composite,
                Err(error) => return Err(error.to_string()),
            }
        };
        let active = self
            .active_document
            .as_mut()
            .ok_or_else(|| "no active document".to_string())?;
        if active.doc_id != doc_id {
            return Err("active document changed during the brush preview".to_string());
        }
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
        content.layers.len() == 1
            && matches!(
                content.layers.first().map(|layer| &layer.layer_type),
                Some(LayerType::Raster)
            )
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

/// One live preview: the document rect to composite and the layer-local rect to read.
struct PreviewRegions {
    document: (u32, u32, u32, u32),
    layer: (u32, u32, u32, u32),
}

fn preview_regions(
    transform: &Transform2D,
    layer_width: f64,
    layer_height: f64,
    region: (u32, u32, u32, u32),
    doc_width: u32,
    doc_height: u32,
) -> Option<PreviewRegions> {
    let (x, y, width, height) = region;
    if width == 0 || height == 0 || layer_width <= 0.0 || layer_height <= 0.0 {
        return None;
    }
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
        let point =
            layer_local_to_document(corner_x, corner_y, transform, layer_width, layer_height);
        min_x = min_x.min(point.x);
        min_y = min_y.min(point.y);
        max_x = max_x.max(point.x);
        max_y = max_y.max(point.y);
    }
    let requested_x0 = min_x.floor().max(0.0);
    let requested_y0 = min_y.floor().max(0.0);
    let requested_x1 = max_x.ceil().min(f64::from(doc_width));
    let requested_y1 = max_y.ceil().min(f64::from(doc_height));
    if requested_x1 <= requested_x0 || requested_y1 <= requested_y0 {
        return None;
    }
    let requested = (
        requested_x0 as u32,
        requested_y0 as u32,
        (requested_x1 - requested_x0) as u32,
        (requested_y1 - requested_y0) as u32,
    );
    // Identity regions read exactly themselves, keeping previews byte-identical.
    let margin = if is_identity_transform(transform) {
        0.0
    } else {
        1.0
    };
    let mut min_u = f64::INFINITY;
    let mut min_v = f64::INFINITY;
    let mut max_u = f64::NEG_INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for (corner_x, corner_y) in [
        (requested_x0, requested_y0),
        (requested_x1, requested_y0),
        (requested_x0, requested_y1),
        (requested_x1, requested_y1),
    ] {
        let point =
            document_to_layer_local(corner_x, corner_y, transform, layer_width, layer_height);
        min_u = min_u.min(point.x);
        min_v = min_v.min(point.y);
        max_u = max_u.max(point.x);
        max_v = max_v.max(point.y);
    }
    let read_x0 = (min_u.floor() - margin).clamp(0.0, layer_width);
    let read_y0 = (min_v.floor() - margin).clamp(0.0, layer_height);
    let read_x1 = (max_u.ceil() + margin).clamp(0.0, layer_width);
    let read_y1 = (max_v.ceil() + margin).clamp(0.0, layer_height);
    if read_x1 <= read_x0 || read_y1 <= read_y0 {
        return None;
    }
    let layer = (
        read_x0 as u32,
        read_y0 as u32,
        (read_x1 - read_x0) as u32,
        (read_y1 - read_y0) as u32,
    );
    Some(PreviewRegions {
        document: requested,
        layer,
    })
}

/// Grow a stroke-tile dirty rectangle to whole display tiles, clipped to the
/// layer buffer and the document, so a preview upsert replaces whole tiles and
/// the compositor sees the same clipped region it hands to the layer override.
#[allow(clippy::too_many_arguments)] // the rect, the tile edge and both clipping bounds
fn align_preview_region(
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    tile: u32,
    buffer_width: u32,
    buffer_height: u32,
    doc_width: u32,
    doc_height: u32,
) -> (u32, u32, u32, u32) {
    if tile == 0 || width == 0 || height == 0 {
        return (x, y, width, height);
    }
    let limit_width = buffer_width.min(doc_width);
    let limit_height = buffer_height.min(doc_height);
    let x0 = (x / tile) * tile;
    let y0 = (y / tile) * tile;
    let x1 = x
        .saturating_add(width)
        .div_ceil(tile)
        .saturating_mul(tile)
        .min(limit_width.max(x0));
    let y1 = y
        .saturating_add(height)
        .div_ceil(tile)
        .saturating_mul(tile)
        .min(limit_height.max(y0));
    (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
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

#[cfg(test)]
mod tests {
    use super::align_preview_region;

    #[test]
    fn a_dirty_rect_grows_to_whole_display_tiles() {
        assert_eq!(
            align_preview_region(256, 0, 256, 256, 512, 4096, 1024, 4096, 1024),
            (0, 0, 512, 512)
        );
        assert_eq!(
            align_preview_region(0, 0, 512, 512, 512, 4096, 1024, 4096, 1024),
            (0, 0, 512, 512),
            "an aligned rect is unchanged"
        );
        assert_eq!(
            align_preview_region(512, 256, 256, 256, 512, 4096, 1024, 4096, 1024),
            (512, 0, 512, 512),
            "a rect crossing a tile edge grows both ways"
        );
    }

    #[test]
    fn an_edge_rect_clips_to_the_buffer_and_the_document() {
        assert_eq!(
            align_preview_region(3840, 768, 256, 256, 512, 4096, 1024, 4096, 1024),
            (3584, 512, 512, 512)
        );
        assert_eq!(
            align_preview_region(3840, 768, 256, 256, 512, 4096, 1024, 4000, 1000),
            (3584, 512, 416, 488),
            "the document clips a larger layer buffer"
        );
        assert_eq!(
            align_preview_region(3840, 768, 256, 256, 512, 3900, 900, 4096, 1024),
            (3584, 512, 316, 388),
            "a layer smaller than the document clips itself"
        );
    }
}
