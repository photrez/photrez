use gpui_kit::{AppContext, Context, KeyDownEvent, Window};

use crate::state::{SliderTarget, ToolId};

use super::App;
use super::brush_menu::paint_size_to_slider;

/// A value waiting for the next frame: one adjustment channel or one opacity;
/// the slider holds one drag at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PendingSliderUpdate {
    Adjustment { channel: u8, value: f64 },
    Opacity { value: f64 },
}

impl PendingSliderUpdate {
    fn label(self) -> &'static str {
        match self {
            PendingSliderUpdate::Adjustment { .. } => "Adjust",
            PendingSliderUpdate::Opacity { .. } => "Opacity",
        }
    }
}

impl SliderTarget {
    fn adjustment_channel(self) -> u8 {
        match self {
            SliderTarget::AdjustmentContrast => 1,
            SliderTarget::AdjustmentSaturation => 2,
            _ => 0,
        }
    }
}

pub(crate) type PreviewLayers = Vec<(String, u32, u32, std::sync::Arc<Vec<u8>>)>;

pub(super) fn adjustment_channel_mut(
    adjustment: &mut photrez_core::document::content::BasicAdjustment,
    channel: u8,
) -> &mut f64 {
    match channel {
        0 => &mut adjustment.brightness,
        1 => &mut adjustment.contrast,
        _ => &mut adjustment.saturation,
    }
}

pub(crate) type PreviewMasks = Vec<(
    String,
    std::sync::Arc<photrez_core::raster::mask::MaskStateNode>,
)>;

pub(crate) type PreviewSnapshot = (
    String,
    String,
    photrez_core::document::content::PtzDocumentContent,
    PreviewLayers,
    PreviewMasks,
    u32,
    u32,
);

/// Raster-only downscaled stack for a slider drag. `content` carries scaled
/// geometry; `layers` carries `(id, width, height, rgba)` per raster layer.
pub(crate) struct SliderPreview {
    doc_id: String,
    layer_id: String,
    /// Display scale and target-layer epoch the stack was built for; a change
    /// rebuilds the stack while the cache keeps whatever still matches.
    scale: f64,
    epoch: u64,
    doc_width: u32,
    doc_height: u32,
    content: photrez_core::document::content::PtzDocumentContent,
    layers: PreviewLayers,
    masks: PreviewMasks,
}

pub(crate) struct PreviewInput {
    pub(crate) layers: PreviewLayers,
    pub(crate) masks: PreviewMasks,
}

impl photrez_core::render::RenderInput for PreviewInput {
    fn layer_pixels(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerPixels<'_>> {
        let entry = self
            .layers
            .iter()
            .find(|(id, ..)| id.as_str() == layer_id)?;
        Some(photrez_core::render::RenderLayerPixels {
            width: entry.1,
            height: entry.2,
            pixels: entry.3.as_slice(),
        })
    }

    fn layer_mask(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerMask<'_>> {
        let (_, mask) = self.masks.iter().find(|(id, _)| id.as_str() == layer_id)?;
        Some(photrez_core::render::RenderLayerMask { grid: &mask.grid })
    }
}

impl App {
    pub(crate) fn slider_pointer_down_for(
        &mut self,
        target: SliderTarget,
        x: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.ensure_canvas_current(cx) {
            self.show_action_error(format!("Slider: {error}"), cx);
            return;
        }
        if target == SliderTarget::CropStraighten {
            if self.state.read(cx).active_tool != crate::state::ToolId::Crop {
                window.release_pointer();
                return;
            }
            let Ok(doc_id) = self.active_doc_id() else {
                window.release_pointer();
                return;
            };
            self.crop_straighten_document_id = Some(doc_id);
        }
        self.slider_dragging = true;
        self.slider_drag_opacity = matches!(
            target,
            SliderTarget::LayerOpacity | SliderTarget::LayersHeaderOpacity
        );
        self.set_slider_from_x(target, x, window, cx);
    }

    pub(crate) fn slider_pointer_move_for(
        &mut self,
        target: SliderTarget,
        x: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.slider_dragging {
            return;
        }
        if target == SliderTarget::CropStraighten
            && (self.crop_straighten_document_id.as_deref() != self.active_doc_id().ok().as_deref()
                || self.state.read(cx).active_tool != crate::state::ToolId::Crop)
        {
            window.release_pointer();
            self.slider_pointer_up(cx);
            return;
        }
        if !self.state.read(cx).slider_target_allowed(target) {
            window.release_pointer();
            self.slider_pointer_up(cx);
            return;
        }
        self.set_slider_from_x(target, x, window, cx);
    }

    /// Finish an active drag before its track unmounts: no release will arrive.
    pub(crate) fn finish_slider_drag_if_any(&mut self, cx: &mut Context<Self>) {
        if self.slider_dragging {
            self.slider_pointer_up(cx);
        }
    }

    pub(crate) fn slider_pointer_up(&mut self, cx: &mut Context<Self>) {
        self.slider_dragging = false;
        self.slider_drag_opacity = false;
        self.crop_straighten_document_id = None;
        self.crop_straighten_history_taken = false;
        if let Some((_, draft, original_width)) = self.text_stroke_drag.take() {
            self.discard_text_preview();
            if (draft.stroke.width - original_width).abs() > f64::EPSILON {
                let result = self.set_text_stroke_width(draft.stroke.width, cx);
                self.report_slider_write("Text", result, cx);
            }
            cx.notify();
        }
        let pending = self.pending_slider_update.take();
        let last = self.last_slider_preview_update.take();
        self.slider_preview_next = None;
        invalidate_slider_preview_job(
            &mut self.slider_preview_job_active,
            &mut self.slider_preview_job_generation,
        );
        if std::mem::take(&mut self.gpu_slider_preview) {
            // A CPU preview installed after a mid-drag GPU failure must be
            // retired here: this branch never reaches the cleanup below.
            if self.slider_preview.take().is_some() {
                self.discard_slider_preview_patches(cx);
            }
            // The GPU preview never touched core; commit the final value once.
            if let Some(final_update) = pending.or(last) {
                self.apply_core_slider_update_async(final_update, cx);
            }
            self.slider_frame_pending = false;
            self.slider_frame_generation = self.slider_frame_generation.wrapping_add(1);
            return;
        }
        if self.slider_preview.take().is_some() {
            // Commit the previewed value to core exactly once, then drop
            // the overlay so the exact composite replaces it. The
            // downsampled buffers stay in the viewport cache.
            self.discard_slider_preview_patches(cx);
            if let Some(final_update) = pending.or(last) {
                self.apply_core_slider_update_async(final_update, cx);
            }
            self.slider_frame_pending = false;
            self.slider_frame_generation = self.slider_frame_generation.wrapping_add(1);
            return;
        }
        self.slider_frame_pending = false;
        if let Some(update) = pending {
            self.apply_core_slider_update_async(update, cx);
        }
        self.clear_queued_slider_update();
    }

    fn queue_slider_update(
        &mut self,
        update: PendingSliderUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.slider_frame_pending {
            self.pending_slider_update = Some(update);
            return;
        }
        // The first move of a frame applies now so the preview appears on the next
        // render; later moves coalesce through the frame callback, and an older
        // retained value is superseded instead of committed on release.
        self.pending_slider_update = None;
        self.slider_frame_pending = true;
        let generation = self.slider_frame_generation;
        cx.on_next_frame(window, move |app, _, cx| {
            if app.slider_frame_generation != generation {
                return;
            }
            app.flush_pending_slider_update(cx);
        });
        self.apply_slider_update(update, cx);
    }

    fn flush_pending_slider_update(&mut self, cx: &mut Context<Self>) {
        self.slider_frame_pending = false;
        let Some(update) = self.pending_slider_update.take() else {
            return;
        };
        self.apply_slider_update(update, cx);
    }

    fn clear_queued_slider_update(&mut self) {
        self.pending_slider_update = None;
        self.slider_frame_pending = false;
        self.slider_frame_generation = self.slider_frame_generation.wrapping_add(1);
    }

    /// A live write to a layer the open opacity drag covers supersedes the drag, so
    /// releasing the slider cannot restore the value it held before the write.
    #[cfg(feature = "agent-bridge")]
    pub(crate) fn cancel_opacity_drag_for(&mut self, layer_id: &str, cx: &mut Context<Self>) {
        // The drag commits to every unlocked selected layer, so a write to any of them supersedes it.
        let covered = self.active_doc_id().is_ok_and(|doc_id| {
            let primary = self
                .selected_layer(cx)
                .map(|(_, layer)| layer.id)
                .unwrap_or_default();
            self.unlocked_selected_core_ids(cx, &doc_id, &primary)
                .iter()
                .any(|id| id == layer_id)
        });
        if !opacity_drag_covers(self.slider_drag_opacity, covered) {
            return;
        }
        self.discard_slider_drag(cx);
    }

    /// A live adjustment write supersedes an open adjustment drag on the same layer:
    /// the write sets every channel, so releasing the slider would restore the drag's
    /// retained values over it.
    #[cfg(feature = "agent-bridge")]
    pub(crate) fn cancel_adjustment_drag_for(&mut self, layer_id: &str, cx: &mut Context<Self>) {
        let same_layer = self
            .selected_layer(cx)
            .is_ok_and(|(_, layer)| layer.id == layer_id);
        if !self.slider_dragging || self.slider_drag_opacity || !same_layer {
            return;
        }
        self.discard_slider_drag(cx);
    }

    /// A live write makes an in-flight preview composite stale: drop only the preview,
    /// keep the drag, and move its newest value into the pending slot so the release
    /// still commits it.
    #[cfg(any(feature = "agent-bridge", test))]
    pub(crate) fn invalidate_slider_preview_for(&mut self, layer_id: &str, cx: &mut Context<Self>) {
        let captured = self.slider_preview.as_ref().is_some_and(|preview| {
            preview.layer_id == layer_id || preview.layers.iter().any(|(id, ..)| id == layer_id)
        });
        if !captured {
            return;
        }
        self.discard_slider_preview_patches(cx);
        self.slider_preview = None;
        let newest = self
            .pending_slider_update
            .take()
            .or_else(|| self.slider_preview_next.take())
            .or_else(|| self.last_slider_preview_update.take());
        self.pending_slider_update = newest;
        self.slider_preview_next = None;
        self.last_slider_preview_update = None;
        invalidate_slider_preview_job(
            &mut self.slider_preview_job_active,
            &mut self.slider_preview_job_generation,
        );
    }

    /// Drop an in-flight slider preview and its queued commit, restoring core readouts.
    pub(crate) fn cancel_slider_preview(&mut self, cx: &mut Context<Self>) {
        let had_preview = self.slider_preview.is_some()
            || self.gpu_slider_preview
            || self.last_slider_preview_update.is_some()
            || self.text_stroke_drag.is_some();
        if let Some((_, _, orig_width)) = self.text_stroke_drag.take() {
            self.discard_text_preview();
            self.state.update(cx, |state, _| {
                state.text_stroke_width = orig_width;
                state.selected_text_stroke_width = orig_width;
            });
        }
        self.last_slider_preview_update = None;
        self.slider_preview_next = None;
        self.pending_slider_update = None;
        self.gpu_slider_preview = false;
        self.slider_dragging = false;
        self.slider_drag_opacity = false;
        self.crop_straighten_document_id = None;
        self.crop_straighten_history_taken = false;
        if self.slider_preview.take().is_some() {
            self.discard_slider_preview_patches(cx);
        }
        self.clear_queued_slider_update();
        invalidate_slider_preview_job(
            &mut self.slider_preview_job_active,
            &mut self.slider_preview_job_generation,
        );
        if had_preview {
            self.project_layers(cx);
        }
    }

    #[cfg(feature = "agent-bridge")]
    fn discard_slider_drag(&mut self, cx: &mut Context<Self>) {
        self.cancel_slider_preview(cx);
    }

    fn apply_slider_update(&mut self, update: PendingSliderUpdate, cx: &mut Context<Self>) {
        // A locked primary layer refuses the whole drag: no preview, no commit.
        if matches!(update, PendingSliderUpdate::Opacity { .. })
            && self.selected_layer(cx).is_ok_and(|(_, layer)| layer.locked)
        {
            return;
        }
        // Adjustment previews are refused for locked and pixel-less layers too.
        if matches!(update, PendingSliderUpdate::Adjustment { .. })
            && self.selected_adjustable_layer(cx).is_err()
        {
            return;
        }
        // The GPU viewport previews the value from the constant buffer and
        // commits to core once on release, so no CPU composite runs per move.
        if self.gpu_viewport.healthy() {
            self.gpu_slider_preview = true;
            self.last_slider_preview_update = Some(update);
            self.slider_preview_next = Some(update);
            self.state.update(cx, |state, _| match update {
                PendingSliderUpdate::Adjustment { channel, value } => match channel {
                    0 => state.adjustment_brightness = value,
                    1 => state.adjustment_contrast = value,
                    _ => state.adjustment_saturation = value,
                },
                PendingSliderUpdate::Opacity { value } => state.layer_opacity = value,
            });
            cx.notify();
            return;
        }
        if self.schedule_slider_preview(update, cx) {
            self.set_status_error(None, cx);
            return;
        }
        self.apply_core_slider_update(update, cx);
    }

    fn apply_core_slider_update(&mut self, update: PendingSliderUpdate, cx: &mut Context<Self>) {
        let label = update.label();
        let result = match update {
            PendingSliderUpdate::Adjustment { channel, value } => {
                self.set_selected_adjustment(channel, value, cx)
            }
            PendingSliderUpdate::Opacity { value } => self.set_selected_layer_opacity(value, cx),
        };
        self.report_slider_result(label, result, cx);
    }

    fn apply_core_slider_update_async(
        &mut self,
        update: PendingSliderUpdate,
        cx: &mut Context<Self>,
    ) {
        let label = update.label();
        let result = match update {
            PendingSliderUpdate::Adjustment { channel, value } => {
                self.apply_adjustment_async(channel, value, cx)
            }
            PendingSliderUpdate::Opacity { value } => self.apply_opacity_async(value, cx),
        };
        self.report_slider_result(label, result, cx);
    }

    fn report_slider_result(
        &mut self,
        label: &str,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => self.set_status_error(None, cx),
            Err(error) => self.show_action_error(format!("{label}: {error}"), cx),
        }
    }

    fn apply_adjustment_async(
        &mut self,
        channel: u8,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layer) = self.selected_adjustable_layer(cx)?;
        let mut adjustment = layer.basic_adjustment.clone().unwrap_or_default();
        let value = value.clamp(-100.0, 100.0);
        let channel_value = adjustment_channel_mut(&mut adjustment, channel);
        if *channel_value == value {
            return Ok(());
        }
        *channel_value = value;
        self.apply_slider_core_command(
            &doc_id,
            photrez_core::protocol::Command::SetAdjustment {
                id: layer.id.clone(),
                adjustment: Some(photrez_core::document::content::BasicAdjustment {
                    brightness: adjustment.brightness,
                    contrast: adjustment.contrast,
                    saturation: adjustment.saturation,
                }),
            },
            cx,
        )
    }

    fn apply_opacity_async(&mut self, opacity: f64, cx: &mut Context<Self>) -> Result<(), String> {
        // The drag commits like the keyboard track: every unlocked selected layer.
        self.set_selected_layer_opacity(opacity, cx)
    }

    fn apply_slider_core_command(
        &mut self,
        doc_id: &str,
        command: photrez_core::protocol::Command,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.apply_core_command(doc_id, command, false, cx)?;
        self.sessions
            .mark_history_dirty(doc_id)
            .map_err(|error| format!("dirty state failed: {error:?}"))?;
        self.project_layers_with_selection(None, cx);
        // The normal edit seam: a large document projects its viewport instead
        // of cloning every layer and rebuilding the full base.
        self.refresh_after_edit(cx)
    }

    fn preview_snapshot(
        &mut self,
        update: PendingSliderUpdate,
        cx: &mut Context<Self>,
    ) -> Option<PreviewSnapshot> {
        if !self.ensure_slider_preview(update, cx) {
            return None;
        }
        let preview = self.slider_preview.as_ref()?;
        let active_doc_id = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone());
        if active_doc_id.as_deref() != Some(preview.doc_id.as_str()) {
            return None;
        }
        let mut content = preview.content.clone();
        let target_id = preview.layer_id.clone();
        match update {
            PendingSliderUpdate::Adjustment { channel, value } => {
                let layer = content
                    .layers
                    .iter_mut()
                    .find(|layer| layer.id == target_id)?;
                let mut adjustment = layer.basic_adjustment.clone().unwrap_or_default();
                *adjustment_channel_mut(&mut adjustment, channel) = value.clamp(-100.0, 100.0);
                layer.has_adjustments = Some(
                    adjustment.brightness != 0.0
                        || adjustment.contrast != 0.0
                        || adjustment.saturation != 0.0,
                );
                layer.basic_adjustment = Some(adjustment);
            }
            PendingSliderUpdate::Opacity { value } => {
                // The live lock state, not the snapshot's: a mid-drag lock must stop the fade.
                let primary = self
                    .selected_layer(cx)
                    .map(|(_, layer)| layer.id)
                    .unwrap_or(target_id.clone());
                let ids = self.unlocked_selected_core_ids(cx, &preview.doc_id, &primary);
                let opacity = value.clamp(0.0, 1.0);
                for layer in content.layers.iter_mut() {
                    if ids.contains(&layer.id) {
                        layer.opacity = opacity;
                    }
                }
            }
        }
        Some((
            preview.doc_id.clone(),
            preview.layer_id.clone(),
            content,
            preview.layers.clone(),
            preview.masks.clone(),
            preview.doc_width,
            preview.doc_height,
        ))
    }

    fn prepare_slider_preview(
        &mut self,
        update: PendingSliderUpdate,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.ensure_slider_preview(update, cx) {
            return false;
        }
        let preview = match self.slider_preview.as_ref() {
            Some(preview) => preview,
            None => return false,
        };
        let active_doc_id = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone());
        active_doc_id.as_deref() == Some(preview.doc_id.as_str())
    }

    /// Reinstall the active preview on the CPU after the GPU viewport refuses
    /// mid-drag: the canvas no longer shows the constant-buffer value.
    pub(crate) fn restore_cpu_slider_preview(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.gpu_slider_preview) {
            return;
        }
        let Some(update) = self
            .last_slider_preview_update
            .or(self.pending_slider_update)
        else {
            return;
        };
        if !self.schedule_slider_preview(update, cx) {
            // Keep the value pending so the release still commits it.
            self.pending_slider_update = Some(update);
        }
    }

    fn schedule_slider_preview(
        &mut self,
        update: PendingSliderUpdate,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.prepare_slider_preview(update, cx) {
            return false;
        }
        self.last_slider_preview_update = Some(update);
        self.slider_preview_next = Some(update);
        self.state.update(cx, |state, _| match update {
            PendingSliderUpdate::Adjustment { channel, value } => match channel {
                0 => state.adjustment_brightness = value,
                1 => state.adjustment_contrast = value,
                _ => state.adjustment_saturation = value,
            },
            PendingSliderUpdate::Opacity { value } => state.layer_opacity = value,
        });
        cx.notify();
        if self.slider_preview_job_active {
            return true;
        }
        let Some((doc_id, layer_id, content, layers, masks, doc_width, doc_height)) =
            self.preview_snapshot(update, cx)
        else {
            return false;
        };
        let _ = (doc_id, layer_id, doc_width, doc_height);
        self.slider_preview_job_active = true;
        self.slider_preview_job_generation = self.slider_preview_job_generation.wrapping_add(1);
        let generation = self.slider_preview_job_generation;
        cx.spawn(async move |this, cx| {
            let composite = cx
                .background_spawn(async move {
                    let input = PreviewInput { layers, masks };
                    photrez_core::render::compositor::composite_layers_with_font_data(
                        &content,
                        &input,
                        Some(crate::INTER),
                    )
                    .map(|composite| {
                        // The display seam consumes BGRA; convert here so the
                        // UI thread only builds the image.
                        let mut bgra = Vec::with_capacity(composite.pixels.len());
                        for pixel in composite.pixels.as_chunks::<4>().0.iter() {
                            bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
                        }
                        (composite.width, composite.height, bgra)
                    })
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.finish_slider_preview_job(generation, update, composite, cx);
            });
        })
        .detach();
        true
    }

    fn finish_slider_preview_job(
        &mut self,
        generation: u64,
        update: PendingSliderUpdate,
        composite: Result<(u32, u32, Vec<u8>), photrez_core::render::compositor::CompositeError>,
        cx: &mut Context<Self>,
    ) {
        if !finish_slider_preview_job_state(
            &mut self.slider_preview_job_active,
            generation,
            self.slider_preview_job_generation,
            self.slider_dragging,
        ) {
            return;
        }
        let next = self.slider_preview_next.take();
        match composite {
            Ok(composite) => {
                self.present_slider_preview_composite(composite, cx);
            }
            Err(_) => {
                self.apply_core_slider_update(update, cx);
            }
        }
        if let Some(next) = next.filter(|next| *next != update) {
            self.schedule_slider_preview(next, cx);
        }
    }

    fn present_slider_preview_composite(
        &mut self,
        composite: (u32, u32, Vec<u8>),
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self.slider_preview.as_ref() else {
            return;
        };
        let doc_width = preview.doc_width;
        let doc_height = preview.doc_height;
        let Some(active) = self.active_document.as_mut() else {
            return;
        };
        let retired = active.canvas.discard_preview_patches();
        let (width, height, bgra) = composite;
        let push = active
            .canvas
            .push_scaled_patch_bgra(0, 0, doc_width, doc_height, width, height, bgra);
        if push.is_err() {
            self.retired_textures.extend(retired);
            return;
        }
        self.retired_textures.extend(retired);
        cx.notify();
    }

    /// Build the downscaled preview stack on the first move of a drag; false means the
    /// drag falls back to the exact path (no document or layer, a non-raster layer,
    /// or an unreadable pixel store). Layer buffers come from the shared
    /// ViewportCache, so reopening a drag at the same epoch and scale is a hit.
    fn ensure_slider_preview(
        &mut self,
        update: PendingSliderUpdate,
        cx: &mut Context<Self>,
    ) -> bool {
        let (doc_id, layer_id) = match update {
            PendingSliderUpdate::Adjustment { .. } => match self.selected_layer_for_cursor(cx) {
                Ok((doc_id, layer)) => (doc_id, layer.id),
                Err(_) => return false,
            },
            PendingSliderUpdate::Opacity { .. } => match self.selected_layer(cx) {
                Ok((doc_id, layer)) => (doc_id, layer.id),
                Err(_) => return false,
            },
        };
        let Some(session) = self.sessions.get(&doc_id) else {
            return false;
        };
        let loaded = session.loaded_document();
        let snapshot = loaded.content_snapshot();
        if snapshot.layers.is_empty()
            || snapshot
                .layers
                .iter()
                .any(|layer| layer.layer_type != photrez_core::document::content::LayerType::Raster)
        {
            return false;
        }
        let doc_w = snapshot.width.round().max(1.0) as u32;
        let doc_h = snapshot.height.round().max(1.0) as u32;
        let scale = crate::app::canvas_input::display_scale(
            &self.canvas_bounds,
            (doc_w, doc_h),
            self.active_camera(),
        )
        .clamp(0.01, 1.0);
        let epoch = match loaded.document.get_layer(&layer_id) {
            Some(layer) => layer.epoch(),
            None => return false,
        };
        if let Some(preview) = &self.slider_preview
            && preview.doc_id == doc_id
            && preview.layer_id == layer_id
            && preview.scale == scale
            && preview.epoch == epoch
        {
            return true;
        }
        let preview_doc_w = ((doc_w as f64 * scale).round().max(1.0)) as u32;
        let preview_doc_h = ((doc_h as f64 * scale).round().max(1.0)) as u32;
        let mut scaled_layers = Vec::with_capacity(snapshot.layers.len());
        let mut scaled_pixels: PreviewLayers = Vec::with_capacity(snapshot.layers.len());
        let mut preview_masks: PreviewMasks = Vec::new();
        for layer in snapshot.layers {
            let Some(canonical) = loaded.document.get_layer(&layer.id) else {
                return false;
            };
            if let Some(mask) = loaded.document.get_mask(&layer.id) {
                preview_masks.push((layer.id.clone(), mask.current_state()));
            }
            let layer_epoch = canonical.epoch();
            let Some((scaled_pw, scaled_ph, bytes)) = crate::app::viewport_cache::cached_layer(
                &mut self.viewport_cache,
                &doc_id,
                &layer.id,
                layer_epoch,
                canonical,
                scale,
            ) else {
                return false;
            };
            scaled_pixels.push((layer.id.clone(), scaled_pw, scaled_ph, bytes));
            let mut scaled = layer.as_ref().clone();
            scaled.width = f64::from(scaled_pw);
            scaled.height = f64::from(scaled_ph);
            scaled.transform.x *= scale;
            scaled.transform.y *= scale;
            if let Some(mask) = scaled.mask.as_mut() {
                mask.transform.x *= scale;
                mask.transform.y *= scale;
                mask.transform.scale_x *= scale;
                mask.transform.scale_y *= scale;
            }
            scaled_layers.push(scaled);
        }
        let mut content = snapshot.to_ptz_content();
        content.width = f64::from(preview_doc_w);
        content.height = f64::from(preview_doc_h);
        content.layers = scaled_layers;
        self.slider_preview = Some(SliderPreview {
            doc_id,
            layer_id,
            scale,
            epoch,
            doc_width: doc_w,
            doc_height: doc_h,
            content,
            layers: scaled_pixels,
            masks: preview_masks,
        });
        true
    }

    fn discard_slider_preview_patches(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.active_document.as_mut() {
            let retired = active.canvas.discard_preview_patches();
            self.retired_textures.extend(retired);
        }
        cx.notify();
    }

    /// The keyboard path for a track: each target reads its own current value and
    /// writes through the setter the pointer path uses.
    pub(crate) fn slider_key(
        &mut self,
        target: SliderTarget,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        match target {
            SliderTarget::Tolerance => {
                let current = self.state.read(cx).fill_tolerance as f64;
                let Some(value) = Self::stepped(current, key, 0.0, 255.0) else {
                    return false;
                };
                let result = self.set_fill_tolerance(value, cx);
                self.report_slider_write("Tolerance", result, cx);
            }
            SliderTarget::TextStrokeWidth => {
                let current = self.effective_text_stroke_width(cx);
                let Some(value) = Self::stepped(current, key, 1.0, 100.0) else {
                    return false;
                };
                let result = self.set_text_stroke_width(value, cx);
                self.report_slider_write("Text", result, cx);
            }
            SliderTarget::BrushMenuSize
            | SliderTarget::BrushBarSize
            | SliderTarget::BrushMenuHardness
            | SliderTarget::BrushMenuStrength => {
                // The menu's three tracks are 0..=100 positions; Size converts
                // through the same curve the pointer path uses, so a key and a
                // drag of the same position land on the same pixel width.
                let eraser = self.state.read(cx).active_tool == ToolId::Eraser;
                let current = {
                    let state = self.state.read(cx);
                    let settings = if eraser { state.eraser } else { state.brush };
                    match target {
                        SliderTarget::BrushMenuSize | SliderTarget::BrushBarSize => {
                            paint_size_to_slider(settings.size)
                        }
                        SliderTarget::BrushMenuHardness => 100.0 * settings.hardness,
                        _ => 100.0 * settings.opacity,
                    }
                };
                let Some(position) = Self::stepped(current, key, 0.0, 100.0) else {
                    return false;
                };
                self.brush_menu_set_from_fraction(target, position / 100.0, cx);
            }
            SliderTarget::ExportQuality => {
                let current = self.state.read(cx).export_quality as f64;
                let Some(value) = Self::stepped(current, key, 1.0, 100.0) else {
                    return false;
                };
                let quality = value.round() as u8;
                if self.state.read(cx).export_quality == quality {
                    return true;
                }
                self.state
                    .update(cx, |state, _| state.export_quality = quality);
                cx.notify();
            }
            SliderTarget::AdjustmentBrightness
            | SliderTarget::AdjustmentContrast
            | SliderTarget::AdjustmentSaturation => {
                let channel = target.adjustment_channel();
                let current = {
                    let state = self.state.read(cx);
                    match channel {
                        0 => state.adjustment_brightness,
                        1 => state.adjustment_contrast,
                        _ => state.adjustment_saturation,
                    }
                };
                let Some(value) = Self::stepped(current, key, -100.0, 100.0) else {
                    return false;
                };
                let result = self.set_selected_adjustment(channel, value, cx);
                self.report_slider_write("Adjust", result, cx);
            }
            SliderTarget::PrintScale => {
                let current = self.state.read(cx).print.scale_percent as f64;
                let Some(value) = Self::stepped(current, key, 10.0, 400.0) else {
                    return false;
                };
                self.set_print_scale_percent(value.round() as u32, cx);
            }
            SliderTarget::LayerOpacity | SliderTarget::LayersHeaderOpacity => {
                let current = self.state.read(cx).layer_opacity * 100.0;
                let Some(value) = Self::stepped(current, key, 0.0, 100.0) else {
                    return false;
                };
                let result = self.set_selected_layer_opacity(value / 100.0, cx);
                self.report_slider_write("Opacity", result, cx);
            }
            SliderTarget::CropStraighten => match key {
                "left" | "down" => self.nudge_crop_rotation(-0.1, cx),
                "right" | "up" => self.nudge_crop_rotation(0.1, cx),
                "home" => self.set_crop_rotation(-45.0, cx),
                "end" => self.set_crop_rotation(45.0, cx),
                _ => return false,
            },
            SliderTarget::NavigatorZoom => {
                if self.modal_input_active(cx)
                    || !self
                        .state
                        .read(cx)
                        .slider_target_allowed(SliderTarget::NavigatorZoom)
                {
                    return false;
                }
                let current = self
                    .effective_camera()
                    .map(|camera| f64::from(camera.zoom) * 100.0)
                    .filter(|value| value.is_finite())
                    .unwrap_or(100.0)
                    .clamp(5.0, 400.0);
                let Some(percent) = Self::stepped(current, key, 5.0, 400.0) else {
                    return false;
                };
                self.set_zoom((percent / 100.0) as f32, cx);
            }
        }
        true
    }

    pub(crate) fn step_navigator_zoom(&mut self, delta_percent: f64, cx: &mut Context<Self>) {
        if self.modal_input_active(cx)
            || !self
                .state
                .read(cx)
                .slider_target_allowed(SliderTarget::NavigatorZoom)
        {
            return;
        }
        let current = self
            .effective_camera()
            .map(|camera| f64::from(camera.zoom) * 100.0)
            .filter(|value| value.is_finite())
            .unwrap_or(100.0)
            .clamp(5.0, 400.0);
        let next = (current + delta_percent).clamp(5.0, 400.0);
        self.set_zoom((next / 100.0) as f32, cx);
    }

    /// One key on a `min..=max` track, in that track's own units: arrows step
    /// one unit and Home/End go to the ends, as a range input does.
    fn stepped(current: f64, key: &str, min: f64, max: f64) -> Option<f64> {
        match key {
            "left" | "down" => Some((current - 1.0).clamp(min, max)),
            "right" | "up" => Some((current + 1.0).clamp(min, max)),
            "home" => Some(min),
            "end" => Some(max),
            _ => None,
        }
    }

    /// A rejected track write becomes a status line; an accepted one clears the
    /// previous warning.
    fn report_slider_write(
        &mut self,
        label: &str,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => self.set_status_error(None, cx),
            Err(error) => self.show_action_error(format!("{label}: {error}"), cx),
        }
    }

    fn set_print_scale_percent(&mut self, percent: u32, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.print.scale_percent == percent && !state.print.scale_to_fit {
            return;
        }
        self.state.update(cx, |state, _| {
            state.print.scale_percent = percent;
            state.print.scale_to_fit = false;
        });
        cx.notify();
    }

    fn set_slider_from_x(
        &mut self,
        target: SliderTarget,
        x: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = {
            let state = self.state.read(cx);
            match target {
                SliderTarget::Tolerance => state.bounds.tolerance_slider.get(),
                SliderTarget::TextStrokeWidth => state.bounds.text_stroke_slider.get(),
                SliderTarget::BrushMenuSize => state.bounds.brush_menu_size.get(),
                SliderTarget::BrushBarSize => state.bounds.brush_bar_size.get(),
                SliderTarget::BrushMenuHardness => state.bounds.brush_menu_hardness.get(),
                SliderTarget::BrushMenuStrength => state.bounds.brush_menu_strength.get(),
                SliderTarget::ExportQuality => state.bounds.export_quality_slider.get(),
                SliderTarget::AdjustmentBrightness => state.bounds.adjustment_sliders[0].get(),
                SliderTarget::AdjustmentContrast => state.bounds.adjustment_sliders[1].get(),
                SliderTarget::AdjustmentSaturation => state.bounds.adjustment_sliders[2].get(),
                SliderTarget::PrintScale => state.bounds.print_scale_slider.get(),
                SliderTarget::LayerOpacity => state.bounds.opacity_slider.get(),
                SliderTarget::LayersHeaderOpacity => state.bounds.layers_opacity_slider.get(),
                SliderTarget::CropStraighten => state.bounds.crop_straighten_slider.get(),
                SliderTarget::NavigatorZoom => state.bounds.nav_zoom_track.get(),
            }
        };
        let Some(bounds) = bounds else {
            return;
        };
        let width = f32::from(bounds.size.width).max(1.0);
        let fraction = ((x - f32::from(bounds.origin.x)) / width).clamp(0.0, 1.0) as f64;
        match target {
            SliderTarget::Tolerance => {
                let result = self.set_fill_tolerance((fraction * 255.0).round(), cx);
                self.report_slider_write("Tolerance", result, cx);
            }
            SliderTarget::TextStrokeWidth => {
                let width = (1.0 + fraction * 99.0).clamp(1.0, 100.0);
                if self.state.read(cx).text_edit.is_some() {
                    let result = self.set_text_stroke_width(width, cx);
                    self.report_slider_write("Text", result, cx);
                } else if let Ok((_, layer)) = self.selected_layer_for_cursor(cx)
                    && !layer.locked
                    && let Some(committed) = layer.text_data.clone()
                {
                    let original_width = self
                        .text_stroke_drag
                        .as_ref()
                        .filter(|(id, _, _)| id == &layer.id)
                        .map(|(_, _, orig)| *orig)
                        .unwrap_or(committed.stroke.width);
                    let mut draft = committed.clone();
                    draft.stroke.width = width;
                    self.text_stroke_drag = Some((layer.id.clone(), draft.clone(), original_width));
                    self.state.update(cx, |state, _| {
                        state.text_stroke_width = width;
                        state.selected_text_stroke_width = width;
                    });
                    if !self.gpu_viewport.healthy() {
                        self.refresh_layer_draft_cpu(&layer.id, &committed, &draft, cx);
                    }
                    cx.notify();
                } else {
                    let result = self.set_text_stroke_width(width, cx);
                    self.report_slider_write("Text", result, cx);
                }
            }
            SliderTarget::BrushMenuSize
            | SliderTarget::BrushBarSize
            | SliderTarget::BrushMenuHardness
            | SliderTarget::BrushMenuStrength => {
                self.brush_menu_set_from_fraction(target, fraction, cx);
            }
            SliderTarget::ExportQuality => {
                let quality = (1.0 + fraction * 99.0).round().clamp(1.0, 100.0) as u8;
                if self.state.read(cx).export_quality == quality {
                    return;
                }
                self.state
                    .update(cx, |state, _| state.export_quality = quality);
                cx.notify();
            }
            SliderTarget::PrintScale => {
                // The print scale field: min 10, max 400.
                let pct = (10.0 + fraction * 390.0).round().clamp(10.0, 400.0) as u32;
                self.set_print_scale_percent(pct, cx);
            }
            SliderTarget::AdjustmentBrightness
            | SliderTarget::AdjustmentContrast
            | SliderTarget::AdjustmentSaturation => {
                // Centre-origin track: 50% is 0, the ends are -100/+100.
                let channel = target.adjustment_channel();
                let value = (fraction * 200.0 - 100.0).round();
                self.queue_slider_update(
                    PendingSliderUpdate::Adjustment { channel, value },
                    window,
                    cx,
                );
            }
            SliderTarget::LayerOpacity | SliderTarget::LayersHeaderOpacity => {
                self.queue_slider_update(
                    PendingSliderUpdate::Opacity { value: fraction },
                    window,
                    cx,
                );
            }
            SliderTarget::CropStraighten => {
                let value = ((fraction * 90.0 - 45.0) * 10.0).round() / 10.0;
                self.set_crop_rotation(value, cx);
            }
            SliderTarget::NavigatorZoom => self.set_zoom_from_x(x, cx),
        }
    }
}

/// A live write supersedes the drag only when the property and a covered layer match.
#[cfg(any(feature = "agent-bridge", test))]
fn opacity_drag_covers(drag_opacity: bool, covered_layer: bool) -> bool {
    drag_opacity && covered_layer
}

/// Drop the preview job: the generation bump makes any in-flight completion stale,
/// and clearing the flag lets the next update start a job.
fn invalidate_slider_preview_job(job_active: &mut bool, generation: &mut u64) {
    *job_active = false;
    *generation = generation.wrapping_add(1);
}

fn finish_slider_preview_job_state(
    job_active: &mut bool,
    completion_generation: u64,
    current_generation: u64,
    dragging: bool,
) -> bool {
    if completion_generation != current_generation {
        return false;
    }
    *job_active = false;
    dragging
}

#[cfg(test)]
mod tests {
    use super::{
        finish_slider_preview_job_state, invalidate_slider_preview_job, opacity_drag_covers,
    };

    #[test]
    fn stale_slider_preview_completion_keeps_current_job_active() {
        let mut job_active = true;
        assert!(!finish_slider_preview_job_state(
            &mut job_active,
            1,
            2,
            true,
        ));
        assert!(job_active);
    }

    #[test]
    fn current_slider_preview_completion_releases_job_after_drag_ends() {
        let mut job_active = true;
        assert!(!finish_slider_preview_job_state(
            &mut job_active,
            2,
            2,
            false,
        ));
        assert!(!job_active);
    }

    #[test]
    fn live_write_only_cancels_an_opacity_drag_on_its_layer() {
        assert!(opacity_drag_covers(true, true));
        assert!(
            !opacity_drag_covers(false, true),
            "a brightness drag on the same layer keeps its value"
        );
        assert!(
            !opacity_drag_covers(true, false),
            "an opacity drag on another layer is untouched"
        );
    }

    #[test]
    fn cancelling_a_drag_invalidates_the_inflight_job() {
        let mut active = true;
        let mut generation = 7;
        invalidate_slider_preview_job(&mut active, &mut generation);
        assert!(!active);
        assert_eq!(generation, 8);

        // A newer job can own the flag; the old completion must not clear it.
        active = true;
        assert!(!finish_slider_preview_job_state(
            &mut active,
            7,
            generation,
            true
        ));
        assert!(active);
    }
}
